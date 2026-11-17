// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The webhook, as Webhook.swift sends it: JSON posted to a URL of the
//! user's choosing when notes and meetings change.
//!
//! Body: `{"data": {…}, "event": "note.created", "sent_at": "<ISO 8601>"}`,
//! keys sorted at every level. With a secret set, `X-FnSpeak-Signature:
//! sha256=<hex>` is the HMAC-SHA256 of the exact body bytes with the secret
//! as key. Two retries on network errors and 5xx (after 2 s, then 8 s),
//! then it gives up. This part is plain Rust, tested on every platform;
//! sending is in integrations/mod.rs.

use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// The events the settings can switch off, by their wire names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    NoteCreated,
    NoteUpdated,
    MeetingFinished,
}

impl Event {
    pub const ALL: [Event; 3] = [Event::NoteCreated, Event::NoteUpdated, Event::MeetingFinished];

    pub fn as_str(self) -> &'static str {
        match self {
            Event::NoteCreated => "note.created",
            Event::NoteUpdated => "note.updated",
            Event::MeetingFinished => "meeting.finished",
        }
    }
}

/// How many times a failed post is tried again.
pub const RETRIES: u32 = 2;
/// Each attempt gives up after this long.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// The notes editor saves every second or so while typing; note.updated
/// goes once typing stops.
pub const UPDATE_DELAY: Duration = Duration::from_secs(5);
/// The header names, as the Mac sends them.
pub const EVENT_HEADER: &str = "X-FnSpeak-Event";
pub const SIGNATURE_HEADER: &str = "X-FnSpeak-Signature";
/// Where the secret is kept (secret.rs), the Mac's Keychain account.
pub const SECRET_ACCOUNT: &str = "webhook-secret";

/// The wait before retry number `retry` (0 first): 2 s, then 8 s.
pub fn retry_delay(retry: u32) -> Duration {
    Duration::from_secs(2 * 4u64.pow(retry))
}

/// Whether a try that ended this way is worth another: no answer at all, or
/// a server error.
pub fn retryable(status: Option<u16>) -> bool {
    status.is_none_or(|s| s >= 500)
}

/// The configured URL, if it's an http(s) URL with a host.
pub fn endpoint(text: &str) -> Option<String> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or_default().trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    (!host.is_empty()).then(|| text.to_string())
}

/// Whether `event` goes out: a URL is set and the event isn't switched off.
pub fn enabled(url: &str, disabled: &[String], event: Event) -> bool {
    endpoint(url).is_some() && !disabled.iter().any(|d| d == event.as_str())
}

/// `value` with the keys of every object in sorted order, as the Mac's
/// JSONSerialization `.sortedKeys` writes them.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect::<Map<String, Value>>())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The exact bytes posted for `event` at `sent_at`.
pub fn body(event: &str, sent_at: &str, data: Value) -> Vec<u8> {
    let envelope = serde_json::json!({ "event": event, "sent_at": sent_at, "data": data });
    serde_json::to_vec(&sorted(envelope)).unwrap_or_default()
}

/// HMAC-SHA256 of `body` keyed with `secret`, in lowercase hex.
pub fn signature(body: &[u8], secret: &str) -> String {
    hmac_sha256(secret.as_bytes(), body).iter().map(|b| format!("{b:02x}")).collect()
}

fn hmac_sha256(key: &[u8], body: &[u8]) -> Vec<u8> {
    const BLOCK: usize = 64;
    let mut key = key.to_vec();
    if key.len() > BLOCK {
        key = Sha256::digest(&key).to_vec();
    }
    key.resize(BLOCK, 0);
    let pad = |byte: u8| key.iter().map(|k| k ^ byte).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(body).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().to_vec()
}

/// What a note is in a payload (Note.webhookData).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NoteData {
    pub id: i64,
    pub title: String,
    pub body_md: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    /// `quick`, `meeting` or `dictation`.
    pub source: String,
    pub meeting_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One action item in a meeting's payload.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActionItemData {
    pub task: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub done: bool,
}

