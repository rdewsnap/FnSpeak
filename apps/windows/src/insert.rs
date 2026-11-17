// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Puts text into whatever app has focus, the Windows counterpart of
//! TextInserter.swift.
//!
//! Default is paste: put the text on the clipboard, press Ctrl+V, then put
//! back what was there. The temporary text is marked so Windows' clipboard
//! history (Win+V), cloud clipboard and clipboard managers skip it. Apps
//! where pasting doesn't work can be set to insert straight into the
//! control or to have the text typed out.

use crate::config::vk;
use crate::win;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetGUIThreadInfo, GetWindowThreadProcessId, SendMessageTimeoutW, GUITHREADINFO, HWND_MESSAGE, SMTO_ABORTIFHUNG,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};

/// Marks the keys FnSpeak sends, so its own keyboard hook lets them through
/// untouched. "FnSp" in ASCII.
pub const INJECTED: usize = 0x466E_5370;

const CF_UNICODETEXT: u32 = 13;

/// Seconds before the clipboard is put back after pasting. Slow apps read
/// the clipboard well after Ctrl+V; restoring too soon pastes the old
/// contents. FNSPEAK_CLIPBOARD_RESTORE_DELAY sets it, like the Mac's hidden
/// `clipboardRestoreDelay`.
fn restore_delay() -> Duration {
    let seconds = std::env::var("FNSPEAK_CLIPBOARD_RESTORE_DELAY").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.6);
    Duration::from_secs_f64(seconds.clamp(0.1, 5.0))
}

// ---- Sending keys ----

fn key_input(code: u32, scan: u32, extended: bool, down: bool) -> INPUT {
    let scan = if scan == 0 { unsafe { MapVirtualKeyW(code, MAPVK_VK_TO_VSC) } } else { scan & 0xFF };
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended || is_extended(code) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(code as u16), wScan: scan as u16, dwFlags: flags, time: 0, dwExtraInfo: INJECTED },
        },
    }
}

fn is_extended(code: u32) -> bool {
    matches!(code, vk::RCONTROL | vk::RMENU | vk::LWIN | vk::RWIN | 0x21..=0x28 | 0x2D | 0x2E | 0x5D)
}

/// Send key presses, marked as FnSpeak's own.
pub fn send_keys(keys: &[(u32, u32, bool, bool)]) {
    let inputs: Vec<INPUT> = keys.iter().map(|&(code, scan, extended, down)| key_input(code, scan, extended, down)).collect();
    if !inputs.is_empty() {
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    }
}

fn tap(code: u32, with_ctrl: bool, with_shift: bool) {
    let mut keys = Vec::new();
    if with_ctrl {
        keys.push((vk::LCONTROL, 0, false, true));
    }
    if with_shift {
        keys.push((vk::LSHIFT, 0, false, true));
    }
    keys.push((code, 0, false, true));
    keys.push((code, 0, false, false));
    if with_shift {
        keys.push((vk::LSHIFT, 0, false, false));
    }
    if with_ctrl {
        keys.push((vk::LCONTROL, 0, false, false));
    }
    send_keys(&keys);
}

fn is_down(code: u32) -> bool {
    unsafe { GetAsyncKeyState(code as i32) as u16 & 0x8000 != 0 }
}

/// Wait for the user to let go of modifier keys, so Ctrl+V doesn't arrive
/// as Ctrl+Alt+V or Win+Ctrl+V. Gives up after half a second.
fn wait_for_modifiers() {
    wait_for(&[vk::LMENU, vk::RMENU, vk::LWIN, vk::RWIN, vk::LSHIFT, vk::RSHIFT, vk::RCONTROL]);
}

/// The same, Left Ctrl included, before selecting with Shift+Left: with Ctrl
/// still down from Ctrl+Alt+Z each press would select a whole word.
fn wait_for_all_modifiers() {
    wait_for(&[vk::LMENU, vk::RMENU, vk::LWIN, vk::RWIN, vk::LSHIFT, vk::RSHIFT, vk::RCONTROL, vk::LCONTROL]);
}

