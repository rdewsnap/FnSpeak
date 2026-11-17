// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `fnspeak://` links open FnSpeak: the scheme is registered for the current
//! user (HKCU\Software\Classes\fnspeak, no administrator needed) each time
//! the tray starts, so it follows the exe if FnSpeak was moved or updated.
//! Windows then runs `FnSpeak.exe "fnspeak://…"`, which hands the link to the
//! running tray (main.rs).

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

const KEY: &str = r"Software\Classes\fnspeak";

/// Point `fnspeak://` at this exe, writing only what differs.
pub fn register() {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    let command = format!("\"{exe}\" \"%1\"");
    let values = [
        (KEY.to_string(), None, "URL:FnSpeak".to_string()),
        (KEY.to_string(), Some("URL Protocol"), String::new()),
        (format!(r"{KEY}\DefaultIcon"), None, format!("\"{exe}\",0")),
        (format!(r"{KEY}\shell\open\command"), None, command.clone()),
    ];
    let mut changed = false;
    for (key, name, value) in &values {
        if read(key, *name).as_deref() != Some(value.as_str()) {
            changed = true;
            if let Err(e) = write(key, *name, value) {
                log::warn!("Couldn't register fnspeak:// links: {e}");
                return;
            }
        }
    }
    if changed {
        log::info!("fnspeak:// links now open {exe}");
    }
}

fn read(key: &str, name: Option<&str>) -> Option<String> {
    let name = name.map(HSTRING::from);
    let name_ptr = name.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null());
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name_ptr,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

fn write(key: &str, name: Option<&str>, value: &str) -> windows::core::Result<()> {
    let name = name.map(HSTRING::from);
    let name_ptr = name.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null());
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name_ptr,
            REG_SZ.0,
            Some(wide.as_ptr() as *const _),
            (wide.len() * 2) as u32,
        )
    }
    .ok()
}
