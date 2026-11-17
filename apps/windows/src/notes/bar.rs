// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The notes bar, the Windows counterpart of NotesBar.swift: a small bar,
//! always on top, for catching a thought without switching apps. Type or
//! dictate into it; Enter saves, Shift+Enter adds a line, Esc closes, and
//! text starting with `/` or `?` searches instead.
//!
//! The Mac's bar is a non-activating panel: it takes the keyboard while the
//! app you were in stays in front. Windows has no such thing, so this bar
//! remembers the window that was in front, takes focus, and hands it back
//! when it closes. Because it really has focus, a dictation made while it's
//! open lands in it (the tray puts the words in directly, see tray.rs).
//!
//! It's drawn here in the tray process, with an ordinary edit control for
//! the typing, so it opens at once rather than after a second process starts.
//! Everything that needs the rest of the app (saving, the microphone,
//! searching) is posted to the tray's window as WM_NOTES_BAR.

use crate::notes::{markdown, text};
use crate::win;
use fnspeak_core::notes::{HitKind, SearchHit};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::{EM_GETLINECOUNT, EM_GETSEL, EM_REPLACESEL, EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_SHIFT, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Posted to the owner window; wParam says what happened.
pub const WM_NOTES_BAR: u32 = WM_APP + 32;
/// Enter: save, or open the chosen search hit.
pub const BAR_SUBMIT: usize = 1;
/// Esc.
pub const BAR_CLOSE: usize = 2;
/// The microphone button.
pub const BAR_MIC: usize = 3;
/// The text changed (search again).
pub const BAR_TEXT: usize = 4;
/// A search hit was clicked.
pub const BAR_OPEN: usize = 5;
/// Another window was clicked.
pub const BAR_DEACTIVATED: usize = 6;

const EDIT_ID: usize = 100;
const WIDTH: f32 = 520.0;
/// The field grows line by line up to this, then scrolls.
const MAX_FIELD: f32 = 180.0;
const HINTS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Editing,
    Saving,
    Saved,
}

/// Where the bar opens and how it looks, from settings.
pub struct Look {
    /// `pill`, `center` or `top`, the Mac's notesBarPosition.
    pub position: String,
    /// Where the pill sits, which "pill" follows.
    pub overlay_position: String,
    pub dark: bool,
}

