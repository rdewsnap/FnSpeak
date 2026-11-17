// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! API keys, encrypted with DPAPI for the signed-in Windows user, one file
//! per account under the data folder's `Keys`. The Mac keeps them in the
//! Keychain under the same account names (`anthropic`, `groq`, …).

use crate::paths;
use std::path::PathBuf;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

fn file(account: &str) -> PathBuf {
    let safe: String = account.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    paths::data_dir().join("Keys").join(format!("{safe}.dpapi"))
}

fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, windows::core::w!("FnSpeak"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output).ok()?;
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as _)));
        Some(bytes)
    }
}

fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: sealed.len() as u32, pbData: sealed.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output).ok()?;
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as _)));
        Some(bytes)
    }
}

pub fn read(account: &str) -> Option<String> {
    let sealed = std::fs::read(file(account)).ok()?;
    String::from_utf8(unprotect(&sealed)?).ok().filter(|s| !s.is_empty())
}

/// Store a key, or delete it when `value` is empty.
pub fn write(account: &str, value: &str) -> std::io::Result<()> {
    let path = file(account);
    if value.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let sealed = protect(value.as_bytes()).ok_or_else(|| std::io::Error::other("Windows couldn't encrypt the key"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip() {
        let key = "sk-test-not-a-real-key-123";
        let sealed = protect(key.as_bytes()).expect("protect");
        assert!(!sealed.windows(key.len()).any(|w| w == key.as_bytes()), "the key is stored in the clear");
        assert_eq!(unprotect(&sealed).as_deref(), Some(key.as_bytes()));
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert_eq!(unprotect(&tampered), None);
    }

    #[test]
    fn account_names_stay_in_the_keys_folder() {
        let path = file("../custom");
        assert_eq!(path.file_name().unwrap(), "___custom.dpapi");
        assert!(path.parent().unwrap().ends_with("Keys"));
    }
}
