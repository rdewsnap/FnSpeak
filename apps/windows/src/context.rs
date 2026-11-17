//! What's on screen when a dictation starts, the Windows counterpart of
//! ContextReader.swift and EditWatcher.swift.
//!
//! The app in front comes from the foreground window: its exe name is the
//! app id the core picks a style from, its file description the friendly
//! name. The text before the cursor, whether there's a field to paste into,
//! and edits made to a dictation afterwards come from UI Automation.
//!
//! UI Automation calls cross into the other app and can hang when it does,
//! so they all run on one thread of their own and every request has a time
//! limit. A request that runs out gets an empty answer; the dictation goes
//! on without it.

use crate::win;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::*;

#[derive(Clone, Debug, Default)]
pub struct Foreground {
    pub hwnd: isize,
    pub pid: u32,
    /// The exe name, `slack.exe`.
    pub app_id: String,
    pub app_name: String,
    pub window_title: String,
    pub class: String,
}

/// The app in front. Cheap: a few calls into Windows, no UI Automation.
pub fn foreground() -> Foreground {
    let hwnd = win::foreground();
    if hwnd.0.is_null() {
        return Foreground::default();
    }
    let pid = win::window_pid(hwnd);
    let path = win::process_path(pid).unwrap_or_default();
    let app_id = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Foreground { hwnd: hwnd.0 as isize, pid, app_name: friendly_name(&path, &app_id), app_id, window_title: win::window_text(hwnd), class: win::class_name(hwnd) }
}

/// "Slack" for slack.exe, from the exe's version info, looked up once each.
pub fn friendly_name(path: &str, exe: &str) -> String {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        return hit.clone();
    }
    let name = file_description(path).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_string());
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_string(), name.clone());
    name
}

fn file_description(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    if path.is_empty() {
        return None;
    }
    let wide = win::wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(win::pcwstr(&wide), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(win::pcwstr(&wide), None, size, data.as_mut_ptr() as *mut _).ok()?;
        // The first language and code page the file lists.
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let query = win::wide("\\VarFileInfo\\Translation");
        if !VerQueryValueW(data.as_ptr() as *const _, win::pcwstr(&query), &mut ptr, &mut len).as_bool() || len < 4 {
            return None;
        }
        let pair = *(ptr as *const [u16; 2]);
        let key = win::wide(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", pair[0], pair[1]));
        if !VerQueryValueW(data.as_ptr() as *const _, win::pcwstr(&key), &mut ptr, &mut len).as_bool() || len == 0 {
            return None;
        }
        let chars = std::slice::from_raw_parts(ptr as *const u16, len as usize);
        Some(String::from_utf16_lossy(chars).trim_end_matches('\0').to_string())
    }
}

/// Windows that are the desktop or the taskbar: nothing to paste into.
pub fn is_shell_window(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "")
}

/// What has keyboard focus, as far as dictated text is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A text field: insert.
    Field,
    /// Something that plainly isn't one (a button, a list, a picture).
    Nothing,
    /// Can't tell. Plenty of apps say little through UI Automation, so
    /// this is treated as a field.
    Unknown,
}

/// Whether a finished dictation has nowhere to go. As on the Mac: besides
/// the plain case, a dictation that began in a field of this app, which
/// now only reports something vague, was clicked out of mid-dictation.
pub fn has_nowhere_to_go(started: Target, now: Target, same_app: bool) -> bool {
    match now {
        Target::Field => false,
        Target::Nothing => true,
        Target::Unknown => started == Target::Field && same_app,
    }
}

/// How long the cursor's context may take before a dictation goes on without it.
pub const CONTEXT_BUDGET: Duration = Duration::from_millis(250);

enum Request {
    TextBefore { max: usize, reply: Sender<String> },
    Target { reply: Sender<Target> },
    Watch { needle: String },
    WatchCheck { final_look: bool, force: bool, reply: Sender<Option<(String, String)>> },
    WatchTick { reply: Sender<Option<(String, String)>> },
    WatchStop,
}

fn worker() -> &'static Mutex<Sender<Request>> {
    static TX: OnceLock<Mutex<Sender<Request>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::Builder::new().name("ui-automation".into()).spawn(move || serve(rx)).expect("ui automation thread");
        Mutex::new(tx)
    })
}

fn ask<T: Default>(make: impl FnOnce(Sender<T>) -> Request, timeout: Duration) -> T {
    let (tx, rx) = channel();
    if worker().lock().unwrap_or_else(|e| e.into_inner()).send(make(tx)).is_err() {
        return T::default();
    }
    rx.recv_timeout(timeout).unwrap_or_default()
}

/// Text in the focused field up to the cursor, at most `max` characters.
/// Empty for password fields, and when the app won't say in time.
pub fn text_before(max: usize, timeout: Duration) -> String {
    ask(|reply| Request::TextBefore { max, reply }, timeout)
}

impl Default for Target {
    fn default() -> Self {
        Target::Unknown
    }
}

pub fn target(timeout: Duration) -> Target {
    ask(|reply| Request::Target { reply }, timeout)
}

