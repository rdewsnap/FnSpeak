// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What detect.rs decides from: the windows on screen, and whether an app
//! other than FnSpeak is capturing from a microphone. The Mac asks Core
//! Audio whether the default input is running somewhere; here each active
//! capture device's audio sessions say who is recording right now, which
//! also leaves out FnSpeak's own dictation.

use super::detect::{self, Window};
use crate::win;
use windows::core::Interface;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Media::Audio::{
    eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};

/// One look at the screen and the microphone.
#[derive(Clone, Copy, Debug, Default)]
pub struct CallCheck {
    /// The call app that looks mid-call while the microphone is in use by
    /// something other than FnSpeak, for when there's no calendar event.
    pub in_call: Option<&'static str>,
    /// The call app in use, for during a calendar event.
    pub in_use: Option<&'static str>,
}

/// Takes a few milliseconds; call it off the tray's thread.
pub fn check() -> CallCheck {
    let capturing = capturing_processes();
    let elsewhere = capturing.iter().any(|&pid| pid != 0 && exe_name(pid).is_some_and(|exe| exe != "fnspeak.exe"));
    let windows = windows();
    let front = win::foreground();
    let front = exe_name(win::window_pid(front)).map(|exe| Window::new(&exe, &win::window_text(front)));
    let in_call = if elsewhere { detect::app_in_call(&windows) } else { None };
    let in_use = detect::app_in_use(front.as_ref(), &windows, elsewhere);
    log::debug!("Call check: {} capturing, elsewhere {elsewhere}, in a call {in_call:?}, in use {in_use:?}", capturing.len());
    CallCheck { in_call, in_use }
}

fn exe_name(pid: u32) -> Option<String> {
    let path = win::process_path(pid)?;
    std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_lowercase())
}

/// Visible top-level windows with a title.
fn windows() -> Vec<Window> {
    unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<HWND>);
        if IsWindowVisible(hwnd).as_bool() {
            list.push(hwnd);
        }
        BOOL(1)
    }
    let mut handles: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut handles as *mut _ as isize));
    }
    handles
        .into_iter()
        .filter_map(|hwnd| {
            let title = win::window_text(hwnd);
            if title.is_empty() {
                return None;
            }
            Some(Window::new(&exe_name(win::window_pid(hwnd))?, &title))
        })
        .collect()
}

/// Processes with an active audio session on any capture device.
fn capturing_processes() -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return pids };
        let Ok(devices) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else { return pids };
        for i in 0..devices.GetCount().unwrap_or(0) {
            let Ok(device) = devices.Item(i) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
            for j in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(session) = sessions.GetSession(j) else { continue };
                let Ok(session) = session.cast::<IAudioSessionControl2>() else { continue };
                if session.GetState().is_ok_and(|s| s == AudioSessionStateActive) {
                    if let Ok(pid) = session.GetProcessId() {
                        pids.push(pid);
                    }
                }
            }
        }
    }
    pids
}
