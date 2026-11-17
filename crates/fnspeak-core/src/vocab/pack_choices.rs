// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Which word packs are on for each platform, shared between a user's
//! devices through their FnSpeak account.
//!
//! A choice is one cell of a matrix: (pack id, platform) → on or off, with
//! the time it was made. Rows are packs, columns are `macos`, `ios` and
//! `windows`. Only explicit choices are kept; a cell without one shows the
//! pack's `default_enabled`, and a cell for a platform the pack file
//! doesn't list doesn't apply at all. Every device keeps the whole matrix,
//! so it can show and change the choices for the other platforms, and
//! applies only its own column to its engine ([`PackMatrix::overrides`]).
//!
//! Syncing is last writer wins per cell, as the server decides it
//! (fnspeak-server's word_packs.rs): the newer `updated_at` wins and a tie
//! goes to the server's copy. [`PackMatrix::merge`] applies the same rule
//! on the device and says which local cells the server should get.

use super::packs::WordPack;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// The platforms a choice can be for, in the order the settings show them.
/// Keep this the same as `PLATFORMS` in fnspeak-server's word_packs.rs.
pub const PLATFORMS: [&str; 3] = ["macos", "ios", "windows"];

/// The time given to choices brought over from before the matrix existed,
/// and to this device's own choices when it joins an account: older than
/// any real choice, so a choice already made in the account wins over them
/// while a cell nobody has chosen still gets them.
pub const CARRIED_OVER_AT: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackChoice {
    pub pack_id: String,
    /// `macos`, `ios` or `windows`.
    pub platform: String,
    pub enabled: bool,
    /// Unix milliseconds, from the clock of the device that made the choice.
    pub updated_at: i64,
}

/// What one cell of the matrix shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// The pack file doesn't list this platform.
    NotApplicable,
    /// Nobody has chosen; the pack's own default.
    Default(bool),
    Chosen(bool),
}

impl Cell {
    pub fn is_on(self) -> bool {
        matches!(self, Cell::Default(true) | Cell::Chosen(true))
    }
}

/// Every choice this device knows of, for every platform. Saved as JSON:
/// `word-packs.json` in the Windows data folder, the same file format in
/// the Mac's Application Support folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackMatrix {
    /// The account the choices were last synced with (`server|user id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// This device's choices from before the matrix have been brought over.
    #[serde(default)]
    pub migrated: bool,
    /// Sorted by pack id, then platform; one per cell.
    #[serde(default)]
    pub choices: Vec<PackChoice>,
}

/// The server's answer to a fetch or a push: `{"choices": [...]}`.
#[derive(Deserialize)]
struct Remote {
    choices: Vec<PackChoice>,
}

/// Parse the server's `GET` or `POST /v1/word-pack-choices` answer.
pub fn parse_remote(json: &str) -> Result<Vec<PackChoice>, serde_json::Error> {
    Ok(serde_json::from_str::<Remote>(json)?.choices)
}

/// The body to `POST /v1/word-pack-choices` with.
pub fn push_body(choices: &[PackChoice]) -> String {
    serde_json::json!({ "choices": choices }).to_string()
}

