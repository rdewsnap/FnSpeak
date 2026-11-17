// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The account's plain rules, after ServerClient.swift and
//! AccountController.swift: server addresses as typed, tokens in pasted
//! links, sign-in secrets, and what an error says. Tested on every platform.

use crate::config::CLOUD_URL;
use sha2::{Digest, Sha256};

/// A server address as typed: trims spaces and trailing slashes (and a
/// trailing `/v1`), adds https:// when no scheme is given. None when it
/// isn't a usable http(s) URL.
pub fn normalize(typed: &str) -> Option<String> {
    let mut text = typed.trim().to_string();
    while text.ends_with('/') {
        text.pop();
    }
    if text.ends_with("/v1") {
        text.truncate(text.len() - 3);
    }
    if !text.contains("://") {
        text = format!("https://{text}");
    }
    let (scheme, rest) = text.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    host_of(rest).filter(|h| !h.is_empty())?;
    Some(text)
}

/// The host part of what follows `scheme://`.
fn host_of(rest: &str) -> Option<String> {
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host =
        if host_port.starts_with('[') { host_port.split(']').next()?.trim_start_matches('[') } else { host_port.split(':').next()? };
    Some(host.to_string())
}

/// The server's host, for "Your server (host)".
pub fn host(server: &str) -> String {
    normalize(server).and_then(|url| url.split_once("://").and_then(|(_, rest)| host_of(rest))).unwrap_or_else(|| server.to_string())
}

/// `<server>/v1`, where the API and the FnSpeak cleaner live.
pub fn api_base(server: &str) -> String {
    format!("{}/v1", normalize(server).unwrap_or_else(|| server.trim_end_matches('/').to_string()))
}

/// The account is on FnSpeak Cloud rather than someone's own server.
pub fn uses_cloud(server: &str) -> bool {
    normalize(server) == normalize(CLOUD_URL)
}

/// The cleanup provider's name: one choice covers both, saying which is in use.
pub fn provider_label(server: &str) -> String {
    if uses_cloud(server) {
        "FnSpeak Cloud".into()
    } else {
        format!("Your server ({})", host(server))
    }
}

