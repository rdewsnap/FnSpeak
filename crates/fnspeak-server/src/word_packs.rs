// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Word pack choices: which word packs a user has turned on or off on each
//! platform (`macos`, `ios`, `windows`), so every device shows and applies
//! the same choices. A choice is one cell, (pack id, platform) → on or off,
//! with the `updated_at` (Unix ms) of the device that made it. Only
//! explicit choices are stored; a cell with no row means the pack's own
//! default. The newest `updated_at` for a cell wins, as with notes: the
//! client's clock is taken as it is, and a tie keeps what the server has.
//!
//! The server doesn't know the packs themselves (they ship inside the apps),
//! so any well-formed pack id is accepted; a newer app may know a pack an
//! older one doesn't.

use std::collections::HashSet;

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::args;
use crate::auth::AuthUser;
use crate::db::{Db, Row};
use crate::error::{ApiError, ApiResult};
use crate::AppState;

/// The platforms a choice can be for. Keep this the same as `PLATFORMS`
/// in fnspeak-core's vocab/pack_choices.rs.
pub const PLATFORMS: &[&str] = &["macos", "ios", "windows"];
const MAX_BATCH: usize = 300;
/// Rows one user may have: 1000 packs on all three platforms.
const MAX_CHOICES: usize = 3000;
const MAX_PACK_ID_CHARS: usize = 64;

fn choice_json(r: &Row) -> Value {
    json!({
        "pack_id": r.text(0),
        "platform": r.text(1),
        "enabled": r.bool(2),
        "updated_at": r.int(3),
    })
}

async fn all(db: &Db, user_id: &str) -> ApiResult<Vec<Value>> {
    let rows = db
        .query(
            "SELECT pack_id, platform, enabled, updated_at FROM word_pack_choices WHERE user_id = $1
             ORDER BY pack_id, platform",
            args![user_id],
        )
        .await?;
    Ok(rows.iter().map(choice_json).collect())
}

/// `GET /v1/word-pack-choices`: every choice the user has made, on every platform.
pub async fn list(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "choices": all(&state.db, &user.user_id).await? })))
}

#[derive(Deserialize)]
pub struct ChoiceIn {
    #[serde(default)]
    pack_id: String,
    #[serde(default)]
    platform: String,
    enabled: bool,
    #[serde(default)]
    updated_at: i64,
}

#[derive(Deserialize)]
pub struct ChoiceBatch {
    choices: Vec<ChoiceIn>,
}

/// What's wrong with a choice, if anything.
fn problem(c: &ChoiceIn) -> Option<String> {
    let id_ok = !c.pack_id.is_empty()
        && c.pack_id.chars().count() <= MAX_PACK_ID_CHARS
        && c.pack_id.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-');
    if !id_ok {
        return Some(format!("pack_id must be 1 to {MAX_PACK_ID_CHARS} lowercase letters, digits and hyphens"));
    }
    if !PLATFORMS.contains(&c.platform.as_str()) {
        return Some(format!("platform must be one of {}", PLATFORMS.join(", ")));
    }
    if c.updated_at <= 0 {
        return Some("updated_at is required".into());
    }
    None
}

/// `POST /v1/word-pack-choices` with `{"choices": [{pack_id, platform,
/// enabled, updated_at}]}`. Each cell is stored only if it's newer than the
/// server's. Answers with what happened to each (`applied`, `stale` or
/// `rejected`) and every choice the user now has, so a device can take the
/// winners in one round trip.
pub async fn push(State(state): State<AppState>, user: AuthUser, Json(batch): Json<ChoiceBatch>) -> ApiResult<Json<Value>> {
    if batch.choices.len() > MAX_BATCH {
        return Err(ApiError::bad(format!("at most {MAX_BATCH} choices per batch")));
    }
    let existing = state
        .db
        .query("SELECT pack_id, platform FROM word_pack_choices WHERE user_id = $1", args![&user.user_id])
        .await?;
    let mut cells: HashSet<(String, String)> = existing.iter().map(|r| (r.text(0), r.text(1))).collect();
    let mut results = Vec::with_capacity(batch.choices.len());
    for c in batch.choices {
        let key = (c.pack_id.clone(), c.platform.clone());
        let rejected = problem(&c).or_else(|| {
            (!cells.contains(&key) && cells.len() >= MAX_CHOICES).then(|| format!("at most {MAX_CHOICES} word pack choices"))
        });
        if let Some(error) = rejected {
            results.push(json!({ "pack_id": c.pack_id, "platform": c.platform, "status": "rejected", "error": error }));
            continue;
        }
        let changed = state
            .db
            .execute(
                "INSERT INTO word_pack_choices (user_id, pack_id, platform, enabled, updated_at)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (user_id, pack_id, platform) DO UPDATE SET
                     enabled = excluded.enabled, updated_at = excluded.updated_at
                 WHERE excluded.updated_at > word_pack_choices.updated_at",
                args![&user.user_id, &c.pack_id, &c.platform, c.enabled, c.updated_at],
            )
            .await?;
        cells.insert(key);
        let status = if changed == 1 { "applied" } else { "stale" };
        results.push(json!({ "pack_id": c.pack_id, "platform": c.platform, "status": status }));
    }
    Ok(Json(json!({ "results": results, "choices": all(&state.db, &user.user_id).await? })))
}