/// Start watching `text`, just inserted into the focused field.
pub fn watch(text: &str) {
    let _ = worker().lock().unwrap_or_else(|e| e.into_inner()).send(Request::Watch { needle: text.trim().to_string() });
}

/// Look at the watched field once a second. Some((inserted, edited)) when
/// the user fixed something in the dictation.
pub fn watch_tick() -> Option<(String, String)> {
    ask(|reply| Request::WatchTick { reply }, Duration::from_millis(500))
}

/// The user moved on: one last look.
pub fn watch_finish() -> Option<(String, String)> {
    ask(|reply| Request::WatchCheck { final_look: true, force: true, reply }, Duration::from_millis(500))
}

pub fn watch_stop() {
    let _ = worker().lock().unwrap_or_else(|e| e.into_inner()).send(Request::WatchStop);
}

/// The EditWatcher's timings, from EditWatcher.swift.
const FIRST_CHECK: Duration = Duration::from_secs(8);
const CHECK_EVERY: Duration = Duration::from_secs(4);
const GIVE_UP_AFTER: Duration = Duration::from_secs(120);
/// Edits reaching further than this outside the dictation are other work.
const MAX_SPILL: usize = 200;

struct Watch {
    element: IUIAutomationElement,
    original: Vec<u16>,
    start: usize,
    end: usize,
    inserted_at: Instant,
    last_check: Instant,
    last_region: Option<Vec<u16>>,
    away: bool,
}

struct Uia {
    automation: IUIAutomation,
    watch: Option<Watch>,
}