/// The first `prefix…` token in a pasted link or string, e.g. `fsl_…` in a
/// sign-in link. Too short to be one, it's not.
pub fn token(prefix: &str, text: &str) -> Option<String> {
    let start = text.find(prefix)?;
    let token: String = text[start..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (token.chars().count() > prefix.chars().count() + 8).then_some(token)
}

pub fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A sign-in secret this PC keeps (`fsv_…` for an emailed link, `fsg_…`
/// for Google) from 32 random bytes, and the challenge the server is told:
/// its SHA-256.
pub fn verifier_and_challenge(prefix: &str, random: &[u8; 32]) -> (String, String) {
    let verifier = format!("{prefix}{}", random.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let challenge = sha256_hex(&verifier);
    (verifier, challenge)
}

/// A random UUID (version 4) from 16 random bytes, for a new item's server id.
pub fn uuid_v4(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// `<server>/v1/auth/google?challenge=…`, where the browser starts a Google sign-in.
pub fn google_url(server: &str, challenge: &str) -> Option<String> {
    Some(format!("{}/v1/auth/google?challenge={challenge}", normalize(server)?))
}

/// Why a request didn't get an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Network {
    Timeout,
    /// The host couldn't be reached.
    Unreachable(String),
    Secure,
    Other(String),
}

/// What went wrong talking to the server, with the Mac's words for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerError {
    SignedOut,
    RateLimited,
    Network(Network),
    InvalidUrl,
    UnexpectedResponse,
    /// The account's plan doesn't include this. The message says which does.
    PlanRequired(String),
    /// Anything else the server said no to, with its message.
    Rejected {
        status: u16,
        message: String,
    },
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            ServerError::SignedOut => "Signed out. Sign in again in Settings → Account.".to_string(),
            ServerError::RateLimited => "Too many requests. Try again in a few minutes.".to_string(),
            ServerError::Network(Network::Timeout) => "The server didn't answer in time.".to_string(),
            ServerError::Network(Network::Unreachable(host)) => {
                format!("Couldn't reach {}.", if host.is_empty() { "the server" } else { host })
            }
            ServerError::Network(Network::Secure) => "Couldn't make a secure connection to the server.".to_string(),
            ServerError::Network(Network::Other(e)) => format!("Network error: {e}"),
            ServerError::InvalidUrl => "That server address isn't a valid URL.".to_string(),
            ServerError::UnexpectedResponse => "The server sent something FnSpeak didn't understand. Is this a FnSpeak server?".to_string(),
            ServerError::PlanRequired(message) | ServerError::Rejected { message, .. } => capitalized(message),
        };
        f.write_str(&text)
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

impl ServerError {
    /// The error for a non-2xx answer, from the server's `{"error": {code, message}}`.
    pub fn from_status(status: u16, body: &[u8]) -> ServerError {
        let error = serde_json::from_slice::<serde_json::Value>(body).ok().map(|v| v["error"].clone());
        let code = error.as_ref().and_then(|e| e["code"].as_str().map(str::to_string));
        let message = error.as_ref().and_then(|e| e["message"].as_str().map(str::to_string));
        match status {
            401 => ServerError::SignedOut,
            429 => ServerError::RateLimited,
            402 if code.as_deref() == Some("plan_required") => {
                ServerError::PlanRequired(message.unwrap_or_else(|| "Your plan doesn't include this.".into()))
            }
            _ => ServerError::Rejected { status, message: message.unwrap_or_else(|| format!("The server answered with HTTP {status}.")) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_server_addresses_like_the_mac() {
        assert_eq!(normalize(" fnspeak.example.com/ ").as_deref(), Some("https://fnspeak.example.com"));
        assert_eq!(normalize("http://127.0.0.1:8080/v1/").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(normalize("https://cloud.fnspeak.com").as_deref(), Some(CLOUD_URL));
        assert_eq!(normalize("ftp://x.test"), None);
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("http://exa mple.test"), None);
        assert_eq!(api_base("http://localhost:8080/"), "http://localhost:8080/v1");
        assert!(uses_cloud("cloud.fnspeak.com/"));
        assert!(!uses_cloud("http://localhost:8080"));
        assert_eq!(provider_label(CLOUD_URL), "FnSpeak Cloud");
        assert_eq!(provider_label("http://localhost:8080"), "Your server (localhost)");
        assert_eq!(google_url("http://localhost:8080/", "ab").as_deref(), Some("http://localhost:8080/v1/auth/google?challenge=ab"));
    }

    #[test]
    fn finds_tokens_in_pasted_links() {
        let link = "http://localhost:8080/v1/auth/verify?token=fsl_0123456789abcdef&app=1";
        assert_eq!(token("fsl_", link).as_deref(), Some("fsl_0123456789abcdef"));
        assert_eq!(token("fst_", "  fst_abcdefghij  ").as_deref(), Some("fst_abcdefghij"));
        assert_eq!(token("fsl_", "fsl_short"), None);
        assert_eq!(token("fsi_", "https://x.test/v1/invites/fsi_0011223344556677"), Some("fsi_0011223344556677".into()));
        assert_eq!(token("fsl_", "nothing here"), None);
    }

    #[test]
    fn makes_secrets_and_ids() {
        let (verifier, challenge) = verifier_and_challenge("fsg_", &[0xab; 32]);
        assert_eq!(verifier, format!("fsg_{}", "ab".repeat(32)));
        assert_eq!(challenge, sha256_hex(&verifier));
        assert_eq!(challenge.len(), 64);
        assert_eq!(sha256_hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let id = uuid_v4([0xff; 16]);
        assert_eq!(id, "ffffffff-ffff-4fff-bfff-ffffffffffff");
    }

    #[test]
    fn words_errors_like_the_mac() {
        assert_eq!(ServerError::from_status(401, b""), ServerError::SignedOut);
        assert_eq!(ServerError::from_status(429, b"{}"), ServerError::RateLimited);
        assert_eq!(
            ServerError::from_status(402, br#"{"error":{"code":"plan_required","message":"sync is on the Team plan"}}"#).to_string(),
            "Sync is on the Team plan"
        );
        assert_eq!(
            ServerError::from_status(400, br#"{"error":{"code":"bad_request","message":"this sign-in link is invalid, used or expired"}}"#)
                .to_string(),
            "This sign-in link is invalid, used or expired"
        );
        assert_eq!(ServerError::from_status(500, b"oops").to_string(), "The server answered with HTTP 500.");
        assert_eq!(ServerError::Network(Network::Unreachable("localhost".into())).to_string(), "Couldn't reach localhost.");
    }
}