/// What a meeting is in a payload (Meeting.webhookData).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeetingData {
    pub id: i64,
    pub title: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub participants: Vec<String>,
    pub calendar_event_id: Option<String>,
    pub summary_md: Option<String>,
    pub action_items: Vec<ActionItemData>,
    pub transcript_md: Option<String>,
}

/// A payload's `data` as JSON.
pub fn data(payload: &impl Serialize) -> Value {
    serde_json::to_value(payload).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_like_rfc_4231() {
        // RFC 4231 test cases 2 and 6 (a key longer than a block).
        assert_eq!(signature(b"what do ya want for nothing?", "Jefe"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        let hex: String = hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn writes_the_envelope_with_sorted_keys() {
        let note = NoteData {
            id: 7,
            title: "Plan".into(),
            body_md: "- [ ] ship\n".into(),
            tags: vec!["work".into()],
            pinned: false,
            source: "quick".into(),
            meeting_id: None,
            created_at: 100,
            updated_at: 200,
        };
        let bytes = body("note.created", "2026-11-17T09:30:00Z", data(&note));
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            r#"{"data":{"body_md":"- [ ] ship\n","created_at":100,"id":7,"meeting_id":null,"pinned":false,"source":"quick","tags":["work"],"title":"Plan","updated_at":200},"event":"note.created","sent_at":"2026-11-17T09:30:00Z"}"#
        );
    }

    #[test]
    fn writes_meetings_with_nulls_and_action_items() {
        let meeting = MeetingData {
            id: 3,
            title: "Sync".into(),
            started_at: 1,
            ended_at: Some(2),
            participants: vec!["Ana".into()],
            calendar_event_id: None,
            summary_md: Some("## Summary".into()),
            action_items: vec![ActionItemData { task: "Ship".into(), owner: Some("Ana".into()), due: None, done: false }],
            transcript_md: None,
        };
        let text = String::from_utf8(body("meeting.finished", "t", data(&meeting))).unwrap();
        assert!(text.contains(r#""action_items":[{"done":false,"due":null,"owner":"Ana","task":"Ship"}]"#), "{text}");
        assert!(
            text.contains(r#""calendar_event_id":null"#) && text.contains(r#""transcript_md":null"#) && text.contains(r#""ended_at":2"#)
        );
    }

    #[test]
    fn takes_only_http_urls_with_a_host() {
        assert_eq!(endpoint("  https://example.com/hooks/fnspeak "), Some("https://example.com/hooks/fnspeak".into()));
        assert!(endpoint("http://127.0.0.1:8787/hook").is_some());
        assert!(endpoint("HTTPS://user:pw@host:443/x?y=1").is_some());
        assert!(endpoint("http://[::1]:9000/").is_some());
        assert_eq!(endpoint(""), None);
        assert_eq!(endpoint("example.com/hook"), None);
        assert_eq!(endpoint("ftp://example.com"), None);
        assert_eq!(endpoint("https:///path"), None);
        assert_eq!(endpoint("https://exa mple.com"), None);
    }

    #[test]
    fn sends_only_what_is_switched_on() {
        let off = vec!["note.updated".to_string()];
        assert!(enabled("https://x.test/h", &off, Event::NoteCreated));
        assert!(!enabled("https://x.test/h", &off, Event::NoteUpdated));
        assert!(!enabled("", &[], Event::MeetingFinished));
    }

    #[test]
    fn retries_twice_after_two_then_eight_seconds() {
        assert_eq!(RETRIES, 2);
        assert_eq!(retry_delay(0), Duration::from_secs(2));
        assert_eq!(retry_delay(1), Duration::from_secs(8));
        assert!(retryable(None));
        assert!(retryable(Some(502)));
        assert!(!retryable(Some(404)));
        assert!(!retryable(Some(200)));
    }
}
