// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Signing in and out, after AccountController.swift. The session token is
//! kept with the API keys, encrypted for the Windows user with DPAPI
//! (secret.rs), under the same name as the Mac's Keychain item: `fnspeak`,
//! which is also where the FnSpeak cleanup provider looks for its key.
//! The account's email and ids are in settings.json under the Mac's names.
//!
//! Both processes use this: the window when you sign in or paste a link,
//! the tray when the browser hands back `fnspeak://signin`.

use super::client::Client;
use super::shapes::Me;
use super::text::{self, ServerError};
use crate::config::Settings;
use crate::secret;

/// The session token's name, the Mac's `Preferences.accountKeychainAccount`.
pub const TOKEN: &str = "fnspeak";
/// This PC's half of an emailed sign-in in progress. The server is told only
/// its hash, so the emailed link signs nobody in without it, and it has to
/// outlive a restart.
const LINK_VERIFIER: &str = "signin-link-verifier";
/// This PC's half of a Google sign-in in progress. The Mac keeps it in
/// memory; here the window starts the sign-in and the tray may finish it,
/// so it's kept like the other, until it's used or the sign-in is cancelled.
const GOOGLE_VERIFIER: &str = "signin-google-verifier";

pub fn token() -> Option<String> {
    secret::read(TOKEN)
}

pub fn is_signed_in() -> bool {
    token().is_some()
}

/// The client for the server in settings, with the session token if there is one.
pub fn client(settings: &Settings) -> Option<Client> {
    Client::new(&settings.server_url, token())
}

fn device_name() -> String {
    let name = std::env::var("COMPUTERNAME").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "a PC".into());
    format!("FnSpeak on {name}")
}

/// 32 bytes from Windows' random number generator.
pub fn random32() -> Option<[u8; 32]> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 32];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok().then_some(bytes)
}

/// A fresh UUID for a new item's server id.
pub fn new_id() -> String {
    let random = random32().unwrap_or_else(|| {
        // Never expected; time and the process id are unique enough here.
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let mut b = [0u8; 32];
        b[..16].copy_from_slice(&nanos.to_le_bytes());
        b[16..20].copy_from_slice(&std::process::id().to_le_bytes());
        b
    });
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&random[..16]);
    text::uuid_v4(bytes)
}

/// A finished sign-in, not yet stored.
pub struct SignedIn {
    pub token: String,
    pub token_id: Option<String>,
    pub me: Me,
}

/// Email a sign-in link. The link only works with the secret this PC keeps.
pub fn request_link(settings: &Settings, email: &str) -> Result<(), String> {
    let email = email.trim();
    if !email.contains('@') {
        return Err("Enter your email address.".into());
    }
    let client = client(settings).ok_or_else(|| ServerError::InvalidUrl.to_string())?;
    let pair = random32().map(|r| text::verifier_and_challenge("fsv_", &r));
    client.request_sign_in_link(email, pair.as_ref().map(|(_, c)| c.as_str())).map_err(|e| e.to_string())?;
    match &pair {
        Some((verifier, _)) => secret::write(LINK_VERIFIER, verifier).map_err(|e| e.to_string())?,
        None => secret::write(LINK_VERIFIER, "").map_err(|e| e.to_string())?,
    }
    Ok(())
}

/// Finish signing in with what was pasted: the link from the email, the
/// token inside it, or an API token from the browser page. Also what a
/// `fnspeak://signin?token=` link brings.
pub fn complete(settings: &Settings, pasted: &str) -> Result<SignedIn, ServerError> {
    let pasted = pasted.trim();
    let mut client = client(settings).ok_or(ServerError::InvalidUrl)?;
    if let Some(api_token) = text::token("fst_", pasted) {
        client.token = Some(api_token.clone());
        let me = client.me()?;
        return Ok(SignedIn { token: api_token, token_id: None, me });
    }
    let Some(link_token) = text::token("fsl_", pasted) else {
        return Err(ServerError::Rejected { status: 0, message: "Paste the whole sign-in link from the email.".into() });
    };
    let verifier = secret::read(LINK_VERIFIER);
    let verified = match client.verify(&link_token, &device_name(), verifier.as_deref()) {
        // A link that wasn't asked for from here (the website's, or an older
        // one) isn't tied to this PC. A refusal uses nothing up, so it can
        // be tried plain.
        Err(ServerError::Rejected { .. }) if verifier.is_some() => client.verify(&link_token, &device_name(), None)?,
        other => other?,
    };
    client.token = Some(verified.token.clone());
    let me = client.me()?;
    Ok(SignedIn { token: verified.token, token_id: Some(verified.token_id), me })
}