fn serve(rx: Receiver<Request>) {
    let automation: Option<IUIAutomation> = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
    };
    let Some(automation) = automation else {
        log::error!("UI Automation isn't available; dictations go without on-screen text");
        while let Ok(request) = rx.recv() {
            drop(request);
        }
        return;
    };
    let mut uia = Uia { automation, watch: None };
    while let Ok(request) = rx.recv() {
        match request {
            Request::TextBefore { max, reply } => {
                let _ = reply.send(uia.text_before(max).unwrap_or_default());
            }
            Request::Target { reply } => {
                let _ = reply.send(uia.target());
            }
            Request::Watch { needle } => {
                // Pasting lands asynchronously; look once the app has caught up.
                std::thread::sleep(Duration::from_millis(600));
                uia.snapshot(&needle);
            }
            Request::WatchCheck { final_look, force, reply } => {
                let _ = reply.send(uia.check(final_look, force));
            }
            Request::WatchTick { reply } => {
                let _ = reply.send(uia.tick());
            }
            Request::WatchStop => uia.watch = None,
        }
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

impl Uia {
    fn focused(&self) -> Option<IUIAutomationElement> {
        let element = unsafe { self.automation.GetFocusedElement() }.ok()?;
        // Our own windows (the main window) don't count.
        let pid = unsafe { element.CurrentProcessId() }.ok()?;
        (pid as u32 != std::process::id()).then_some(element)
    }

    fn is_password(element: &IUIAutomationElement) -> bool {
        unsafe { element.CurrentIsPassword() }.map(|b| b.as_bool()).unwrap_or(true)
    }

    fn text_pattern(element: &IUIAutomationElement) -> Option<IUIAutomationTextPattern> {
        unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.ok()
    }

    fn value(element: &IUIAutomationElement) -> Option<String> {
        if let Some(text) = Self::text_pattern(element) {
            if let Ok(range) = unsafe { text.DocumentRange() } {
                if let Ok(s) = unsafe { range.GetText(200_000) } {
                    return Some(s.to_string());
                }
            }
        }
        let value = unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }.ok()?;
        unsafe { value.CurrentValue() }.ok().map(|s| s.to_string())
    }

    /// Text from the start of the field to the caret.
    fn up_to_caret(element: &IUIAutomationElement, max: i32) -> Option<String> {
        let text = Self::text_pattern(element)?;
        let selection = unsafe { text.GetSelection() }.ok()?;
        if unsafe { selection.Length() }.ok()? < 1 {
            return None;
        }
        let caret = unsafe { selection.GetElement(0) }.ok()?;
        let range = unsafe { text.DocumentRange() }.ok()?;
        unsafe { range.MoveEndpointByRange(TextPatternRangeEndpoint_End, &caret, TextPatternRangeEndpoint_Start) }.ok()?;
        unsafe { range.GetText(max) }.ok().map(|s| s.to_string())
    }

    fn text_before(&self, max: usize) -> Option<String> {
        let element = self.focused()?;
        if Self::is_password(&element) {
            return None;
        }
        // Read the whole run to the caret (cheap for normal fields) and keep the tail.
        let text = Self::up_to_caret(&element, 100_000)?;
        let chars: Vec<char> = text.chars().collect();
        Some(chars[chars.len().saturating_sub(max)..].iter().collect())
    }

    fn target(&self) -> Target {
        let Some(element) = self.focused() else { return Target::Unknown };
        let Ok(kind) = (unsafe { element.CurrentControlType() }) else { return Target::Unknown };
        if kind == UIA_EditControlTypeId || kind == UIA_DocumentControlTypeId || kind == UIA_ComboBoxControlTypeId {
            return Target::Field;
        }
        if let Ok(value) = unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) } {
            if unsafe { value.CurrentIsReadOnly() }.map(|b| !b.as_bool()).unwrap_or(false) {
                return Target::Field;
            }
        }
        let clearly_not = [
            UIA_ButtonControlTypeId,
            UIA_CheckBoxControlTypeId,
            UIA_RadioButtonControlTypeId,
            UIA_ListItemControlTypeId,
            UIA_TreeItemControlTypeId,
            UIA_MenuItemControlTypeId,
            UIA_TabItemControlTypeId,
            UIA_ImageControlTypeId,
            UIA_HyperlinkControlTypeId,
            UIA_SliderControlTypeId,
            UIA_ScrollBarControlTypeId,
            UIA_DataItemControlTypeId,
            UIA_HeaderItemControlTypeId,
            UIA_SplitButtonControlTypeId,
            UIA_TableControlTypeId,
            UIA_ListControlTypeId,
            UIA_TreeControlTypeId,
        ];
        if clearly_not.contains(&kind) {
            Target::Nothing
        } else {
            Target::Unknown
        }
    }

    // The edit watcher, after EditWatcher.swift.

    fn snapshot(&mut self, needle: &str) {
        self.watch = None;
        if needle.is_empty() {
            return;
        }
        let Some(element) = self.focused() else { return };
        if Self::is_password(&element) {
            return;
        }
        let Some(value) = Self::value(&element) else { return };
        let field = utf16(&value);
        if field.len() >= 200_000 {
            return;
        }
        let caret = Self::up_to_caret(&element, 200_000).map(|t| utf16(&t).len()).unwrap_or(field.len()).min(field.len());
        // The occurrence ending nearest the caret is the one just inserted.
        let needle = utf16(needle);
        let Some(start) = (0..=caret.saturating_sub(needle.len())).rev().find(|&i| field[i..].starts_with(&needle)) else { return };
        let now = Instant::now();
        self.watch = Some(Watch { element, original: field, start, end: start + needle.len(), inserted_at: now, last_check: now, last_region: None, away: false });
    }

    fn tick(&mut self) -> Option<(String, String)> {
        let w = self.watch.as_ref()?;
        let age = w.inserted_at.elapsed();
        if age >= GIVE_UP_AFTER {
            return self.check(true, true);
        }
        let away = match self.focused() {
            Some(f) => !unsafe { self.automation.CompareElements(&f, &w.element) }.map(|b| b.as_bool()).unwrap_or(false),
            None => true,
        };
        if away != w.away {
            if let Some(w) = self.watch.as_mut() {
                w.away = away;
            }
            // Leaving the field is the natural end of a fix-up.
            return if away { self.check(false, true) } else { None };
        }
        if !away && age >= FIRST_CHECK && w.last_check.elapsed() >= CHECK_EVERY {
            return self.check(false, false);
        }
        None
    }

    /// Compare the field with what was inserted. Without `force`, only
    /// report an edit once it has held still between two looks.
    fn check(&mut self, final_look: bool, force: bool) -> Option<(String, String)> {
        let mut w = self.watch.take()?;
        let Some(value) = Self::value(&w.element) else { return None };
        w.last_check = Instant::now();
        let now = utf16(&value);
        let result = match region(&w, &now) {
            None => None,
            Some((inserted, edited)) if inserted == edited => None,
            Some((_, edited)) if !force && Some(&edited) != w.last_region.as_ref() => {
                w.last_region = Some(edited);
                None
            }
            Some((inserted, edited)) => {
                return Some((String::from_utf16_lossy(&inserted), String::from_utf16_lossy(&edited)));
            }
        };
        if !final_look {
            self.watch = Some(w);
        }
        result
    }
}

/// The dictated region before and after editing: whatever lies between the
/// unchanged text in front of it and the unchanged text behind it.
fn region(w: &Watch, now: &[u16]) -> Option<(Vec<u16>, Vec<u16>)> {
    let old = &w.original;
    let mut prefix = 0;
    while prefix < old.len().min(now.len()).min(w.start) && old[prefix] == now[prefix] {
        prefix += 1;
    }
    let tail = old.len() - w.end;
    let mut suffix = 0;
    while suffix < tail.min(now.len() - prefix) && old[old.len() - 1 - suffix] == now[now.len() - 1 - suffix] {
        suffix += 1;
    }
    if w.start - prefix > MAX_SPILL || tail - suffix > MAX_SPILL {
        return None;
    }
    let inserted = old[prefix..old.len() - suffix].to_vec();
    let mut edited = now[prefix..now.len() - suffix].to_vec();
    // Anything typed after the dictation is new writing, not a fix.
    let cap = inserted.len() * 2 + MAX_SPILL;
    edited.truncate(cap);
    Some((inserted, edited))
}
