// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Which word packs are on for each platform, after WordPackChoices.swift.
//! The matrix (fnspeak-core's vocab/pack_choices.rs) is kept in
//! `word-packs.json` in the data folder, shared by the window, which shows
//! and changes it, and the tray, which applies this PC's column to the
//! engine and syncs the whole matrix with the account.

use super::items::Failure;
use crate::account::client::Client;
use crate::account::text::ServerError;
use crate::config::Settings;
use crate::paths;
use fnspeak_core::vocab::PackMatrix;
use std::collections::HashMap;
use std::path::PathBuf;

/// This PC's column.
pub const PLATFORM: &str = "windows";

pub fn file() -> PathBuf {
    paths::data_dir().join("word-packs.json")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The matrix, with this PC's choices from before it (`word_pack_choices`
/// in settings.json) brought into its column the first time.
pub fn matrix(settings: &Settings) -> PackMatrix {
    let old = settings.word_pack_choices.clone();
    PackMatrix::update(&file(), |m| {
        m.migrate(PLATFORM, old);
        m.clone()
    })
    .unwrap_or_else(|e| {
        log::error!("Word packs: couldn't save the choices ({e})");
        PackMatrix::load(&file())
    })
}

/// This PC's choices, for the engine's `load_word_packs`.
pub fn overrides(settings: &Settings) -> HashMap<String, bool> {
    matrix(settings).overrides(PLATFORM)
}

/// Turn a pack on or off for a platform, this one or another.
pub fn set(pack_id: &str, platform: &str, on: bool) -> std::io::Result<()> {
    PackMatrix::update(&file(), |m| {
        m.set(pack_id, platform, on, now_ms());
    })
}

/// One round with the server: take its newer choices, give it ours. True
/// when this PC's column changed, so the engine loads the packs again.
/// A server from before word pack choices has no such page; that's not an
/// error, there's just nothing to sync.
pub fn sync(client: &Client, settings: &Settings) -> Result<bool, Failure> {
    let before = overrides(settings);
    let remote = match client.word_pack_choices() {
        Ok(remote) => remote,
        Err(ServerError::Rejected { status: 404, .. }) => {
            log::debug!("Word packs: this server doesn't keep choices");
            return Ok(false);
        }
        Err(e) => return Err(e.into()),
    };
    let account = format!("{}|{}", settings.server_url, settings.account_user_id);
    let store = |e: std::io::Error| Failure::Store(format!("Couldn't save the word pack choices ({e})"));
    let merge = |remote: &[fnspeak_core::vocab::PackChoice]| {
        PackMatrix::update(&file(), |m| {
            m.adopt_account(&account, PLATFORM);
            m.merge(remote)
        })
    };
    let push = merge(&remote).map_err(store)?;
    if !push.is_empty() {
        let now = client.push_word_pack_choices(&push)?;
        merge(&now).map_err(store)?;
        log::info!("Word packs: sent {} choice(s)", push.len());
    }
    let changed = overrides(settings) != before;
    if changed {
        log::info!("Word packs: this PC's choices changed in sync");
    }
    Ok(changed)
}
