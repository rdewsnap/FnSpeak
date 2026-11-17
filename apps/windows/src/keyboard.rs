// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The low-level keyboard hook that watches the dictation hotkey, the
//! Windows counterpart of the event tap in HotkeyMonitor.swift.
//!
//! The hook runs on a thread of its own with its own message loop. Windows
//! drops a hook that keeps it waiting (about a second), and the keys pressed
//! meanwhile are lost, so the hook decides on the spot with the state
//! machine in `hotkey.rs`, posts what to do to the tray's window and
//! returns. Nothing in it waits on the microphone or the engine.
//!
//! Things the hook can't see, and what's done about each:
//! - Windows silently removes a hook that was too slow. Raw input sees
//!   every keystroke too; if it sees keys the hook missed while the app in
//!   front is an ordinary one, the hook is put back.
//! - Keys pressed in an app running as administrator never reach a normal
//!   app's hook. If the hotkey is held down there, the tray is told so it
//!   can say why nothing happened.
//! - A release that happened on the lock screen, the UAC prompt or in an
//!   administrator's window never arrives. Keys the machine thinks are down
//!   are checked against the keyboard, and a missing release is made up.

use crate::config::Hotkey;
use crate::hotkey::{Action, Config, Inject, KeyEvent, Machine, World};
use crate::insert;
use crate::win;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE,
    RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Messages posted to the tray's window. wParam carries the detail.
pub const WM_HOTKEY_ACTION: u32 = WM_APP + 1;
/// The hotkey is held in an app running as administrator.
pub const WM_HOTKEY_BLOCKED: u32 = WM_APP + 2;

// Messages to the hook thread.
const WM_KB_CONFIG: u32 = WM_APP + 10;
const WM_KB_ENDED: u32 = WM_APP + 11;
const WM_KB_ELSEWHERE: u32 = WM_APP + 12;
const WM_KB_RESET: u32 = WM_APP + 13;
const WM_KB_REINSTALL: u32 = WM_APP + 14;
const WM_KB_QUIT: u32 = WM_APP + 15;
const WM_KB_RAW: u32 = WM_APP + 16;

const TIMER_TAP: usize = 1;
const TIMER_WATCHDOG: usize = 2;
const WATCHDOG_MS: u32 = 250;

/// What the tray shares with the hook, read on every event.
pub struct Shared {
    pub paused: AtomicBool,
    pub heard_speech: AtomicBool,
    /// The process a dictation was just pasted into; 0 for none. Ctrl+Alt+Z
    /// only swaps while that app is still in front.
    pub swap_pid: AtomicU32,
    /// The hotkey recorder in the main window is listening; keys are left alone.
    pub suspended: AtomicBool,
    tray: AtomicU32,
    thread: AtomicU32,
    config: Mutex<Option<Config>>,
}

pub fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| Shared {
        paused: AtomicBool::new(false),
        heard_speech: AtomicBool::new(false),
        swap_pid: AtomicU32::new(0),
        suspended: AtomicBool::new(false),
        tray: AtomicU32::new(0),
        thread: AtomicU32::new(0),
        config: Mutex::new(None),
    })
}

pub fn action_code(action: Action) -> usize {
    match action {
        Action::Start => 1,
        Action::Finish => 2,
        Action::Cancel => 3,
        Action::HandsFree => 4,
        Action::SwapToRaw => 5,
        Action::Paused => 6,
    }
}

pub fn action_from(code: usize) -> Option<Action> {
    Some(match code {
        1 => Action::Start,
        2 => Action::Finish,
        3 => Action::Cancel,
        4 => Action::HandsFree,
        5 => Action::SwapToRaw,
        6 => Action::Paused,
        _ => return None,
    })
}

struct State {
    machine: Machine,
    hook: Option<HHOOK>,
    /// When the hook last saw a key.
    last_hook_key: Instant,
    /// A raw-input key the hook should also have seen: (vk, when).
    raw_unmatched: Option<(u32, Instant)>,
    /// The hotkey was seen held in an administrator's window this press.
    told_blocked: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn post_tray(msg: u32, wparam: usize) {
    let tray = shared().tray.load(Ordering::Relaxed);
    if tray != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(tray as usize as *mut _)), msg, WPARAM(wparam), LPARAM(0));
        }
    }
}

fn post_thread(msg: u32, wparam: usize) {
    let thread = shared().thread.load(Ordering::Relaxed);
    if thread != 0 {
        unsafe {
            let _ = PostThreadMessageW(thread, msg, WPARAM(wparam), LPARAM(0));
        }
    }
}