/// The bar's colours, light or dark.
#[derive(Clone, Copy)]
struct Colors {
    back: COLORREF,
    text: COLORREF,
    soft: COLORREF,
    faint: COLORREF,
    border: COLORREF,
    selected: COLORREF,
    red: COLORREF,
    green: COLORREF,
    orange: COLORREF,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

impl Colors {
    fn new(dark: bool) -> Colors {
        if dark {
            Colors {
                back: rgb(32, 32, 35),
                text: rgb(242, 242, 243),
                soft: rgb(181, 181, 187),
                faint: rgb(128, 128, 135),
                border: rgb(70, 70, 76),
                selected: rgb(62, 62, 68),
                red: rgb(255, 95, 87),
                green: rgb(63, 191, 136),
                orange: rgb(224, 161, 58),
            }
        } else {
            Colors {
                back: rgb(250, 250, 250),
                text: rgb(17, 17, 19),
                soft: rgb(74, 74, 80),
                faint: rgb(130, 130, 138),
                border: rgb(208, 208, 214),
                selected: rgb(226, 226, 232),
                red: rgb(215, 58, 50),
                green: rgb(23, 115, 75),
                orange: rgb(149, 88, 0),
            }
        }
    }
}

struct Fonts {
    field: HFONT,
    title: HFONT,
    small: HFONT,
    footer: HFONT,
    icons: HFONT,
    small_bold: HFONT,
    small_icons: HFONT,
}

impl Fonts {
    fn new(scale: f32) -> Fonts {
        let make = |px: f32, weight: i32, face: PCWSTR| unsafe {
            CreateFontW(
                -(px * scale).round() as i32,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                face,
            )
        };
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let fluent = std::path::Path::new(&windir).join("Fonts").join("SegoeIcons.ttf").exists();
        let icon_face = if fluent { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
        Fonts {
            field: make(15.0, 400, w!("Segoe UI")),
            title: make(13.0, 600, w!("Segoe UI")),
            small: make(12.0, 400, w!("Segoe UI")),
            footer: make(11.0, 400, w!("Segoe UI")),
            icons: make(15.0, 400, icon_face),
            small_bold: make(12.0, 600, w!("Segoe UI")),
            small_icons: make(12.0, 400, icon_face),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.field, self.title, self.small, self.footer, self.icons, self.small_bold, self.small_icons] {
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
    }
}

const ICON_NOTE: &str = "\u{E70F}";
const ICON_SEARCH: &str = "\u{E721}";
const ICON_MIC: &str = "\u{E720}";
const ICON_STOP: &str = "\u{E71A}";
const ICON_SAVED: &str = "\u{E73E}";
const ICON_MEETING: &str = "\u{E716}";
const ICON_QUOTE: &str = "\u{E8BD}";
const ICON_NOTE_HIT: &str = "\u{E70B}";

pub struct NotesBar {
    pub window: HWND,
    edit: HWND,
    owner: HWND,
    /// The window that was in front before the bar opened.
    previous: HWND,
    pub phase: Phase,
    pub listening: bool,
    /// The bar started the running dictation, so closing it ends it.
    pub started_mic: bool,
    /// Enter was pressed mid-dictation: save once the words arrive.
    pub save_after_dictation: bool,
    error: Option<String>,
    hits: Vec<SearchHit>,
    selected: usize,
    colors: Colors,
    fonts: Fonts,
    back_brush: HBRUSH,
    scale: f32,
    /// Grows upward from the bottom edge (the bar sits low) or down from the top.
    anchor_bottom: bool,
    mic: RECT,
    hit_rects: Vec<RECT>,
    /// When the shortcut was pressed, until the bar is first painted.
    opening: Option<Instant>,
}

/// One bar per process; the window procedures find it here.
static mut BAR: Option<*mut NotesBar> = None;
/// The edit control's own window procedure, which the bar's wraps.
static EDIT_PROC: AtomicIsize = AtomicIsize::new(0);

fn bar() -> Option<&'static mut NotesBar> {
    unsafe { BAR.map(|p| &mut *p) }
}

impl NotesBar {
    pub fn new(owner: HWND) -> Box<NotesBar> {
        let window = unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let class = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(bar_proc),
                hInstance: instance.into(),
                lpszClassName: w!("FnSpeakNotesBar"),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&class);
            // Owned by the tray's window: no taskbar button, no Alt+Tab entry.
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("FnSpeakNotesBar"),
                w!("FnSpeak notes bar"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                520,
                64,
                Some(owner),
                None,
                Some(instance.into()),
                None,
            )
            .unwrap_or_default()
        };
        let edit = unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
                0,
                0,
                100,
                20,
                Some(window),
                Some(HMENU(EDIT_ID as *mut _)),
                Some(instance.into()),
                None,
            )
            .unwrap_or_default()
        };
        unsafe {
            let previous = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
            EDIT_PROC.store(previous, Ordering::Relaxed);
            let round: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as *const _,
                std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }
        let colors = Colors::new(true);
        let mut bar = Box::new(NotesBar {
            window,
            edit,
            owner,
            previous: HWND::default(),
            phase: Phase::Editing,
            listening: false,
            started_mic: false,
            save_after_dictation: false,
            error: None,
            hits: vec![],
            selected: 0,
            colors,
            fonts: Fonts::new(1.0),
            back_brush: unsafe { CreateSolidBrush(colors.back) },
            scale: 1.0,
            anchor_bottom: true,
            mic: RECT::default(),
            hit_rects: vec![],
            opening: None,
        });
        unsafe { BAR = Some(&mut *bar as *mut NotesBar) };
        bar
    }

    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.window).as_bool() }
    }

    /// The bar is in front and has the keyboard.
    pub fn has_focus(&self) -> bool {
        self.is_visible() && win::foreground() == self.window
    }

    /// A dictation finishing now should land in the bar.
    pub fn wants_dictation(&self) -> bool {
        self.has_focus() && self.phase != Phase::Saved
    }

    /// What's typed, with Windows' line breaks made plain.
    pub fn text(&self) -> String {
        win::window_text_long(self.edit).replace("\r\n", "\n")
    }

    /// The search query when the text starts with `/` or `?`.
    pub fn query(&self) -> Option<String> {
        text::search_query(&self.text())
    }

    pub fn selected_hit(&self) -> Option<&SearchHit> {
        self.hits.get(self.selected)
    }

    /// Open the bar, take the keyboard, and remember who had it.
    /// `pressed` is when the shortcut was pressed, for the log.
    pub fn show(&mut self, look: &Look, pressed: Instant) {
        self.save_after_dictation = false;
        if self.phase != Phase::Editing {
            self.reset();
        }
        let front = win::foreground();
        if front != self.window && !front.0.is_null() {
            self.previous = front;
        }
        let was_visible = self.is_visible();
        self.style(look);
        self.opening = (!was_visible).then_some(pressed);
        self.layout(Some(look));
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOW);
        }
        self.take_focus();
    }

    /// Put the bar away. With `restore`, the window that was in front gets
    /// the keyboard back; not when the user clicked somewhere else.
    pub fn hide(&mut self, restore: bool) {
        if !self.is_visible() {
            return;
        }
        let had_focus = self.has_focus();
        unsafe {
            let _ = ShowWindow(self.window, SW_HIDE);
            if restore && had_focus && IsWindow(Some(self.previous)).as_bool() {
                let _ = SetForegroundWindow(self.previous);
            }
        }
        if self.phase == Phase::Saved {
            self.reset();
        }
    }

    /// Empty the bar for the next note.
    pub fn reset(&mut self) {
        self.phase = Phase::Editing;
        self.error = None;
        self.hits.clear();
        self.selected = 0;
        unsafe {
            let _ = EnableWindow(self.edit, true);
            let _ = SetWindowTextW(self.edit, w!(""));
        }
        self.layout(None);
    }

    pub fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        unsafe {
            let _ = EnableWindow(self.edit, phase == Phase::Editing);
        }
        self.redraw();
    }

    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
        self.redraw();
    }

    pub fn set_listening(&mut self, listening: bool) {
        if listening != self.listening {
            self.listening = listening;
            self.redraw();
        }
    }

    pub fn set_hits(&mut self, hits: Vec<SearchHit>) {
        self.hits = hits.into_iter().take(HINTS).collect();
        self.selected = 0;
        self.layout(None);
    }

    /// The text changed: forget an old error, grow or shrink to fit.
    pub fn text_changed(&mut self) {
        self.error = None;
        if self.query().is_none() {
            self.hits.clear();
        }
        self.layout(None);
    }

    /// Put dictated words at the cursor, with a space before them if needed.
    pub fn insert_dictation(&mut self, text: &str) {
        let mut start = 0u32;
        unsafe {
            SendMessageW(self.edit, EM_GETSEL, Some(WPARAM(&mut start as *mut u32 as usize)), Some(LPARAM(0)));
        }
        let before: Vec<u16> = win::window_text_long(self.edit).encode_utf16().take(start as usize).collect();
        let before = String::from_utf16_lossy(&before);
        let space = if before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
        let inserted = format!("{space}{}", text.trim()).replace("\r\n", "\n").replace('\n', "\r\n");
        let wide = HSTRING::from(inserted);
        unsafe {
            SendMessageW(self.edit, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(wide.as_ptr() as isize)));
        }
        self.text_changed();
    }

    // ---- Look and place ----

    fn style(&mut self, look: &Look) {
        let (_, dpi) = work_area();
        self.scale = dpi;
        self.colors = Colors::new(look.dark);
        self.fonts = Fonts::new(dpi);
        unsafe {
            let _ = DeleteObject(self.back_brush.into());
            self.back_brush = CreateSolidBrush(self.colors.back);
            SendMessageW(self.edit, WM_SETFONT, Some(WPARAM(self.fonts.field.0 as usize)), Some(LPARAM(1)));
            SendMessageW(self.edit, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
            let border = self.colors.border;
            let _ = DwmSetWindowAttribute(
                self.window,
                DWMWA_BORDER_COLOR,
                &border as *const _ as *const _,
                std::mem::size_of::<COLORREF>() as u32,
            );
        }
    }

    fn s(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    fn line_height(&self) -> i32 {
        unsafe {
            let dc = GetDC(Some(self.edit));
            let old = SelectObject(dc, self.fonts.field.into());
            let mut metrics = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, old);
            ReleaseDC(Some(self.edit), dc);
            metrics.tmHeight.max(1)
        }
    }

    fn field_height(&self) -> i32 {
        let lines = unsafe { SendMessageW(self.edit, EM_GETLINECOUNT, None, None).0.max(1) as i32 };
        (lines * self.line_height()).clamp(self.s(22.0), self.s(MAX_FIELD))
    }

    fn hits_height(&self) -> i32 {
        if self.query().is_none() {
            return 0;
        }
        let rows = if self.hits.is_empty() { self.s(28.0) } else { self.hits.len() as i32 * self.s(40.0) };
        rows + self.s(6.0)
    }

    /// Size the bar to its contents; with `look`, also place it on screen.
    fn layout(&mut self, look: Option<&Look>) {
        let field = self.field_height();
        let top_row = field.max(self.s(22.0));
        let height = self.s(12.0) + top_row + self.s(8.0) + self.hits_height() + self.s(16.0) + self.s(9.0);
        let width = self.s(WIDTH);
        let left = self.s(14.0) + self.s(20.0) + self.s(10.0);
        let trailing = self.s(10.0) + self.s(58.0) + self.s(14.0);
        unsafe {
            let _ = MoveWindow(self.edit, left, self.s(12.0) + (top_row - field) / 2, width - left - trailing, field, true);
        }
        let mut frame = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.window, &mut frame);
        }
        let (x, y) = match look {
            Some(look) => self.place(look, width, height),
            None if self.anchor_bottom => (frame.left, frame.bottom - height),
            None => (frame.left, frame.top),
        };
        unsafe {
            let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
        }
        self.redraw();
    }

    /// Where the bar opens: "pill" follows the pill's position, as on the Mac.
    fn place(&mut self, look: &Look, width: i32, height: i32) -> (i32, i32) {
        let (area, _) = work_area();
        let mut position = look.position.as_str();
        if position == "pill" {
            position = match look.overlay_position.as_str() {
                "top" => "pillTop",
                "cursor" => "cursor",
                _ => "pillBottom",
            };
        }
        let area_h = area.bottom - area.top;
        let mut x = (area.left + area.right - width) / 2;
        let y = match position {
            "center" => area.top + (area_h as f32 * 0.38) as i32,
            "top" => area.top + (area_h as f32 * 0.18) as i32,
            "pillTop" => area.top + self.s(64.0),
            "cursor" => {
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                }
                x = p.x - width / 2;
                p.y + self.s(12.0)
            }
            _ => area.bottom - self.s(64.0) - height,
        };
        self.anchor_bottom = position == "pillBottom";
        let margin = self.s(8.0);
        (
            x.clamp(area.left + margin, (area.right - width - margin).max(area.left + margin)),
            y.clamp(area.top + margin, (area.bottom - height - margin).max(area.top + margin)),
        )
    }

    /// Windows only lets the app that was just used take the foreground.
    /// The shortcut, a click on the pill or a request from our own window
    /// all count; if it still refuses, borrowing the front window's input
    /// for a moment does it.
    fn take_focus(&self) {
        unsafe {
            if !SetForegroundWindow(self.window).as_bool() || win::foreground() != self.window {
                let front = win::foreground();
                let front_thread = GetWindowThreadProcessId(front, None);
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, front_thread, true);
                let _ = SetForegroundWindow(self.window);
                let _ = BringWindowToTop(self.window);
                let _ = AttachThreadInput(me, front_thread, false);
            }
            let _ = SetFocus(Some(self.edit));
        }
    }

    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.window), None, false);
        }
    }

    fn move_selection(&mut self, delta: i32) -> bool {
        if self.query().is_none() || self.hits.is_empty() {
            return false;
        }
        let n = self.hits.len() as i32;
        self.selected = ((self.selected as i32 + delta + n) % n) as usize;
        self.redraw();
        true
    }

    fn post(&self, code: usize) {
        unsafe {
            let _ = PostMessageW(Some(self.owner), WM_NOTES_BAR, WPARAM(code), LPARAM(0));
        }
    }

    // ---- Drawing ----

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.window, &mut ps);
            let mut client = RECT::default();
            let _ = GetClientRect(self.window, &mut client);
            let (w, h) = (client.right, client.bottom);
            let memory = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, w, h);
            let old = SelectObject(memory, bitmap.into());
            FillRect(memory, &client, self.back_brush);
            SetBkMode(memory, TRANSPARENT);
            self.draw(memory, w);
            let _ = BitBlt(dc, 0, 0, w, h, Some(memory), 0, 0, SRCCOPY);
            SelectObject(memory, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            let _ = EndPaint(self.window, &ps);
        }
        if let Some(pressed) = self.opening.take() {
            log::info!("Notes bar open in {} ms from the shortcut", pressed.elapsed().as_millis());
        }
    }

    fn label(&self, dc: HDC, font: HFONT, text: &str, rect: RECT, color: COLORREF, format: DRAW_TEXT_FORMAT) -> i32 {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = rect;
        unsafe {
            let old = SelectObject(dc, font.into());
            SetTextColor(dc, color);
            DrawTextW(dc, &mut wide, &mut rect, format | DT_NOPREFIX);
            let mut size = windows::Win32::Foundation::SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
            SelectObject(dc, old);
            size.cx
        }
    }

    fn draw(&mut self, dc: HDC, width: i32) {
        let c = self.colors;
        let field = self.field_height().max(self.s(22.0));
        let top = self.s(12.0);
        let searching = self.query().is_some();
        // The leading icon.
        let icon = RECT { left: self.s(14.0), top, right: self.s(34.0), bottom: top + self.s(22.0) };
        self.label(
            dc,
            self.fonts.icons,
            if searching { ICON_SEARCH } else { ICON_NOTE },
            icon,
            c.soft,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        // Saving, Saved, or the microphone.
        let trail = RECT { left: width - self.s(14.0) - self.s(58.0), top, right: width - self.s(14.0), bottom: top + self.s(22.0) };
        self.mic = RECT::default();
        match self.phase {
            Phase::Saving => {
                self.label(dc, self.fonts.small, "Saving…", trail, c.soft, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            }
            Phase::Saved => {
                let word = RECT { right: trail.right, ..trail };
                let word_w = self.label(dc, self.fonts.small, "Saved", word, c.green, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                let glyph = RECT { left: trail.right - word_w - self.s(18.0), right: trail.right - word_w - self.s(4.0), ..trail };
                self.label(dc, self.fonts.small_icons, ICON_SAVED, glyph, c.green, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            Phase::Editing => {
                self.mic = RECT { left: trail.right - self.s(26.0), ..trail };
                let (glyph, color) = if self.listening { (ICON_STOP, c.red) } else { (ICON_MIC, c.soft) };
                self.label(dc, self.fonts.icons, glyph, self.mic, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
        let mut y = top + field + self.s(8.0);
        self.hit_rects.clear();
        if searching {
            y = self.draw_hits(dc, width, y);
        }
        // The footer: an error, listening, or the keys.
        let footer = RECT { left: self.s(14.0), top: y, right: width - self.s(14.0), bottom: y + self.s(16.0) };
        let (line, color) = match (&self.error, self.listening) {
            (Some(error), _) => (error.clone(), c.orange),
            (None, true) => ("Listening… click stop or let go of the hotkey".to_string(), c.red),
            _ if searching => ("↑↓ choose · Enter open · Esc close".to_string(), c.faint),
            _ => ("Enter save · Shift+Enter new line · Esc close".to_string(), c.faint),
        };
        self.label(dc, self.fonts.footer, &line, footer, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    fn draw_hits(&mut self, dc: HDC, width: i32, top: i32) -> i32 {
        let c = self.colors;
        let left = self.s(8.0);
        let right = width - self.s(8.0);
        if self.hits.is_empty() {
            let empty = self.query().is_some_and(|q| !q.is_empty());
            let row = RECT { left: left + self.s(10.0), top, right, bottom: top + self.s(28.0) };
            self.label(
                dc,
                self.fonts.small,
                if empty { "No matches" } else { "Type to search notes and meetings" },
                row,
                c.soft,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            return top + self.s(28.0) + self.s(6.0);
        }
        let mut y = top;
        for (index, hit) in self.hits.iter().enumerate() {
            let row = RECT { left, top: y, right, bottom: y + self.s(40.0) };
            if index == self.selected {
                unsafe {
                    let brush = CreateSolidBrush(c.selected);
                    let pen = CreatePen(PS_NULL, 0, COLORREF(0));
                    let old_brush = SelectObject(dc, brush.into());
                    let old_pen = SelectObject(dc, pen.into());
                    let radius = self.s(14.0);
                    let _ = RoundRect(dc, row.left, row.top, row.right, row.bottom, radius, radius);
                    SelectObject(dc, old_brush);
                    SelectObject(dc, old_pen);
                    let _ = DeleteObject(brush.into());
                    let _ = DeleteObject(pen.into());
                }
            }
            let glyph = match hit.kind {
                HitKind::Note => ICON_NOTE_HIT,
                HitKind::Meeting => ICON_MEETING,
                HitKind::Segment => ICON_QUOTE,
            };
            let text_left = row.left + self.s(32.0);
            let icon = RECT {
                left: row.left + self.s(8.0),
                top: row.top + self.s(5.0),
                right: text_left - self.s(6.0),
                bottom: row.top + self.s(21.0),
            };
            self.label(dc, self.fonts.small_icons, glyph, icon, c.soft, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let title = if hit.title.is_empty() { "Untitled" } else { &hit.title };
            let title_rect =
                RECT { left: text_left, top: row.top + self.s(4.0), right: row.right - self.s(10.0), bottom: row.top + self.s(21.0) };
            self.label(dc, self.fonts.title, title, title_rect, c.text, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            self.draw_snippet(
                dc,
                &hit.snippet,
                RECT { left: text_left, top: row.top + self.s(21.0), right: row.right - self.s(10.0), bottom: row.bottom - self.s(3.0) },
            );
            self.hit_rects.push(row);
            y += self.s(40.0);
        }
        y + self.s(6.0)
    }

    /// The snippet on one line, its matches in bold as the core marks them.
    fn draw_snippet(&self, dc: HDC, snippet: &str, rect: RECT) {
        let flat = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut x = rect.left;
        for span in markdown::inline(&flat) {
            if x >= rect.right {
                break;
            }
            let font = if span.bold { self.fonts.small_bold } else { self.fonts.small };
            let part = RECT { left: x, right: rect.right, ..rect };
            x += self.label(dc, font, &span.text, part, self.colors.soft, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
    }

    /// Clicks on the microphone or a hit; elsewhere drags the bar, as the
    /// Mac's can be moved by its background.
    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        if inside(&self.mic) {
            return Some(usize::MAX);
        }
        self.hit_rects.iter().position(inside)
    }
}

/// The work area and scale of the monitor under the pointer, where the Mac
/// opens the bar.
fn work_area() -> (RECT, f32) {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (info.rcWork, dx as f32 / 96.0)
    }
}

fn point(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn bar_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(bar) = bar().filter(|b| b.window == window) else { return DefWindowProcW(window, msg, wparam, lparam) };
    match msg {
        WM_PAINT => {
            bar.paint();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = HDC(wparam.0 as *mut _);
            SetTextColor(dc, bar.colors.text);
            SetBkColor(dc, bar.colors.back);
            LRESULT(bar.back_brush.0 as isize)
        }
        WM_COMMAND if (wparam.0 & 0xFFFF) == EDIT_ID && ((wparam.0 >> 16) & 0xFFFF) as u32 == EN_CHANGE => {
            bar.text_changed();
            bar.post(BAR_TEXT);
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let (sx, sy) = point(lparam);
            let mut p = POINT { x: sx, y: sy };
            let _ = ScreenToClient(window, &mut p);
            if bar.hit_test(p.x, p.y).is_some() {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTCAPTION as isize)
            }
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lparam);
            match bar.hit_test(x, y) {
                Some(usize::MAX) => bar.post(BAR_MIC),
                Some(index) => {
                    bar.selected = index;
                    bar.post(BAR_OPEN);
                }
                None => {}
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            crate::keyboard::own_window_focused(active);
            if active {
                let _ = SetFocus(Some(bar.edit));
            } else {
                bar.post(BAR_DEACTIVATED);
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            let _ = SetFocus(Some(bar.edit));
            LRESULT(0)
        }
        _ => DefWindowProcW(window, msg, wparam, lparam),
    }
}

/// The edit control's procedure, wrapped: Enter saves (Shift+Enter is a new
/// line), Esc closes, arrows move through search hits, Ctrl+A selects all,
/// and an empty field shows its hint.
unsafe extern "system" fn edit_proc(edit: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let original: WNDPROC = std::mem::transmute::<isize, WNDPROC>(EDIT_PROC.load(Ordering::Relaxed));
    let bar = bar().filter(|b| b.edit == edit);
    let held = |key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| GetKeyState(key.0 as i32) < 0;
    match (msg, bar) {
        (WM_KEYDOWN, Some(bar)) if wparam.0 as u16 == VK_UP.0 || wparam.0 as u16 == VK_DOWN.0 => {
            let delta = if wparam.0 as u16 == VK_UP.0 { -1 } else { 1 };
            if bar.move_selection(delta) {
                LRESULT(0)
            } else {
                CallWindowProcW(original, edit, msg, wparam, lparam)
            }
        }
        (WM_CHAR, Some(bar)) if wparam.0 == 0x0D && !held(VK_SHIFT) => {
            bar.post(BAR_SUBMIT);
            LRESULT(0)
        }
        (WM_CHAR, Some(bar)) if wparam.0 == 0x1B => {
            bar.post(BAR_CLOSE);
            LRESULT(0)
        }
        (WM_CHAR, Some(_)) if wparam.0 == 0x01 && held(VK_CONTROL) => {
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            LRESULT(0)
        }
        // Ctrl+Backspace would type a box.
        (WM_CHAR, Some(_)) if wparam.0 == 0x7F => LRESULT(0),
        (WM_PAINT, Some(bar)) => {
            let result = CallWindowProcW(original, edit, msg, wparam, lparam);
            if GetWindowTextLengthW(edit) == 0 {
                let dc = GetDC(Some(edit));
                let old = SelectObject(dc, bar.fonts.field.into());
                SetTextColor(dc, bar.colors.faint);
                SetBkMode(dc, TRANSPARENT);
                let hint: Vec<u16> = "Jot a note, or / to search".encode_utf16().collect();
                let _ = TextOutW(dc, 1, 0, &hint);
                SelectObject(dc, old);
                ReleaseDC(Some(edit), dc);
            }
            result
        }
        _ => CallWindowProcW(original, edit, msg, wparam, lparam),
    }
}
