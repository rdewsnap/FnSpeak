// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What sync remembers between runs, after SyncState.swift: the server's
//! cursor, and for every synced note and meeting its server id, the version
//! last exchanged and who it's shared with. Only ids and hashes, never
//! content. Kept in `sync-state.json` in the data folder, in the Mac's format.
//!
//! The notes database uses integer ids and the server uses UUIDs chosen by
//! the client, so this is the mapping between the two. It belongs to one
//! server account and one notes database; if either changes it starts over
//! rather than mistaking a fresh database for a mass deletion.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub local_id: i64,
    /// Hash of the local content as last synced; "" forces a push.
    pub fingerprint: String,
    /// Hash of a meeting's transcript as last pushed, so segments are only
    /// resent when it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// The server's `updated_at` (ms) for the version we have; 0 if never pushed.
    pub updated_at: i64,
    /// Server user id of the owner. Only the owner can change an item.
    pub owner: String,
    /// The team it's shared with; None is private.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// Meetings only, in ms: tombstones need it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
}

impl Item {
    pub fn new(local_id: i64, owner: &str) -> Item {
        Item {
            local_id,
            fingerprint: String::new(),
            transcript: None,
            updated_at: 0,
            owner: owner.to_string(),
            team_id: None,
            started_at: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncState {
    pub server: String,
    pub user_id: String,
    /// Identifies the notes database the local ids belong to.
    pub database: String,
    #[serde(default)]
    pub cursor: i64,
    /// Keyed by server id.
    #[serde(default)]
    pub notes: BTreeMap<String, Item>,
    #[serde(default)]
    pub meetings: BTreeMap<String, Item>,
}

impl SyncState {
    pub fn new(server: &str, user_id: &str, database: &str) -> SyncState {
        SyncState {
            server: server.into(),
            user_id: user_id.into(),
            database: database.into(),
            cursor: 0,
            notes: BTreeMap::new(),
            meetings: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub fn note_id(&self, local: i64) -> Option<String> {
        self.notes.iter().find(|(_, i)| i.local_id == local).map(|(k, _)| k.clone())
    }

    pub fn meeting_id(&self, local: i64) -> Option<String> {
        self.meetings.iter().find(|(_, i)| i.local_id == local).map(|(k, _)| k.clone())
    }

    /// The saved state in `file` if it belongs to this account and
    /// database, else a fresh one.
    pub fn load(file: &Path, server: &str, user_id: &str, database: &str) -> SyncState {
        std::fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SyncState>(&bytes).ok())
            .filter(|s| s.server == server && s.user_id == user_id && s.database == database)
            .unwrap_or_else(|| SyncState::new(server, user_id, database))
    }

    /// Write to a temporary file and move it into place.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, file)
    }
}

/// What a note or meeting looks like to sync, whatever store it's in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalNote {
    pub id: i64,
    /// Unix seconds, as notes.db keeps them.
    pub created_at: i64,
    pub updated_at: i64,
    pub title: String,
    pub body_md: String,
    /// `quick`, `meeting` or `dictation`.
    pub source: String,
    pub meeting_id: Option<i64>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalActionItem {
    pub owner: Option<String>,
    pub task: String,
    pub due: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalMeeting {
    pub id: i64,
    /// Unix seconds.
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub title: String,
    pub participants: Vec<String>,
    /// `recording`, `processing` or `done`.
    pub status: String,
    pub summary_md: Option<String>,
    pub action_items: Vec<LocalActionItem>,
    pub transcript_md: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSegment {
    pub started_ms: i64,
    pub ended_ms: i64,
    pub speaker: String,
    pub text: String,
}

/// Content hashes, exactly as Fingerprint in SyncState.swift makes them.
pub mod fingerprint {
    use super::*;

    pub fn of(parts: &[String]) -> String {
        Sha256::digest(parts.join("\u{1F}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn note(n: &LocalNote) -> String {
        of(&[
            n.title.clone(),
            n.body_md.clone(),
            n.source.clone(),
            n.tags.join("\u{1E}"),
            n.pinned.to_string(),
            n.meeting_id.map(|m| m.to_string()).unwrap_or_default(),
        ])
    }

    /// Everything about a meeting except its segments.
    pub fn meeting(m: &LocalMeeting) -> String {
        let items: Vec<String> = m
            .action_items
            .iter()
            .map(|i| {
                [i.owner.clone().unwrap_or_default(), i.task.clone(), i.due.clone().unwrap_or_default(), i.done.to_string()].join("\u{1D}")
            })
            .collect();
        of(&[
            m.title.clone(),
            m.participants.join("\u{1E}"),
            m.status.clone(),
            m.ended_at.map(|e| e.to_string()).unwrap_or_default(),
            m.summary_md.clone().unwrap_or_default(),
            items.join("\u{1E}"),
            m.transcript_md.clone().unwrap_or_default(),
        ])
    }

    pub fn transcript(m: &LocalMeeting) -> String {
        of(&[m.transcript_md.clone().unwrap_or_default()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_the_macs_format() {
        let mac = r#"{"server":"https://cloud.fnspeak.com","userId":"u1","database":"1700000000","cursor":7,"notes":{"n1":{"localId":3,"fingerprint":"ab","updatedAt":1000,"owner":"u1","teamId":"t1"}},"meetings":{"m1":{"localId":2,"fingerprint":"cd","transcript":"ef","updatedAt":2000,"owner":"u1","startedAt":500}}}"#;
        let state: SyncState = serde_json::from_str(mac).unwrap();
        assert_eq!(state.notes["n1"].team_id.as_deref(), Some("t1"));
        assert_eq!(state.meetings["m1"].started_at, Some(500));
        assert_eq!(state.note_id(3).as_deref(), Some("n1"));
        assert_eq!(state.meeting_id(2).as_deref(), Some("m1"));
        let back: serde_json::Value = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back, serde_json::from_str::<serde_json::Value>(mac).unwrap());
    }

    #[test]
    fn starts_over_for_another_account_or_database() {
        let dir = std::env::temp_dir().join(format!("fnspeak-sync-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sync-state.json");
        let mut state = SyncState::new("s", "u", "db1");
        state.cursor = 9;
        state.save(&file).unwrap();
        assert_eq!(SyncState::load(&file, "s", "u", "db1").cursor, 9);
        assert_eq!(SyncState::load(&file, "s", "other", "db1").cursor, 0);
        assert_eq!(SyncState::load(&file, "s", "u", "db2").cursor, 0);
        assert_eq!(SyncState::load(&dir.join("missing.json"), "s", "u", "db1").cursor, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hashes_like_the_mac() {
        let note = LocalNote {
            id: 1,
            created_at: 0,
            updated_at: 0,
            title: "T".into(),
            body_md: "B".into(),
            source: "quick".into(),
            meeting_id: Some(4),
            tags: vec!["a".into(), "b".into()],
            pinned: true,
        };
        assert_eq!(
            fingerprint::note(&note),
            fingerprint::of(&["T".into(), "B".into(), "quick".into(), "a\u{1E}b".into(), "true".into(), "4".into()])
        );
        let unpinned = LocalNote { pinned: false, meeting_id: None, ..note.clone() };
        assert_ne!(fingerprint::note(&note), fingerprint::note(&unpinned));
        let meeting = LocalMeeting {
            id: 1,
            started_at: 0,
            ended_at: Some(9),
            title: "M".into(),
            participants: vec![],
            status: "done".into(),
            summary_md: None,
            action_items: vec![LocalActionItem { owner: None, task: "x".into(), due: None, done: false }],
            transcript_md: Some("t".into()),
        };
        assert_eq!(
            fingerprint::meeting(&meeting),
            fingerprint::of(&[
                "M".into(),
                String::new(),
                "done".into(),
                "9".into(),
                String::new(),
                "\u{1D}x\u{1D}\u{1D}false".into(),
                "t".into()
            ])
        );
        assert_eq!(fingerprint::transcript(&meeting), fingerprint::of(&["t".into()]));
    }
}