/// Start the hook thread. `tray` gets WM_HOTKEY_ACTION messages.
pub fn start(tray: HWND, config: Config) {
    let s = shared();
    s.tray.store(tray.0 as usize as u32, Ordering::Relaxed);
    *s.config.lock().unwrap_or_else(|e| e.into_inner()) = Some(config);
    std::thread::Builder::new().name("keyboard-hook".into()).spawn(move || run(config)).expect("hook thread");
}

pub fn set_config(config: Config) {
    *shared().config.lock().unwrap_or_else(|e| e.into_inner()) = Some(config);
    post_thread(WM_KB_CONFIG, 0);
}

/// The recording ended some way other than the hotkey.
pub fn recording_ended() {
    post_thread(WM_KB_ENDED, 0);
}

/// A recording was started from the pill: the next press finishes it.
pub fn recording_started_elsewhere() {
    post_thread(WM_KB_ELSEWHERE, 0);
}

/// Forget which keys are down, after a lock, sleep or session switch.
pub fn reset() {
    post_thread(WM_KB_RESET, 0);
}

/// Put the hook back, e.g. after the machine wakes.
pub fn reinstall() {
    post_thread(WM_KB_REINSTALL, 0);
}

pub fn stop() {
    post_thread(WM_KB_QUIT, 0);
}

/// A window of FnSpeak's own (the notes bar) has the keyboard, or no longer
/// does. While this process has raw keyboard input registered and one of its
/// windows is in front, Windows stops calling its low-level hook, so the
/// hotkey would go deaf inside the notes bar. The raw-input watchdog is
/// switched off for that while.
pub fn own_window_focused(focused: bool) {
    post_thread(WM_KB_RAW, focused as usize);
}

fn install() -> Option<HHOOK> {
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(module.into()), 0) } {
        Ok(hook) => Some(hook),
        Err(e) => {
            log::error!("Couldn't install the keyboard hook: {e}");
            None
        }
    }
}

fn reinstall_hook(state: &mut State, why: &str) {
    if let Some(old) = state.hook.take() {
        unsafe {
            let _ = UnhookWindowsHookEx(old);
        }
    }
    state.hook = install();
    log::info!("Keyboard hook put back ({why})");
}

