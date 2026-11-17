// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! "Open FnSpeak at login": a value under the user's own Run key. Nothing
//! is written until the user turns it on, and turning it off deletes it.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_SZ,
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("FnSpeak");

fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut key).ok().ok()? };
    Some(key)
}

fn command() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    format!("\"{}\"", exe.display())
}

/// Whether the Run value is there and points at this copy of FnSpeak.
pub fn is_enabled() -> bool {
    let Some(key) = open(KEY_QUERY_VALUE) else { return false };
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let found = unsafe { RegQueryValueExW(key, VALUE, None, None, Some(buffer.as_mut_ptr() as *mut u8), Some(&mut size)) }.is_ok();
    unsafe {
        let _ = RegCloseKey(key);
    }
    if !found {
        return false;
    }
    let value = String::from_utf16_lossy(&buffer[..(size as usize / 2)]).trim_end_matches('\0').to_string();
    value.eq_ignore_ascii_case(&command())
}

pub fn set(enabled: bool) -> Result<(), String> {
    let key = open(KEY_SET_VALUE).ok_or("Couldn't open the startup list in the registry.")?;
    let result = if enabled {
        let text = HSTRING::from(command());
        let bytes = unsafe { std::slice::from_raw_parts(text.as_ptr() as *const u8, (text.len() + 1) * 2) };
        unsafe { RegSetValueExW(key, VALUE, None, REG_SZ, Some(bytes)) }
    } else {
        match unsafe { RegDeleteValueW(key, VALUE) } {
            e if e == ERROR_FILE_NOT_FOUND => Default::default(),
            e => e,
        }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    result.ok().map_err(|e| format!("Couldn't change the login item ({e})."))
}