/// Start signing in with Google: the URL to open in the browser, which is
/// given only a hash of a secret made up here.
pub fn google_start(settings: &Settings) -> Result<String, String> {
    let random = random32().ok_or("Couldn't start Google sign-in. Try the emailed link instead.")?;
    let (verifier, challenge) = text::verifier_and_challenge("fsg_", &random);
    let url = text::google_url(&settings.server_url, &challenge).ok_or_else(|| ServerError::InvalidUrl.to_string())?;
    secret::write(GOOGLE_VERIFIER, &verifier).map_err(|e| e.to_string())?;
    Ok(url)
}

pub fn google_pending() -> bool {
    secret::read(GOOGLE_VERIFIER).is_some()
}

/// Collect a Google sign-in if the browser has finished it. Ok(None) when
/// it hasn't yet (or none is in progress).
pub fn google_finish(settings: &Settings) -> Result<Option<SignedIn>, ServerError> {
    let Some(verifier) = secret::read(GOOGLE_VERIFIER) else { return Ok(None) };
    let mut client = client(settings).ok_or(ServerError::InvalidUrl)?;
    let verified = match client.verify(&verifier, &device_name(), None) {
        // Not finished in the browser yet. Try again next time.
        Err(ServerError::Rejected { .. }) => return Ok(None),
        other => other?,
    };
    let _ = secret::write(GOOGLE_VERIFIER, "");
    client.token = Some(verified.token.clone());
    let me = client.me()?;
    Ok(Some(SignedIn { token: verified.token, token_id: Some(verified.token_id), me }))
}

/// Forget a sign-in in progress.
pub fn cancel() {
    let _ = secret::write(LINK_VERIFIER, "");
    let _ = secret::write(GOOGLE_VERIFIER, "");
}

/// Keep a finished sign-in: the token, and the account in `settings` (the
/// caller saves them). Cleanup goes back to FnSpeak Cloud if it was there
/// when the account was signed out.
pub fn store(settings: &mut Settings, signed_in: &SignedIn) -> Result<(), String> {
    secret::write(TOKEN, &signed_in.token).map_err(|e| format!("Couldn't keep the sign-in: {e}"))?;
    let _ = secret::write(LINK_VERIFIER, "");
    if settings.resume_fnspeak_cloud {
        settings.resume_fnspeak_cloud = false;
        settings.cloud_provider = "fnspeak".into();
        settings.apply_provider_defaults();
    }
    settings.account_email = signed_in.me.user.email.clone();
    settings.account_user_id = signed_in.me.user.id.clone();
    settings.account_token_id = signed_in.token_id.clone().unwrap_or_default();
    log::info!("Signed in to {}", settings.server_url);
    Ok(())
}

/// Sign out here (the caller saves `settings` and tells the other process),
/// and revoke this PC's token on the server in the background; signed out
/// locally either way.
pub fn sign_out(settings: &mut Settings) {
    let client = client(settings);
    let token_id = std::mem::take(&mut settings.account_token_id);
    let _ = secret::write(TOKEN, "");
    settings.account_email.clear();
    settings.account_user_id.clear();
    // Without the token the server can't clean up; stop using it, and
    // remember to pick it up again on signing back in.
    if settings.cloud_provider == "fnspeak" {
        settings.resume_fnspeak_cloud = true;
        settings.cloud_provider = "groq".into();
        settings.apply_provider_defaults();
    }
    if let (Some(client), false) = (client, token_id.is_empty()) {
        let _ = std::thread::Builder::new().name("revoke-token".into()).spawn(move || {
            let _ = client.revoke_token(&token_id);
        });
    }
    log::info!("Signed out");
}
