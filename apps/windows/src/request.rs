// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Requests that carry data to the running tray app: from the main window,
//! and from a second launch of FnSpeak.exe (a `fnspeak://` link). The
//! registered window messages in ipc.rs can only carry a number; these go as
//! a short JSON message in a WM_COPYDATA, so adding one is adding a variant.

use serde::{Deserialize, Serialize};

/// Marks a WM_COPYDATA as one of ours ("FnRq"), so a stray one from some
/// other program is ignored.
pub const MAGIC: usize = 0x466E_5271;

/// Requests are a command and a few words. Anything bigger is refused, so a
/// confused sender can't make the tray hold on to megabytes.
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum Request {
    /// A `fnspeak://` link FnSpeak.exe was started with.
    Link {
        url: String,
    },
    /// Open the notes bar, as the pill's note button does.
    NewNote,
    /// Have the cleanup model title note `id`, if it's still titled
    /// `current` by then (nobody renamed it meanwhile).
    Retitle {
        id: i64,
        current: String,
    },
    /// Start a meeting, or show the one under way. With a title it starts
    /// without asking for one (the dock's Start recording sends what was typed).
    StartMeeting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    StopMeeting,
    /// The dock's Cancel while it asks for a title.
    CancelMeetingSetup,
    /// Fold the dock back into the edge (its fold button, Done, or Open in FnSpeak).
    FoldDock,
    /// Write meeting `id`'s summary again (Re-summarize, Update summary).
    Summarize {
        id: i64,
    },
    /// The window created (`created`) or changed note `id`: tell the webhook.
    NoteSaved {
        id: i64,
        created: bool,
    },
    /// Sync now (Sync now, or the account's teams changed).
    SyncNow,
    /// Share note or meeting `id` (`kind` is `note` or `meeting`) with a
    /// team, or make it private when `team` is None.
    Share {
        kind: String,
        id: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team: Option<String>,
    },
    /// The iPhone tab's Reset Pairing: a new key, which unpairs every phone.
    ResetPhonePairing,
    /// Fetch the calendars again (one was added, removed or switched, or Refresh).
    RefreshCalendars,
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// The request in `bytes`, or None when it isn't one this build knows.
    pub fn decode(bytes: &[u8]) -> Option<Request> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        serde_json::from_slice(bytes).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for request in [
            Request::Link { url: "fnspeak://note?text=caf%C3%A9 “quoted” & more".into() },
            Request::NewNote,
            Request::Retitle { id: 42, current: "Groceries \"milk\"".into() },
            Request::StartMeeting { title: None },
            Request::StartMeeting { title: Some("Sprint “review” & demo".into()) },
            Request::StopMeeting,
            Request::CancelMeetingSetup,
            Request::FoldDock,
            Request::Summarize { id: 9 },
            Request::NoteSaved { id: 4, created: true },
            Request::SyncNow,
            Request::Share { kind: "note".into(), id: 3, team: Some("0190-team".into()) },
            Request::Share { kind: "meeting".into(), id: 8, team: None },
            Request::ResetPhonePairing,
            Request::RefreshCalendars,
        ] {
            assert_eq!(Request::decode(&request.encode()), Some(request));
        }
    }

    #[test]
    fn writes_meeting_requests_plainly() {
        assert_eq!(String::from_utf8(Request::StartMeeting { title: None }.encode()).unwrap(), r#"{"cmd":"startMeeting"}"#);
        assert_eq!(
            String::from_utf8(Request::StartMeeting { title: Some("Standup".into()) }.encode()).unwrap(),
            r#"{"cmd":"startMeeting","title":"Standup"}"#
        );
        assert_eq!(String::from_utf8(Request::Summarize { id: 3 }.encode()).unwrap(), r#"{"cmd":"summarize","id":3}"#);
        assert_eq!(Request::decode(br#"{"cmd":"stopMeeting"}"#), Some(Request::StopMeeting));
        assert_eq!(
            String::from_utf8(Request::NoteSaved { id: 5, created: false }.encode()).unwrap(),
            r#"{"cmd":"noteSaved","id":5,"created":false}"#
        );
    }

    #[test]
    fn is_plain_json_with_the_command_named() {
        let link = Request::Link { url: "fnspeak://dictate".into() };
        assert_eq!(String::from_utf8(link.encode()).unwrap(), r#"{"cmd":"link","url":"fnspeak://dictate"}"#);
        assert_eq!(String::from_utf8(Request::NewNote.encode()).unwrap(), r#"{"cmd":"newNote"}"#);
        let retitle = Request::Retitle { id: 7, current: "x".into() };
        assert_eq!(String::from_utf8(retitle.encode()).unwrap(), r#"{"cmd":"retitle","id":7,"current":"x"}"#);
    }

    #[test]
    fn refuses_what_it_doesnt_know_or_is_too_big() {
        assert_eq!(Request::decode(br#"{"cmd":"formatDisk"}"#), None);
        assert_eq!(Request::decode(b"not json"), None);
        let huge = Request::Link { url: "x".repeat(MAX_BYTES) }.encode();
        assert_eq!(Request::decode(&huge), None);
    }
}