fn wait_for(keys: &[u32]) {
    let started = Instant::now();
    while keys.iter().any(|&k| is_down(k)) && started.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- The clipboard ----

/// One saved clipboard format.
struct Saved {
    format: u32,
    data: Vec<u8>,
}

/// Formats that aren't plain memory (bitmaps, metafiles, palettes, owner
/// display) can't be copied byte for byte. Windows makes the bitmap ones
/// again from the DIB, which is plain memory and is saved.
fn is_handle_format(format: u32) -> bool {
    matches!(format, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E) || (0x300..=0x3FF).contains(&format)
}

struct Clipboard;

impl Clipboard {
    /// Open the clipboard, retrying while another app has it.
    fn open(owner: HWND) -> Option<Clipboard> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Some(Clipboard);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        log::error!("Clipboard: another app kept it open");
        None
    }

    fn snapshot(&self) -> Vec<Saved> {
        let mut saved = Vec::new();
        let mut format = 0;
        loop {
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            if is_handle_format(format) {
                continue;
            }
            let Ok(handle) = (unsafe { GetClipboardData(format) }) else { continue };
            let global = HGLOBAL(handle.0);
            let size = unsafe { GlobalSize(global) };
            if size == 0 || size > 256 * 1024 * 1024 {
                continue;
            }
            let ptr = unsafe { GlobalLock(global) };
            if ptr.is_null() {
                continue;
            }
            let data = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
            unsafe {
                let _ = GlobalUnlock(global);
            }
            saved.push(Saved { format, data });
        }
        saved
    }

    fn put(&self, format: u32, bytes: &[u8]) -> bool {
        unsafe {
            let Ok(global) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return false };
            let ptr = GlobalLock(global);
            if ptr.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(global);
            // On success the clipboard owns the memory.
            SetClipboardData(format, Some(HANDLE(global.0))).is_ok()
        }
    }

    fn put_text(&self, text: &str) -> bool {
        // Windows apps expect CRLF line breaks on the clipboard.
        let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n");
        let wide: Vec<u16> = crlf.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        self.put(CF_UNICODETEXT, bytes)
    }

    /// Ask clipboard history, the cloud clipboard and clipboard managers to
    /// leave this content alone.
    fn mark_private(&self) {
        let zero = 0u32.to_le_bytes();
        for name in ["ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
            let format = unsafe { RegisterClipboardFormatW(&windows::core::HSTRING::from(name)) };
            if format != 0 {
                self.put(format, &zero);
            }
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

// ---- The insert thread ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pasted,
    /// Left on the clipboard: there was nowhere to put it, or the app is
    /// running as administrator.
    Copied,
    Failed,
}

enum Job {
    Insert { text: String, method: Method, press_enter: bool, reply: Sender<Outcome> },
    Copy { text: String, reply: Sender<Outcome> },
    ReplacePrevious { count: usize, text: String, reply: Sender<Outcome> },
    PressReturn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Paste,
    /// EM_REPLACESEL into a classic edit control, else paste.
    Direct,
    Type,
}

impl Method {
    pub fn from_name(name: Option<&str>) -> Method {
        match name {
            Some("ax") => Method::Direct,
            Some("type") => Method::Type,
            _ => Method::Paste,
        }
    }
}

fn thread() -> &'static Mutex<Sender<Job>> {
    static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("insert".into())
            .spawn(move || {
                // The clipboard needs a window to own what's put on it.
                let owner = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        windows::core::w!("STATIC"),
                        windows::core::w!("FnSpeak clipboard"),
                        WINDOW_STYLE(0),
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        None,
                        None,
                    )
                }
                .unwrap_or_default();
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Insert { text, method, press_enter, reply } => {
                            let (outcome, restore) = insert(owner, &text, method);
                            if press_enter && outcome == Outcome::Pasted {
                                // Let the app take in the paste first: 0.15 s
                                // after Ctrl+V, as TextInserter.swift does.
                                std::thread::sleep(Duration::from_millis(150));
                                tap(vk::RETURN, false, false);
                            }
                            // Reported as soon as it's pasted. The clipboard
                            // goes back afterwards, so the pill, swap-to-raw
                            // and the edit watch don't wait 0.6 s for it.
                            let _ = reply.send(outcome);
                            if let Some(restore) = restore {
                                restore.finish(owner);
                            }
                        }
                        Job::Copy { text, reply } => {
                            let _ = reply.send(copy(owner, &text));
                        }
                        Job::ReplacePrevious { count, text, reply } => {
                            wait_for_all_modifiers();
                            for _ in 0..count {
                                tap(vk::LEFT, false, true);
                            }
                            let (outcome, restore) = paste(owner, &text);
                            let _ = reply.send(outcome);
                            if let Some(restore) = restore {
                                restore.finish(owner);
                            }
                        }
                        Job::PressReturn => {
                            wait_for_modifiers();
                            tap(vk::RETURN, false, false);
                        }
                    }
                }
            })
            .expect("insert thread");
        Mutex::new(tx)
    })
}

fn submit(job: Job) {
    let _ = thread().lock().unwrap_or_else(|e| e.into_inner()).send(job);
}

/// Insert `text` into the app in front. Blocks until done (well under a
/// second); call it off the UI thread or use the `reply` form.
pub fn insert_text(text: &str, method: Method, press_enter: bool) -> Outcome {
    let (reply, rx) = channel();
    submit(Job::Insert { text: text.to_string(), method, press_enter, reply });
    rx.recv_timeout(Duration::from_secs(10)).unwrap_or(Outcome::Failed)
}

/// Put `text` on the clipboard and leave it there.
pub fn copy_text(text: &str) -> Outcome {
    let (reply, rx) = channel();
    submit(Job::Copy { text: text.to_string(), reply });
    rx.recv_timeout(Duration::from_secs(5)).unwrap_or(Outcome::Failed)
}