fn run(config: Config) {
    let thread = unsafe { GetCurrentThreadId() };
    shared().thread.store(thread, Ordering::Relaxed);
    let hook = install();
    if hook.is_some() {
        log::info!("Keyboard hook installed on its own thread");
    }
    STATE.with(|s| {
        *s.borrow_mut() =
            Some(State { machine: Machine::new(config), hook, last_hook_key: Instant::now(), raw_unmatched: None, told_blocked: false })
    });
    let raw_window = create_raw_input_window();
    unsafe {
        SetTimer(None, TIMER_WATCHDOG, WATCHDOG_MS, None);
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        match msg.message {
            WM_TIMER if msg.hwnd.0.is_null() => {
                on_timer();
            }
            WM_KB_CONFIG => {
                if let Some(config) = *shared().config.lock().unwrap_or_else(|e| e.into_inner()) {
                    with_state(|s| s.machine.set_config(config));
                }
            }
            WM_KB_ENDED => {
                with_state(|s| s.machine.recording_ended());
            }
            WM_KB_ELSEWHERE => {
                with_state(|s| s.machine.recording_started_elsewhere());
            }
            WM_KB_RESET => {
                // Whatever the tray was recording, it drops itself.
                with_state(|s| s.machine.reset());
            }
            WM_KB_REINSTALL => {
                with_state(|s| reinstall_hook(s, "asked to"));
            }
            WM_KB_RAW => {
                if let Some(window) = raw_window {
                    watch_raw_input(window, msg.wParam.0 == 0);
                }
                // Keys the hook missed while it was blind aren't its fault.
                with_state(|s| s.raw_unmatched = None);
            }
            WM_KB_QUIT => break,
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
    with_state(|s| {
        if let Some(hook) = s.hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    });
    if let Some(window) = raw_window {
        unsafe {
            let _ = DestroyWindow(window);
        }
    }
}

fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn world() -> World {
    let s = shared();
    let swap_pid = s.swap_pid.load(Ordering::Relaxed);
    World {
        paused: s.paused.load(Ordering::Relaxed),
        heard_speech: s.heard_speech.load(Ordering::Relaxed),
        can_swap: swap_pid != 0 && win::window_pid(win::foreground()) == swap_pid,
    }
}

fn now_ms() -> u32 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
}

fn physically_down(key: u32) -> bool {
    unsafe { GetAsyncKeyState(key as i32) as u16 & 0x8000 != 0 }
}

fn deliver(actions: Vec<Action>) {
    for action in actions {
        post_tray(WM_HOTKEY_ACTION, action_code(action));
    }
}

fn arm_tap_timer(machine: &Machine) {
    unsafe {
        match machine.deadline() {
            Some(deadline) => {
                let wait = deadline.wrapping_sub(now_ms()) as i32;
                SetTimer(None, TIMER_TAP, wait.max(1) as u32, None);
            }
            None => {
                let _ = KillTimer(None, TIMER_TAP);
            }
        }
    }
}

fn on_timer() {
    let now = now_ms();
    with_state(|s| {
        // The double-tap window.
        if s.machine.deadline().is_some_and(|d| now.wrapping_sub(d) as i32 >= 0) {
            let actions = s.machine.tick(now);
            deliver(actions);
        }
        arm_tap_timer(&s.machine);

        // Releases the hook never saw.
        for key in s.machine.keys_to_verify() {
            if !physically_down(key) {
                deliver(s.machine.forget_key(key, now));
            }
        }

        let front = win::foreground();
        let config = s.machine.config;
        let hotkey_held = physically_down(config.hotkey.vk) && (config.hotkey.modifiers == 0 || config.hotkey.is_ctrl_win());
        let machine_saw = s.machine.is_down(config.hotkey.vk);
        if hotkey_held && !machine_saw && !s.told_blocked && win::is_elevated_window(front) {
            s.told_blocked = true;
            post_tray(WM_HOTKEY_BLOCKED, 0);
        }
        if !hotkey_held {
            s.told_blocked = false;
        }

        // Raw input saw a key the hook didn't, in an app the hook can see:
        // Windows has taken the hook away.
        if let Some((_, at)) = s.raw_unmatched {
            if at.elapsed().as_millis() > 300 {
                s.raw_unmatched = None;
                if s.last_hook_key < at && !win::is_elevated_window(front) {
                    reinstall_hook(s, "Windows removed it after a slow moment");
                }
            }
        }
    });
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    // FnSpeak's own keys (pastes, replayed shortcuts) go straight through.
    if info.dwExtraInfo == insert::INJECTED || shared().suspended.load(Ordering::Relaxed) {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    // AltGr's made-up Left Ctrl reports scan code 0x21D, which the machine looks for.
    let event = KeyEvent { vk: info.vkCode, scan: info.scanCode, extended: info.flags.0 & LLKHF_EXTENDED.0 != 0, down, time: info.time };
    let world = world();

    let outcome = with_state(|s| {
        s.last_hook_key = Instant::now();
        s.raw_unmatched = None;
        // Keys that came up where the hook couldn't see.
        let mut stale = Vec::new();
        for key in s.machine.keys_to_verify() {
            if key != event.vk && !physically_down(key) {
                stale.extend(s.machine.forget_key(key, event.time));
            }
        }
        let mut outcome = s.machine.handle(event, world);
        stale.append(&mut outcome.actions);
        outcome.actions = stale;
        arm_tap_timer(&s.machine);
        outcome
    });
    let Some(outcome) = outcome else { return CallNextHookEx(None, code, wparam, lparam) };
    if !outcome.inject.is_empty() {
        let keys: Vec<(u32, u32, bool, bool)> = outcome.inject.iter().map(|k: &Inject| (k.vk, k.scan & 0xFF, k.extended, k.down)).collect();
        insert::send_keys(&keys);
    }
    deliver(outcome.actions);
    if outcome.swallow {
        LRESULT(1)
    } else {
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// A hidden window that gets raw keyboard input, to notice when the hook
/// has gone missing.
fn create_raw_input_window() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(raw_proc),
            hInstance: instance.into(),
            lpszClassName: w!("FnSpeakRawInput"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window =
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("FnSpeakRawInput"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance.into()), None)
                .ok()?;
        watch_raw_input(window, true);
        Some(window)
    }
}

/// Start or stop hearing raw keyboard input.
fn watch_raw_input(window: HWND, on: bool) {
    let device = if on {
        RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: window }
    } else {
        RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_REMOVE, hwndTarget: HWND::default() }
    };
    if let Err(e) = unsafe { RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32) } {
        if on {
            log::warn!("Raw keyboard input isn't available, so a removed hook won't be noticed: {e}");
        }
    }
}

unsafe extern "system" fn raw_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        let mut raw = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let got = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut _),
            RID_INPUT,
            Some(&mut raw as *mut _ as *mut _),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        );
        if got != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD.0 {
            let key = raw.data.keyboard;
            let is_down = key.Message == WM_KEYDOWN || key.Message == WM_SYSKEYDOWN;
            // Raw input arrives after the hook has had its turn.
            if is_down && key.ExtraInformation as usize != insert::INJECTED && !Hotkey::is_modifier_key(key.VKey as u32) {
                with_state(|s| {
                    if s.last_hook_key.elapsed().as_millis() > 200 && s.raw_unmatched.is_none() {
                        s.raw_unmatched = Some((key.VKey as u32, Instant::now()));
                    }
                });
            }
        }
    }
    DefWindowProcW(window, msg, wparam, lparam)
}
