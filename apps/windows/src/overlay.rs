// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The pill and the copy bar, the Windows counterparts of Overlay.swift and
//! CopyBar.swift: black, rounded, always on top, and never taking focus.
//!
//! Both are layered windows drawn into a 32-bit bitmap. GDI draws the text
//! and shapes on black; the rounded outline, its antialiased edge and the
//! thin white border are then worked out per pixel, so the corners blend
//! with whatever is behind. The pill lets clicks through except when it has
//! something to click (Undo, or the idle pill's menu).

use crate::win;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Posted to the owner window when the pill or the bar is clicked; wParam
/// says what for.
pub const WM_OVERLAY_CLICK: u32 = WM_APP + 30;
pub const CLICK_UNDO: usize = 1;
pub const CLICK_DICTATE: usize = 2;
pub const CLICK_NOTE: usize = 3;
pub const CLICK_MEETING: usize = 4;
pub const CLICK_COPY: usize = 5;
pub const CLICK_ADD_NOTE: usize = 6;
pub const CLICK_CLOSE_BAR: usize = 7;
/// The meeting pill: fold the dock in or out.
pub const CLICK_MEETING_PILL: usize = 8;
/// The record prompt's Record and its close button.
pub const CLICK_PROMPT_RECORD: usize = 9;
pub const CLICK_PROMPT_DISMISS: usize = 10;

const TIMER_ANIMATE: usize = 1;
const TIMER_HIDE: usize = 2;
const TIMER_HOVER: usize = 3;
const TIMER_SHOW: usize = 4;

/// How far the pill sits from the edge of the screen it rests on.
const EDGE_INSET: f32 = 4.0;
/// Room from the bottom or top of the work area for a talking pill.
const TALK_INSET: f32 = 48.0;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Hidden,
    /// Nothing happening, with "Show pill when idle" on.
    Idle,
    Listening {
        hands_free: bool,
        key: String,
    },
    Working,
    Pasted,
    Message(String),
    Error(String),
    /// A spelling was learned; the pill offers Undo.
    Learned(String),
    /// A meeting is being recorded: the resting sliver with a red dot, which
    /// says for how long under the pointer.
    Meeting,
}

impl State {
    /// Shown even with the pill set to Hidden, so a failure is never silent.
    fn always_shown(&self) -> bool {
        matches!(self, State::Message(_) | State::Error(_) | State::Learned(_))
    }