/// Select the previous `count` characters and paste `text` over them, for
/// the swap-to-raw shortcut right after a dictation.
pub fn replace_previous(count: usize, text: &str) -> Outcome {
    let (reply, rx) = channel();
    submit(Job::ReplacePrevious { count, text: text.to_string(), reply });
    rx.recv_timeout(Duration::from_secs(10)).unwrap_or(Outcome::Failed)
}

/// "Send it" on its own: press Return in what's already typed.
pub fn press_return() {
    submit(Job::PressReturn);
}

fn insert(owner: HWND, text: &str, method: Method) -> (Outcome, Option<Restore>) {
    if text.is_empty() {
        return (Outcome::Pasted, None);
    }
    let front = win::foreground();
    // Windows drops a normal app's keystrokes into an administrator's
    // window. Leave the text where the user can paste it themselves.
    if win::is_elevated_window(front) {
        log::info!("The app in front runs as administrator; leaving the text on the clipboard");
        let outcome = match copy(owner, text) {
            Outcome::Failed => Outcome::Failed,
            _ => Outcome::Copied,
        };
        return (outcome, None);
    }
    match method {
        Method::Paste => paste(owner, text),
        Method::Type => {
            wait_for_modifiers();
            type_out(text);
            (Outcome::Pasted, None)
        }
        Method::Direct => {
            if replace_selection(front, text) {
                (Outcome::Pasted, None)
            } else {
                paste(owner, text)
            }
        }
    }
}

fn copy(owner: HWND, text: &str) -> Outcome {
    let Some(clipboard) = Clipboard::open(owner) else { return Outcome::Failed };
    if unsafe { EmptyClipboard() }.is_err() || !clipboard.put_text(text) {
        return Outcome::Failed;
    }
    Outcome::Copied
}

/// What was on the clipboard before a paste, to put back once the app has
/// had time to read the dictation off it.
struct Restore {
    saved: Vec<Saved>,
    sequence: u32,
    pasted_at: Instant,
}

impl Restore {
    fn finish(self, owner: HWND) {
        std::thread::sleep(restore_delay().saturating_sub(self.pasted_at.elapsed()));
        // Don't clobber something the user copied in the meantime.
        if unsafe { GetClipboardSequenceNumber() } != self.sequence {
            return;
        }
        if let Some(clipboard) = Clipboard::open(owner) {
            let _ = unsafe { EmptyClipboard() };
            for item in &self.saved {
                clipboard.put(item.format, &item.data);
            }
            // Putting the old contents back shouldn't add a second copy to
            // clipboard history either.
            if !self.saved.is_empty() {
                clipboard.mark_private();
            }
        }
    }
}

/// Put `text` on the clipboard and press Ctrl+V. The old clipboard is
/// returned for the caller to put back.
fn paste(owner: HWND, text: &str) -> (Outcome, Option<Restore>) {
    let saved;
    {
        let Some(clipboard) = Clipboard::open(owner) else { return (Outcome::Failed, None) };
        saved = clipboard.snapshot();
        if unsafe { EmptyClipboard() }.is_err() || !clipboard.put_text(text) {
            return (Outcome::Failed, None);
        }
        clipboard.mark_private();
    }
    let sequence = unsafe { GetClipboardSequenceNumber() };

    wait_for_modifiers();
    // Right Ctrl may still be down from the hotkey in the app's eyes if it
    // was passed through; pressing Left Ctrl as well is harmless.
    tap(vk::V, true, false);
    (Outcome::Pasted, Some(Restore { saved, sequence, pasted_at: Instant::now() }))
}

/// Type the text as Unicode key presses, for apps that ignore pastes.
fn type_out(text: &str) {
    let units: Vec<u16> = text.replace("\r\n", "\n").encode_utf16().collect();
    for chunk in units.chunks(20) {
        let mut inputs = Vec::with_capacity(chunk.len() * 2);
        for &unit in chunk {
            if unit == b'\n' as u16 {
                inputs.push(key_input(vk::RETURN, 0, false, true));
                inputs.push(key_input(vk::RETURN, 0, false, false));
                continue;
            }
            for down in [true, false] {
                let flags = if down { KEYEVENTF_UNICODE } else { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP };
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: INJECTED },
                    },
                });
            }
        }
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(4));
    }
}

/// Replace the selection in the focused classic edit or rich edit control.
fn replace_selection(front: HWND, text: &str) -> bool {
    const EM_REPLACESEL: u32 = 0x00C2;
    let thread = unsafe { GetWindowThreadProcessId(front, None) };
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_err() || info.hwndFocus.0.is_null() {
        return false;
    }
    let class = win::class_name(info.hwndFocus).to_lowercase();
    if !(class == "edit" || class.starts_with("richedit")) {
        return false;
    }
    let wide = win::wide(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
    let mut result = 0usize;
    unsafe {
        SendMessageTimeoutW(
            info.hwndFocus,
            EM_REPLACESEL,
            WPARAM(1),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut result),
        );
    }
    true
}

/// Characters as the caret counts them, for selecting a dictation back.
pub fn caret_length(text: &str) -> usize {
    text.replace("\r\n", "\n").chars().count()
}