impl PackMatrix {
    /// The matrix saved in `path`; empty if there's none or it can't be read.
    pub fn load(path: &Path) -> PackMatrix {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<PackMatrix>(&b).ok()).map(PackMatrix::tidy).unwrap_or_default()
    }

    /// Write to a temporary file and move it into place.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, path)
    }

    /// Read `path` afresh, change it, and save it if anything changed. Two
    /// processes may share the file (the Windows tray and window); reading
    /// right before writing keeps the gap between them small, and since
    /// cells only ever move to newer choices, nothing is lost for long: a
    /// device that loses a write to the other process pushes it again next
    /// time, or gets it back from the server.
    pub fn update<R>(path: &Path, change: impl FnOnce(&mut PackMatrix) -> R) -> std::io::Result<R> {
        let mut matrix = PackMatrix::load(path);
        let before = matrix.clone();
        let result = change(&mut matrix);
        if matrix != before {
            matrix.save(path)?;
        }
        Ok(result)
    }

    fn tidy(mut self) -> PackMatrix {
        self.choices.sort_by(|a, b| (&a.pack_id, &a.platform).cmp(&(&b.pack_id, &b.platform)));
        // Keep the newest of any duplicates.
        self.choices.dedup_by(|later, kept| {
            let same = later.pack_id == kept.pack_id && later.platform == kept.platform;
            if same && later.updated_at > kept.updated_at {
                std::mem::swap(later, kept);
            }
            same
        });
        self
    }

    fn position(&self, pack_id: &str, platform: &str) -> Result<usize, usize> {
        self.choices.binary_search_by(|c| (c.pack_id.as_str(), c.platform.as_str()).cmp(&(pack_id, platform)))
    }

    fn put(&mut self, choice: PackChoice) {
        match self.position(&choice.pack_id, &choice.platform) {
            Ok(i) => self.choices[i] = choice,
            Err(i) => self.choices.insert(i, choice),
        }
    }

    pub fn choice(&self, pack_id: &str, platform: &str) -> Option<&PackChoice> {
        self.position(pack_id, platform).ok().map(|i| &self.choices[i])
    }

    /// What the cell for `pack` on `platform` shows.
    pub fn cell(&self, pack: &WordPack, platform: &str) -> Cell {
        if !pack.applies_to(platform) {
            return Cell::NotApplicable;
        }
        match self.choice(&pack.id, platform) {
            Some(c) => Cell::Chosen(c.enabled),
            None => Cell::Default(pack.default_enabled),
        }
    }

    /// The pack's cells in [`PLATFORMS`] order.
    pub fn row(&self, pack: &WordPack) -> [Cell; 3] {
        PLATFORMS.map(|p| self.cell(pack, p))
    }

    /// Choose on or off for a cell, at `now_ms`. The choice is always newer
    /// than the one it replaces, even if this device's clock is behind the
    /// one that made that, so the change sticks.
    pub fn set(&mut self, pack_id: &str, platform: &str, enabled: bool, now_ms: i64) -> PackChoice {
        let updated_at = now_ms.max(self.choice(pack_id, platform).map_or(0, |c| c.updated_at + 1));
        let choice = PackChoice { pack_id: pack_id.into(), platform: platform.into(), enabled, updated_at };
        self.put(choice.clone());
        choice
    }

    /// Pack id → on, for the packs chosen on `platform`, for the engine's
    /// `load_word_packs`. Packs without a choice keep their default there.
    pub fn overrides(&self, platform: &str) -> HashMap<String, bool> {
        self.choices.iter().filter(|c| c.platform == platform).map(|c| (c.pack_id.clone(), c.enabled)).collect()
    }

    /// Bring this device's choices from before the matrix (pack id → on)
    /// into its own column, once. They're [`CARRIED_OVER_AT`], so a choice
    /// already in the matrix stays. True if the matrix changed.
    pub fn migrate(&mut self, platform: &str, old: impl IntoIterator<Item = (String, bool)>) -> bool {
        if self.migrated {
            return false;
        }
        self.migrated = true;
        for (pack_id, enabled) in old {
            if self.choice(&pack_id, platform).is_none() {
                self.put(PackChoice { pack_id, platform: platform.into(), enabled, updated_at: CARRIED_OVER_AT });
            }
        }
        true
    }

    /// Before syncing with `account` (`server|user id`): if the matrix was
    /// last synced with another account, or none, keep only this device's
    /// own column and make it [`CARRIED_OVER_AT`], so the account's choices
    /// win and another account's never leak into it. True if it changed.
    pub fn adopt_account(&mut self, account: &str, platform: &str) -> bool {
        if self.account.as_deref() == Some(account) {
            return false;
        }
        self.account = Some(account.into());
        self.choices.retain(|c| c.platform == platform);
        for c in &mut self.choices {
            c.updated_at = c.updated_at.min(CARRIED_OVER_AT);
        }
        true
    }

    /// Take the server's cells where they're newer than ours, or as new: a
    /// tie goes to the server, as it does there. Returns our cells the
    /// server doesn't have or has older, to push.
    pub fn merge(&mut self, remote: &[PackChoice]) -> Vec<PackChoice> {
        let mut push = Vec::new();
        for theirs in remote {
            match self.choice(&theirs.pack_id, &theirs.platform) {
                Some(ours) if ours.updated_at > theirs.updated_at => {}
                _ => self.put(theirs.clone()),
            }
        }
        for ours in &self.choices {
            let known = remote.iter().find(|t| t.pack_id == ours.pack_id && t.platform == ours.platform);
            if known.is_none_or(|t| ours.updated_at > t.updated_at) {
                push.push(ours.clone());
            }
        }
        push
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(id: &str, platforms: &[&str], default_enabled: bool) -> WordPack {
        WordPack::parse(&serde_json::json!({ "format": 1, "id": id, "title": id, "version": "1", "platforms": platforms, "default_enabled": default_enabled, "entries": [] }).to_string()).unwrap()
    }

    fn choice(pack_id: &str, platform: &str, enabled: bool, updated_at: i64) -> PackChoice {
        PackChoice { pack_id: pack_id.into(), platform: platform.into(), enabled, updated_at }
    }

    #[test]
    fn cells_show_a_choice_the_default_or_a_dash() {
        let everywhere = pack("phone-apps", &[], true);
        let phone_only = pack("ios-only", &["ios"], false);
        let mut m = PackMatrix::default();
        assert_eq!(m.row(&everywhere), [Cell::Default(true); 3]);
        assert_eq!(m.row(&phone_only), [Cell::NotApplicable, Cell::Default(false), Cell::NotApplicable]);
        m.set("phone-apps", "ios", false, 10);
        m.set("ios-only", "ios", true, 10);
        // A choice for a platform the pack doesn't list stays a dash.
        m.set("ios-only", "windows", true, 10);
        assert_eq!(m.row(&everywhere), [Cell::Default(true), Cell::Chosen(false), Cell::Default(true)]);
        assert_eq!(m.row(&phone_only), [Cell::NotApplicable, Cell::Chosen(true), Cell::NotApplicable]);
        assert!(m.cell(&phone_only, "ios").is_on() && !m.cell(&everywhere, "ios").is_on() && !Cell::NotApplicable.is_on());
    }

    #[test]
    fn overrides_are_this_platforms_column() {
        let mut m = PackMatrix::default();
        m.set("phone-apps", "windows", false, 5);
        m.set("phone-apps", "macos", true, 5);
        m.set("brands", "windows", true, 5);
        assert_eq!(m.overrides("windows"), HashMap::from([("phone-apps".into(), false), ("brands".into(), true)]));
        assert_eq!(m.overrides("macos"), HashMap::from([("phone-apps".into(), true)]));
        assert!(m.overrides("ios").is_empty());
    }

    #[test]
    fn a_new_choice_beats_the_old_one_even_with_a_slow_clock() {
        let mut m = PackMatrix::default();
        m.merge(&[choice("phone-apps", "ios", true, 5_000)]);
        // This device's clock says 1000, behind the device that chose.
        let made = m.set("phone-apps", "ios", false, 1_000);
        assert_eq!(made.updated_at, 5_001);
        assert_eq!(m.set("phone-apps", "ios", true, 9_000).updated_at, 9_000);
        assert_eq!(m.choices.len(), 1);
    }

    #[test]
    fn merging_is_last_writer_wins_per_cell() {
        let mut m = PackMatrix::default();
        m.set("phone-apps", "macos", false, 100); // newer here
        m.set("phone-apps", "ios", false, 100); // older here
        m.set("phone-apps", "windows", false, 100); // a tie
        m.set("brands", "macos", true, 100); // not on the server
        let remote = [
            choice("phone-apps", "macos", true, 50),
            choice("phone-apps", "ios", true, 200),
            choice("phone-apps", "windows", true, 100),
            choice("games", "ios", false, 70), // not here
        ];
        let push = m.merge(&remote);
        assert_eq!(push, [choice("brands", "macos", true, 100), choice("phone-apps", "macos", false, 100)]);
        assert!(!m.choice("phone-apps", "macos").unwrap().enabled);
        assert_eq!(m.choice("phone-apps", "ios"), Some(&choice("phone-apps", "ios", true, 200)));
        assert!(m.choice("phone-apps", "windows").unwrap().enabled, "a tie goes to the server");
        assert_eq!(m.choice("games", "ios"), Some(&choice("games", "ios", false, 70)));

        // Once the server has taken the push, merging its answer is a no-op.
        let mut server: Vec<PackChoice> = remote.to_vec();
        for p in &push {
            server.retain(|s| !(s.pack_id == p.pack_id && s.platform == p.platform));
            server.push(p.clone());
        }
        let before = m.clone();
        assert!(m.merge(&server).is_empty());
        assert_eq!(m, before);
    }

    #[test]
    fn old_choices_move_into_this_column_once_without_beating_the_account() {
        let mut m = PackMatrix::default();
        m.merge(&[choice("phone-apps", "windows", true, 300)]);
        let old = [("phone-apps".to_string(), false), ("brands".to_string(), false)];
        assert!(m.migrate("windows", old.clone()));
        assert!(m.choice("phone-apps", "windows").unwrap().enabled);
        assert_eq!(m.choice("brands", "windows"), Some(&choice("brands", "windows", false, CARRIED_OVER_AT)));
        assert!(m.choice("brands", "macos").is_none());
        m.set("brands", "windows", true, 400);
        assert!(!m.migrate("windows", old), "only once");
        assert!(m.choice("brands", "windows").unwrap().enabled);

        // Carried-over choices lose to any real one on the server, and win
        // where the server has none.
        let mut fresh = PackMatrix::default();
        fresh.migrate("macos", [("phone-apps".to_string(), false), ("brands".to_string(), false)]);
        let push = fresh.merge(&[choice("phone-apps", "macos", true, 2)]);
        assert_eq!(push, [choice("brands", "macos", false, CARRIED_OVER_AT)]);
        assert!(fresh.choice("phone-apps", "macos").unwrap().enabled);
    }

    #[test]
    fn another_account_starts_from_this_devices_own_column() {
        let mut m = PackMatrix::default();
        m.set("phone-apps", "windows", false, 500);
        m.set("phone-apps", "ios", false, 500);
        assert!(m.adopt_account("https://a|u1", "windows"));
        assert_eq!(m.choices, [choice("phone-apps", "windows", false, CARRIED_OVER_AT)]);
        assert!(!m.adopt_account("https://a|u1", "windows"));
        // Choices made since, signed in or out, keep their time.
        m.set("phone-apps", "windows", true, 900);
        m.set("phone-apps", "macos", true, 900);
        assert!(!m.adopt_account("https://a|u1", "windows"));
        assert_eq!(m.choice("phone-apps", "windows").unwrap().updated_at, 900);
        assert!(m.adopt_account("https://a|u2", "windows"));
        assert!(m.choice("phone-apps", "macos").is_none());
        assert_eq!(m.choice("phone-apps", "windows").unwrap().updated_at, CARRIED_OVER_AT);
    }

    #[test]
    fn reads_the_servers_json_and_writes_a_push() {
        let body = r#"{"choices":[{"pack_id":"phone-apps","platform":"ios","enabled":false,"updated_at":12,"extra":1}],"results":[]}"#;
        assert_eq!(parse_remote(body).unwrap(), [choice("phone-apps", "ios", false, 12)]);
        assert!(parse_remote(r#"{"error":{"code":"x"}}"#).is_err());
        let pushed: serde_json::Value = serde_json::from_str(&push_body(&[choice("a", "macos", true, 3)])).unwrap();
        assert_eq!(pushed, serde_json::json!({ "choices": [{ "pack_id": "a", "platform": "macos", "enabled": true, "updated_at": 3 }] }));
    }

    #[test]
    fn saves_and_updates_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("word-packs.json");
        assert_eq!(PackMatrix::load(&path), PackMatrix::default());
        PackMatrix::update(&path, |m| m.set("phone-apps", "windows", false, 7)).unwrap();
        // Another process's change in between is kept by the next update.
        PackMatrix::update(&path, |m| m.set("phone-apps", "macos", true, 8)).unwrap();
        let m = PackMatrix::load(&path);
        assert_eq!(m.choices, [choice("phone-apps", "macos", true, 8), choice("phone-apps", "windows", false, 7)]);
        std::fs::write(&path, r#"{"choices":[{"pack_id":"b","platform":"ios","enabled":true,"updated_at":1},{"pack_id":"a","platform":"ios","enabled":true,"updated_at":1},{"pack_id":"a","platform":"ios","enabled":false,"updated_at":4}]}"#).unwrap();
        assert_eq!(PackMatrix::load(&path).choices, [choice("a", "ios", false, 4), choice("b", "ios", true, 1)]);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(PackMatrix::load(&path), PackMatrix::default());
    }
}