    fn lifetime(&self) -> Option<Duration> {
        match self {
            State::Pasted => Some(Duration::from_millis(600)),
            State::Message(_) => Some(Duration::from_millis(2500)),
            State::Error(_) | State::Learned(_) => Some(Duration::from_secs(4)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// `bottom`, `top`, `left`, `right`, `cursor` or `hidden`.
    pub position: String,
    /// `small`, `medium`, `large`.
    pub size: String,
    pub show_when_idle: bool,
}

// ---- Drawing ----

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// The shape the window is cut to, and its border.
#[derive(Clone, Copy)]
struct Shape {
    rect: (f32, f32, f32, f32),
    radius: f32,
    border: f32,
    border_alpha: f32,
}

impl Shape {
    /// Signed distance from a pixel centre to the rounded rectangle's edge,
    /// negative inside.
    fn distance(&self, x: f32, y: f32) -> f32 {
        let (l, t, r, b) = self.rect;
        let cx = (l + r) / 2.0;
        let cy = (t + b) / 2.0;
        let hw = (r - l) / 2.0 - self.radius;
        let hh = (b - t) / 2.0 - self.radius;
        let dx = ((x - cx).abs() - hw).max(0.0);
        let dy = ((y - cy).abs() - hh).max(0.0);
        let outside = (dx * dx + dy * dy).sqrt();
        let inside = ((x - cx).abs() - hw).max((y - cy).abs() - hh).min(0.0);
        outside + inside - self.radius
    }
}

/// A 32-bit bitmap GDI can draw into.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Option<Canvas> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            Some(Canvas { dc, bitmap, old, bits: bits as *mut u32, width, height })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }

    fn fill(&self, rect: RECT, color: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(color);
            FillRect(self.dc, &rect, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    fn rounded(&self, rect: RECT, radius: i32, color: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(color);
            let pen = CreatePen(PS_NULL, 0, COLORREF(0));
            let old_brush = SelectObject(self.dc, brush.into());
            let old_pen = SelectObject(self.dc, pen.into());
            let _ = RoundRect(self.dc, rect.left, rect.top, rect.right + 1, rect.bottom + 1, radius * 2, radius * 2);
            SelectObject(self.dc, old_brush);
            SelectObject(self.dc, old_pen);
            let _ = DeleteObject(brush.into());
            let _ = DeleteObject(pen.into());
        }
    }

    fn text(&self, font: HFONT, text: &str, rect: RECT, color: COLORREF, format: DRAW_TEXT_FORMAT) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = rect;
        unsafe {
            let old = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, color);
            DrawTextW(self.dc, &mut wide, &mut rect, format | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
    }

    /// Cut the bitmap to `shape`: pixels outside go transparent, the edge is
    /// blended, and the border is laid on. Leaves premultiplied alpha.
    fn cut(&mut self, shape: Shape) {
        let (w, h) = (self.width, self.height);
        let pixels = self.pixels();
        for y in 0..h {
            for x in 0..w {
                let d = shape.distance(x as f32 + 0.5, y as f32 + 0.5);
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                let i = (y * w + x) as usize;
                if coverage <= 0.0 {
                    pixels[i] = 0;
                    continue;
                }
                let p = pixels[i];
                let (mut r, mut g, mut b) = (((p >> 16) & 0xFF) as f32, ((p >> 8) & 0xFF) as f32, (p & 0xFF) as f32);
                let border = (shape.border + 0.5 + d).clamp(0.0, 1.0) * shape.border_alpha;
                r += (255.0 - r) * border;
                g += (255.0 - g) * border;
                b += (255.0 - b) * border;
                let a = coverage;
                pixels[i] = ((a * 255.0) as u32) << 24 | ((r * a) as u32) << 16 | ((g * a) as u32) << 8 | (b * a) as u32;
            }
        }
    }

    fn present(&self, window: HWND, x: i32, y: i32) {
        unsafe {
            let blend =
                BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let at = POINT { x, y };
            let size = SIZE { cx: self.width, cy: self.height };
            let origin = POINT { x: 0, y: 0 };
            let _ = UpdateLayeredWindow(
                window,
                None,
                Some(&at),
                Some(&size),
                Some(self.dc),
                Some(&origin),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Fonts {
    scale: f32,
    text: HFONT,
    /// The meeting pill's clock.
    small_text: HFONT,
    bold: HFONT,
    icons: HFONT,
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
        // Segoe Fluent Icons is Windows 11's; MDL2 has the same glyphs on 10.
        let icon_face = if font_exists("Segoe Fluent Icons") { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
        Fonts {
            scale,
            text: make(13.0, 500, w!("Segoe UI")),
            small_text: make(11.0, 500, w!("Segoe UI")),
            bold: make(13.0, 600, w!("Segoe UI")),
            icons: make(13.0, 400, icon_face),
            small_icons: make(10.0, 400, icon_face),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in [self.text, self.small_text, self.bold, self.icons, self.small_icons] {
                let _ = DeleteObject(f.into());
            }
        }
    }
}

fn font_exists(name: &str) -> bool {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let file = match name {
        "Segoe Fluent Icons" => "SegoeIcons.ttf",
        _ => "segmdl2.ttf",
    };
    std::path::Path::new(&windir).join("Fonts").join(file).exists()
}

fn measure(dc: HDC, font: HFONT, text: &str) -> (i32, i32) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let old = SelectObject(dc, font.into());
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        SelectObject(dc, old);
    }
    (size.cx, size.cy)
}

/// Where the pill goes: the monitor the app in front is on.
fn work_area() -> (RECT, f32) {
    unsafe {
        let front = win::foreground();
        let monitor = if front.0.is_null() {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY)
        } else {
            MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY)
        };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (info.rcWork, dx as f32 / 96.0)
    }
}

fn size_scale(size: &str) -> f32 {
    match size {
        "small" => 0.85,
        "large" => 1.3,
        _ => 1.0,
    }
}

const ICON_CHECK: &str = "\u{E73E}";
const ICON_WARNING: &str = "\u{E7BA}";
const ICON_LEARNED: &str = "\u{E8FB}";
const ICON_MIC: &str = "\u{E720}";
const ICON_NOTE: &str = "\u{E70B}";
const ICON_MEETING: &str = "\u{E716}";
const ICON_RECORD: &str = "\u{E7C8}";
const ICON_COPY: &str = "\u{E8C8}";
const ICON_CLOSE: &str = "\u{E711}";
const ICON_CURSOR: &str = "\u{E8D2}";
const ICON_RETRY: &str = "\u{E72C}";
const ICON_CALENDAR: &str = "\u{E787}";

fn register_class(name: PCWSTR, proc_: WNDPROC) {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: proc_,
            hInstance: instance.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);
    }
}

fn create_layered(class: PCWSTR, title: PCWSTR, owner: HWND) -> HWND {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        // A tool window owned by the tray: no taskbar button, no Alt+Tab entry.
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class,
            title,
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )
        .unwrap_or_default()
    }
}

fn set_click_through(window: HWND, through: bool) {
    unsafe {
        let style = GetWindowLongW(window, GWL_EXSTYLE);
        let wanted = if through { style | WS_EX_TRANSPARENT.0 as i32 } else { style & !(WS_EX_TRANSPARENT.0 as i32) };
        if wanted != style {
            SetWindowLongW(window, GWL_EXSTYLE, wanted);
        }
    }
}

fn show_no_activate(window: HWND) {
    unsafe {
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

// ---- The pill ----

/// What the idle pill offers (Overlay.MeetingPrompt): a call that was
/// noticed ("On a call? Zoom call", when empty) or a meeting on the
/// calendar ("Weekly sync · in 5 min"), with one button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub title: String,
    pub when: String,
    /// "Record" or "Join and Record".
    pub action: String,
}

pub struct Pill {
    pub window: HWND,
    owner: HWND,
    state: State,
    look: Look,
    level: f32,
    /// Whether the idle pill is open as a menu.
    expanded: bool,
    /// Buttons of the open idle pill, in window coordinates.
    buttons: Vec<(RECT, usize)>,
    frame: RECT,
    shown_at: Instant,
    spinner: usize,
    /// While set, the pill rests on the meeting state instead of hiding.
    meeting_since: Option<Instant>,
    /// A meeting the idle pill offers to record: a call that was noticed,
    /// or one on the calendar about to start.
    prompt: Option<Prompt>,
    /// The meeting clock's second as last drawn.
    drawn_second: u64,
}

/// One pill per process; the window procedure finds it here.
static mut PILL: Option<*mut Pill> = None;

impl Pill {
    pub fn new(owner: HWND, look: Look) -> Box<Pill> {
        register_class(w!("FnSpeakPill"), Some(pill_proc));
        let window = create_layered(w!("FnSpeakPill"), w!("FnSpeak pill"), owner);
        let mut pill = Box::new(Pill {
            window,
            owner,
            state: State::Hidden,
            look,
            level: 0.0,
            expanded: false,
            buttons: vec![],
            frame: RECT::default(),
            shown_at: Instant::now(),
            spinner: 0,
            meeting_since: None,
            prompt: None,
            drawn_second: 0,
        });
        unsafe { PILL = Some(&mut *pill as *mut Pill) };
        pill.show(State::Hidden);
        pill
    }

    /// Not listening or working: what Overlay.isIdle counts on the Mac, so a
    /// "Learned" note can replace a Pasted, message or error pill.
    pub fn is_idle(&self) -> bool {
        matches!(
            self.state,
            State::Hidden | State::Idle | State::Meeting | State::Pasted | State::Message(_) | State::Error(_) | State::Learned(_)
        )
    }

    /// Rest on the meeting state from now on, as Overlay.showMeeting does.
    pub fn show_meeting(&mut self, since: Instant) {
        self.meeting_since = Some(since);
        if matches!(self.state, State::Hidden | State::Idle) {
            self.show(State::Hidden);
        }
    }

    pub fn end_meeting(&mut self) {
        self.meeting_since = None;
        if self.state == State::Meeting {
            self.show(State::Hidden);
        }
    }

    /// Offer a meeting to record on the idle pill, or stop offering one. A
    /// meeting to offer brings the pill out even when it's kept away.
    pub fn set_prompt(&mut self, prompt: Option<Prompt>) {
        if prompt == self.prompt {
            return;
        }
        self.prompt = prompt;
        if matches!(self.state, State::Hidden | State::Idle) {
            self.show(State::Hidden);
        }
    }

    pub fn set_look(&mut self, look: Look) {
        if look != self.look {
            self.look = look;
            let state = self.state.clone();
            self.show(if matches!(state, State::Hidden) { State::Hidden } else { state });
        }
    }

    pub fn set_level(&mut self, level: f32) {
        self.level = level;
    }

    /// Show a state. Listening appears after a short beat, so a Right Ctrl
    /// that turns out to be a shortcut never flashes the pill.
    pub fn show(&mut self, state: State) {
        let state = match state {
            State::Hidden if self.meeting_since.is_some() => State::Meeting,
            State::Hidden if (self.look.show_when_idle || self.prompt.is_some()) && self.look.position != "hidden" => State::Idle,
            state => state,
        };
        self.state = state;
        self.shown_at = Instant::now();
        self.expanded = false;
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_HIDE);
            let _ = KillTimer(Some(self.window), TIMER_ANIMATE);
            let _ = KillTimer(Some(self.window), TIMER_SHOW);
            if let Some(life) = self.state.lifetime() {
                SetTimer(Some(self.window), TIMER_HIDE, life.as_millis() as u32, None);
            }
            match self.state {
                State::Listening { .. } => {
                    SetTimer(Some(self.window), TIMER_SHOW, 120, None);
                    return;
                }
                State::Working => {
                    SetTimer(Some(self.window), TIMER_ANIMATE, 100, None);
                }
                _ => {}
            }
            if matches!(self.state, State::Idle | State::Meeting) {
                SetTimer(Some(self.window), TIMER_HOVER, 100, None);
            } else {
                let _ = KillTimer(Some(self.window), TIMER_HOVER);
            }
        }
        self.redraw();
    }

    fn visible_state(&self) -> bool {
        match &self.state {
            State::Hidden => false,
            s if self.look.position == "hidden" => s.always_shown(),
            _ => true,
        }
    }

    fn redraw(&mut self) {
        if !self.visible_state() {
            unsafe {
                let _ = ShowWindow(self.window, SW_HIDE);
            }
            set_click_through(self.window, true);
            return;
        }
        let (area, dpi) = work_area();
        let scale = dpi * size_scale(&self.look.size);
        let fonts = Fonts::new(scale);
        let s = |v: f32| (v * scale).round() as i32;

        // Lay out the content to know the size.
        let probe = Canvas::new(1, 1);
        let Some(probe) = probe else { return };
        let (label, icon, icon_color): (String, Option<&str>, COLORREF) = match &self.state {
            State::Listening { hands_free, key } => {
                (if *hands_free { format!("Listening — press {key} to finish") } else { "Listening".into() }, None, rgb(255, 255, 255))
            }
            State::Working => ("Cleaning up".into(), None, rgb(255, 255, 255)),
            State::Pasted => ("Pasted".into(), Some(ICON_CHECK), rgb(52, 199, 89)),
            State::Message(t) => (t.clone(), None, rgb(255, 255, 255)),
            State::Error(t) => (t.clone(), Some(ICON_WARNING), rgb(255, 204, 0)),
            State::Learned(t) => (t.clone(), Some(ICON_LEARNED), rgb(178, 178, 178)),
            State::Idle | State::Hidden | State::Meeting => (String::new(), None, rgb(255, 255, 255)),
        };
        let max_text = s(420.0);
        let (mut text_w, text_h) = measure(probe.dc, fonts.text, &label);
        text_w = text_w.min(max_text);
        // The record prompt: what it is, Record, and a close button.
        let prompt = self.prompt.as_ref().filter(|_| self.state == State::Idle).map(|p| {
            let title =
                if p.title.chars().count() > 30 { format!("{}…", p.title.chars().take(29).collect::<String>()) } else { p.title.clone() };
            let label = if p.when.is_empty() { format!("On a call? {title}") } else { format!("{title} · {}", p.when) };
            let (w, h) = measure(probe.dc, fonts.text, &label);
            (label, w, h, measure(probe.dc, fonts.bold, &p.action).0 + s(18.0))
        });
        let prompt_action = self.prompt.as_ref().map(|p| p.action.clone()).unwrap_or_default();
        let prompt_icon = if self.prompt.as_ref().is_some_and(|p| !p.when.is_empty()) { ICON_CALENDAR } else { ICON_RECORD };
        // The meeting pill's clock, for when it's open under the pointer.
        let clock =
            self.meeting_since.map(|since| crate::meetings::text::timestamp(since.elapsed().as_millis() as i64)).unwrap_or_default();
        let (clock_w, clock_h) = measure(probe.dc, fonts.small_text, &clock);
        let lead = match &self.state {
            State::Listening { .. } => s(3.0) * 5 + s(2.0) * 4,
            State::Working => s(14.0),
            _ if icon.is_some() => measure(probe.dc, fonts.icons, icon.unwrap_or("")).0,
            _ => 0,
        };
        let undo_w = if matches!(self.state, State::Learned(_)) { measure(probe.dc, fonts.bold, "Undo").0 + s(10.0) } else { 0 };
        drop(probe);

        let on_side = matches!(self.look.position.as_str(), "left" | "right");
        let (width, height, radius) = if let Some((_, w, h, record_w)) = &prompt {
            (s(12.0) + s(14.0) + s(8.0) + w + s(8.0) + record_w + s(4.0) + s(16.0) + s(6.0), s(6.0) * 2 + (*h).max(s(22.0)), 0)
        } else if self.state == State::Meeting {
            let (w, h) = if self.expanded {
                (s(8.0) + s(6.0) + s(5.0) + clock_w + s(8.0), s(6.0) * 2 + clock_h.max(s(6.0)))
            } else {
                (s(9.0) + s(6.0) + s(5.0) + s(13.0) + s(9.0), s(4.25) * 2 + s(6.0))
            };
            let radius = if self.expanded { s(16.0) } else { s(12.0) };
            if on_side && !self.expanded {
                (h, w, radius)
            } else {
                (w, h, radius)
            }
        } else if self.state == State::Idle {
            if self.expanded {
                let n = 3;
                let button = s(30.0);
                if on_side {
                    (button + s(6.0), button * n + s(2.0) * (n - 1) + s(6.0), s(16.0))
                } else {
                    (button * n + s(2.0) * (n - 1) + s(6.0), button + s(6.0), s(16.0))
                }
            } else if on_side {
                (s(11.0), s(46.0), s(12.0))
            } else {
                (s(46.0), s(11.0), s(12.0))
            }
        } else {
            let gap = if lead > 0 { s(8.0) } else { 0 };
            (s(14.0) * 2 + lead + gap + text_w + undo_w, s(8.0) * 2 + text_h.max(s(16.0)), 0)
        };
        let radius = if radius == 0 { height / 2 } else { radius.min(height / 2).min(width / 2) };

        // Where it goes.
        let edge = s(EDGE_INSET);
        let resting = matches!(self.state, State::Idle | State::Meeting);
        let inset = if resting { edge } else { s(TALK_INSET) };
        let (x, y) = match self.look.position.as_str() {
            "top" => ((area.left + area.right - width) / 2, area.top + if resting { edge } else { s(24.0) }),
            "left" => (area.left + if resting { edge } else { s(16.0) }, (area.top + area.bottom - height) / 2),
            "right" => (area.right - width - if resting { edge } else { s(16.0) }, (area.top + area.bottom - height) / 2),
            "cursor" if !resting => {
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                }
                ((p.x - width / 2).clamp(area.left, area.right - width), (p.y + s(28.0)).min(area.bottom - height))
            }
            _ => ((area.left + area.right - width) / 2, area.bottom - height - inset),
        };

        let Some(mut canvas) = Canvas::new(width, height) else { return };
        let white = rgb(255, 255, 255);
        let content_left = s(14.0);
        let mid = height / 2;
        self.buttons.clear();
        match &self.state {
            State::Idle if prompt.is_some() => {
                let Some((label, w, _, record_w)) = &prompt else { return };
                let mut left = s(12.0);
                canvas.text(
                    fonts.icons,
                    prompt_icon,
                    RECT { left, top: 0, right: left + s(14.0), bottom: height },
                    rgb(178, 178, 178),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                left += s(14.0) + s(8.0);
                canvas.text(
                    fonts.text,
                    label,
                    RECT { left, top: 0, right: left + w, bottom: height },
                    white,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                left += w + s(8.0);
                let record = RECT { left, top: mid - s(11.0), right: left + record_w, bottom: mid + s(11.0) };
                canvas.rounded(record, s(11.0), rgb(64, 64, 64));
                canvas.text(fonts.bold, &prompt_action, record, white, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                left += record_w + s(4.0);
                let close = RECT { left, top: mid - s(8.0), right: left + s(16.0), bottom: mid + s(8.0) };
                canvas.text(fonts.small_icons, ICON_CLOSE, close, rgb(153, 153, 153), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.buttons.push((record, CLICK_PROMPT_RECORD));
                self.buttons.push((RECT { left: close.left - s(2.0), top: 0, right: width, bottom: height }, CLICK_PROMPT_DISMISS));
            }
            State::Meeting => {
                // A red dot, then the wave, or under the pointer how long it's been.
                let dot = s(6.0);
                let (dx, dy) = if on_side && !self.expanded {
                    ((width - dot) / 2, s(9.0))
                } else {
                    (if self.expanded { s(8.0) } else { s(9.0) }, (height - dot) / 2)
                };
                canvas.rounded(RECT { left: dx, top: dy, right: dx + dot, bottom: dy + dot }, dot / 2, rgb(255, 59, 48));
                if self.expanded {
                    let left = dx + dot + s(5.0);
                    canvas.text(
                        fonts.small_text,
                        &clock,
                        RECT { left, top: 0, right: width, bottom: height },
                        white,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                } else {
                    let (len, amp) = (s(13.0) as f32, s(1.25) as f32);
                    let start = if on_side { (dy + dot + s(5.0)) as f32 } else { (dx + dot + s(5.0)) as f32 };
                    for i in 0..=32 {
                        let t = i as f32 / 32.0;
                        let wave = (t * 4.0 * std::f32::consts::PI).sin() * amp;
                        let (px, py) =
                            if on_side { (width as f32 / 2.0 - wave, start + t * len) } else { (start + t * len, mid as f32 - wave) };
                        let r = (scale * 0.65).max(0.6);
                        canvas.fill(
                            RECT {
                                left: (px - r) as i32,
                                top: (py - r) as i32,
                                right: (px + r).ceil() as i32,
                                bottom: (py + r).ceil() as i32,
                            },
                            rgb(191, 191, 191),
                        );
                    }
                }
                self.buttons.push((RECT { left: 0, top: 0, right: width, bottom: height }, CLICK_MEETING_PILL));
                self.drawn_second = self.meeting_since.map(|s| s.elapsed().as_secs()).unwrap_or(0);
            }
            State::Idle if self.expanded => {
                let button = s(30.0);
                let actions = [(ICON_MIC, CLICK_DICTATE, true), (ICON_NOTE, CLICK_NOTE, true), (ICON_MEETING, CLICK_MEETING, true)];
                for (i, (glyph, code, enabled)) in actions.iter().enumerate() {
                    let offset = s(3.0) + i as i32 * (button + s(2.0));
                    let rect = if on_side {
                        RECT { left: s(3.0), top: offset, right: s(3.0) + button, bottom: offset + button }
                    } else {
                        RECT { left: offset, top: s(3.0), right: offset + button, bottom: s(3.0) + button }
                    };
                    let color = if *enabled { rgb(255, 255, 255) } else { rgb(110, 110, 110) };
                    canvas.text(fonts.icons, glyph, rect, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    self.buttons.push((rect, *code));
                }
            }
            State::Idle => {
                // A drawn wave, not a symbol: a line stays crisp however low the pill is.
                let (len, amp) = (s(21.0) as f32, s(1.25) as f32);
                for i in 0..=48 {
                    let t = i as f32 / 48.0;
                    let along = (if on_side { height } else { width }) as f32 / 2.0 - len / 2.0 + t * len;
                    let across = mid as f32 - (t * 4.0 * std::f32::consts::PI).sin() * amp;
                    let (px, py) =
                        if on_side { (width as f32 / 2.0 - (t * 4.0 * std::f32::consts::PI).sin() * amp, along) } else { (along, across) };
                    let r = (scale * 0.65).max(0.6);
                    canvas.fill(
                        RECT { left: (px - r) as i32, top: (py - r) as i32, right: (px + r).ceil() as i32, bottom: (py + r).ceil() as i32 },
                        rgb(153, 153, 153),
                    );
                }
            }
            State::Listening { .. } => {
                for i in 0..5 {
                    let threshold = i as f32 / 5.0;
                    let shade = if self.level > threshold { 242 } else { 77 };
                    let bar_h = s(6.0 + (i % 3) as f32 * 4.0);
                    let left = content_left + i * (s(3.0) + s(2.0));
                    canvas.rounded(
                        RECT { left, top: mid - bar_h / 2, right: left + s(3.0), bottom: mid + bar_h / 2 },
                        s(1.5),
                        rgb(shade, shade, shade),
                    );
                }
                canvas.text(
                    fonts.text,
                    &label,
                    RECT { left: content_left + lead + s(8.0), top: 0, right: width - s(14.0), bottom: height },
                    white,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
            State::Working => {
                const FADE: [f32; 8] = [1.0, 0.82, 0.66, 0.52, 0.40, 0.31, 0.25, 0.22];
                let cx = content_left as f32 + s(7.0) as f32;
                for index in 0..8 {
                    let angle = index as f32 * std::f32::consts::TAU / 8.0;
                    let opacity = FADE[(self.spinner + 8 - index) % 8];
                    let shade = (255.0 * opacity) as u8;
                    let (ox, oy) = (angle.sin() * 4.6 * scale, -angle.cos() * 4.6 * scale);
                    let r = 1.1 * scale;
                    canvas.rounded(
                        RECT {
                            left: (cx + ox - r) as i32,
                            top: (mid as f32 + oy - r) as i32,
                            right: (cx + ox + r) as i32,
                            bottom: (mid as f32 + oy + r) as i32,
                        },
                        r as i32,
                        rgb(shade, shade, shade),
                    );
                }
                canvas.text(
                    fonts.text,
                    &label,
                    RECT { left: content_left + lead + s(8.0), top: 0, right: width - s(14.0), bottom: height },
                    white,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            }
            _ => {
                let mut left = content_left;
                if let Some(glyph) = icon {
                    canvas.text(
                        fonts.icons,
                        glyph,
                        RECT { left, top: 0, right: left + lead, bottom: height },
                        icon_color,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                    left += lead + s(8.0);
                }
                canvas.text(
                    fonts.text,
                    &label,
                    RECT { left, top: 0, right: width - s(14.0) - undo_w, bottom: height },
                    white,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                if undo_w > 0 {
                    let rect = RECT { left: width - s(14.0) - undo_w + s(10.0), top: 0, right: width - s(14.0), bottom: height };
                    canvas.text(fonts.bold, "Undo", rect, rgb(153, 153, 153), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                    self.buttons.push((RECT { left: rect.left - s(6.0), top: 0, right: width, bottom: height }, CLICK_UNDO));
                }
            }
        }
        canvas.cut(Shape { rect: (0.0, 0.0, width as f32, height as f32), radius: radius as f32, border: 0.5 * scale, border_alpha: 0.9 });
        canvas.present(self.window, x, y);
        self.frame = RECT { left: x, top: y, right: x + width, bottom: y + height };
        let _ = fonts.scale;
        // Clicks go through except where there's something to click.
        set_click_through(self.window, !matches!(self.state, State::Idle | State::Meeting | State::Learned(_)));
        show_no_activate(self.window);
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_SHOW => {
                unsafe {
                    let _ = KillTimer(Some(self.window), TIMER_SHOW);
                    SetTimer(Some(self.window), TIMER_ANIMATE, 33, None);
                }
                self.redraw();
            }
            TIMER_ANIMATE => {
                self.spinner = (self.spinner + 1) % 8;
                self.redraw();
            }
            TIMER_HIDE => self.show(State::Hidden),
            TIMER_HOVER => {
                // The pill lets clicks through until it opens, so hovering is
                // tracked from the pointer's position rather than mouse messages.
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                }
                let margin = 6;
                let f = self.frame;
                let inside = p.x >= f.left - margin && p.x < f.right + margin && p.y >= f.top - margin && p.y < f.bottom + margin;
                // The record prompt stays as it is; it has its own buttons.
                let opens = self.state == State::Meeting || (self.state == State::Idle && self.prompt.is_none());
                if inside != self.expanded && opens {
                    self.expanded = inside;
                    self.redraw();
                } else if self.state == State::Meeting
                    && self.expanded
                    && self.meeting_since.is_some_and(|s| s.elapsed().as_secs() != self.drawn_second)
                {
                    // The open meeting pill's clock ticks.
                    self.redraw();
                }
            }
            _ => {}
        }
    }

    fn on_click(&mut self, x: i32, y: i32) {
        if let Some((_, code)) = self.buttons.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
            unsafe {
                let _ = PostMessageW(Some(self.owner), WM_OVERLAY_CLICK, WPARAM(*code), LPARAM(0));
            }
            if self.state == State::Idle {
                self.expanded = false;
                self.redraw();
            }
        }
    }
}

unsafe extern "system" fn pill_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pill = PILL.and_then(|p| if (*p).window == window { Some(&mut *p) } else { None });
    match (msg, pill) {
        (WM_TIMER, Some(pill)) => {
            pill.on_timer(wparam.0);
            LRESULT(0)
        }
        (WM_LBUTTONUP, Some(pill)) => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            pill.on_click(x, y);
            LRESULT(0)
        }
        // Clicking must never make the pill the active window.
        (WM_MOUSEACTIVATE, _) => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(window, msg, wparam, lparam),
    }
}

// ---- The copy bar ----

/// Shown on the right edge of the screen when a dictation had nowhere to
/// go: the text, a button to copy it, and one to keep it as a note. It
/// never takes focus, so clicking into a field and pasting works straight away.
/// Where "Add to notes" is: ready, done, or failed and offering to try again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteState {
    Idle,
    Added,
    Failed,
}

pub struct CopyBar {
    pub window: HWND,
    owner: HWND,
    pub text: String,
    pub copied: bool,
    pub note: NoteState,
    buttons: Vec<(RECT, usize)>,
    pub shown: bool,
}

static mut BAR: Option<*mut CopyBar> = None;

/// How long it waits to be used before it goes away by itself.
const BAR_LIFETIME_MS: u32 = 60_000;

impl CopyBar {
    pub fn new(owner: HWND) -> Box<CopyBar> {
        register_class(w!("FnSpeakCopyBar"), Some(bar_proc));
        let window = create_layered(w!("FnSpeakCopyBar"), w!("FnSpeak copy bar"), owner);
        set_click_through(window, false);
        let mut bar =
            Box::new(CopyBar { window, owner, text: String::new(), copied: false, note: NoteState::Idle, buttons: vec![], shown: false });
        unsafe { BAR = Some(&mut *bar as *mut CopyBar) };
        bar
    }

    pub fn show(&mut self, text: &str) {
        self.text = text.to_string();
        self.copied = false;
        self.note = NoteState::Idle;
        self.shown = true;
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_HIDE);
            SetTimer(Some(self.window), TIMER_HIDE, BAR_LIFETIME_MS, None);
        }
        self.redraw();
    }

    pub fn hide(&mut self) {
        self.shown = false;
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_HIDE);
            let _ = ShowWindow(self.window, SW_HIDE);
        }
    }

    /// The text was copied: say so, then go.
    pub fn mark_copied(&mut self) {
        self.copied = true;
        self.redraw();
        unsafe {
            SetTimer(Some(self.window), TIMER_HIDE, 900, None);
        }
    }

    /// The text was kept as a note, or couldn't be: say so, and go if it was.
    pub fn mark_note(&mut self, saved: bool) {
        self.note = if saved { NoteState::Added } else { NoteState::Failed };
        self.redraw();
        if saved {
            unsafe {
                SetTimer(Some(self.window), TIMER_HIDE, 900, None);
            }
        }
    }

    fn redraw(&mut self) {
        if !self.shown {
            return;
        }
        let (area, scale) = work_area();
        let fonts = Fonts::new(scale);
        let s = |v: f32| (v * scale).round() as i32;
        let width = s(320.0);
        let pad = s(14.0);
        let text_width = width - pad * 2;

        // Measure the wrapped text, up to 180 points tall like the Mac's.
        let Some(probe) = Canvas::new(1, 1) else { return };
        let mut wide: Vec<u16> = self.text.encode_utf16().collect();
        let mut rect = RECT { left: 0, top: 0, right: text_width, bottom: 0 };
        unsafe {
            let old = SelectObject(probe.dc, fonts.text.into());
            DrawTextW(probe.dc, &mut wide, &mut rect, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(probe.dc, old);
        }
        drop(probe);
        let text_h = rect.bottom.min(s(180.0));
        let header_h = s(20.0);
        let button_h = s(30.0);
        let height = pad + header_h + s(10.0) + text_h + s(10.0) + button_h + pad;

        let Some(canvas) = Canvas::new(width, height) else { return };
        let mut canvas = canvas;
        let faint = rgb(166, 166, 166);
        canvas.text(
            fonts.small_icons,
            ICON_CURSOR,
            RECT { left: pad, top: pad, right: pad + s(16.0), bottom: pad + header_h },
            faint,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        canvas.text(
            fonts.bold,
            "No text box was selected",
            RECT { left: pad + s(18.0), top: pad, right: width - pad - s(20.0), bottom: pad + header_h },
            faint,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let close = RECT { left: width - pad - s(20.0), top: pad, right: width - pad, bottom: pad + header_h };
        canvas.text(fonts.small_icons, ICON_CLOSE, close, faint, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let body_top = pad + header_h + s(10.0);
        canvas.text(
            fonts.text,
            &self.text,
            RECT { left: pad, top: body_top, right: width - pad, bottom: body_top + text_h },
            rgb(255, 255, 255),
            DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
        );
        let buttons_top = body_top + text_h + s(10.0);
        let half = (text_width - s(8.0)) / 2;
        let copy = RECT { left: pad, top: buttons_top, right: pad + half, bottom: buttons_top + button_h };
        let note = RECT { left: pad + half + s(8.0), top: buttons_top, right: width - pad, bottom: buttons_top + button_h };
        canvas.rounded(copy, button_h / 2, rgb(255, 255, 255));
        canvas.rounded(note, button_h / 2, rgb(60, 60, 60));
        let copy_label = if self.copied { format!("{ICON_CHECK}  Copied") } else { format!("{ICON_COPY}  Copy") };
        let (glyph, word) = copy_label.split_at(copy_label.find(' ').unwrap_or(0));
        let glyph_w = s(18.0);
        let word_w = measure(canvas.dc, fonts.bold, word.trim()).0;
        let start = copy.left + (half - glyph_w - word_w) / 2;
        canvas.text(
            fonts.small_icons,
            glyph,
            RECT { left: start, top: copy.top, right: start + glyph_w, bottom: copy.bottom },
            rgb(0, 0, 0),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        canvas.text(
            fonts.bold,
            word.trim(),
            RECT { left: start + glyph_w, top: copy.top, right: copy.right, bottom: copy.bottom },
            rgb(0, 0, 0),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let (note_glyph, note_word) = match self.note {
            NoteState::Idle => (ICON_NOTE, "Add to notes"),
            NoteState::Added => (ICON_CHECK, "Added"),
            NoteState::Failed => (ICON_RETRY, "Try again"),
        };
        let note_w = measure(canvas.dc, fonts.bold, note_word).0;
        let note_start = note.left + (note.right - note.left - glyph_w - note_w) / 2;
        canvas.text(
            fonts.small_icons,
            note_glyph,
            RECT { left: note_start, top: note.top, right: note_start + glyph_w, bottom: note.bottom },
            rgb(255, 255, 255),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        canvas.text(
            fonts.bold,
            note_word,
            RECT { left: note_start + glyph_w, top: note.top, right: note.right, bottom: note.bottom },
            rgb(255, 255, 255),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        self.buttons = vec![(close, CLICK_CLOSE_BAR), (copy, CLICK_COPY), (note, CLICK_ADD_NOTE)];
        canvas.cut(Shape { rect: (0.0, 0.0, width as f32, height as f32), radius: s(16.0) as f32, border: 0.5 * scale, border_alpha: 0.9 });
        // On the right edge, centred top to bottom.
        let x = area.right - width - s(12.0);
        let y = (area.top + area.bottom - height) / 2;
        canvas.present(self.window, x, y);
        show_no_activate(self.window);
    }

    fn on_click(&mut self, x: i32, y: i32) {
        if let Some((_, code)) = self.buttons.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
            unsafe {
                let _ = PostMessageW(Some(self.owner), WM_OVERLAY_CLICK, WPARAM(*code), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn bar_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let bar = BAR.and_then(|p| if (*p).window == window { Some(&mut *p) } else { None });
    match (msg, bar) {
        (WM_TIMER, Some(bar)) if wparam.0 == TIMER_HIDE => {
            bar.hide();
            LRESULT(0)
        }
        (WM_LBUTTONUP, Some(bar)) => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            bar.on_click(x, y);
            LRESULT(0)
        }
        (WM_MOUSEACTIVATE, _) => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(window, msg, wparam, lparam),
    }
}
