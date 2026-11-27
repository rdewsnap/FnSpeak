// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

mod common;

use common::TestApp;
use fnspeak_server::db::Backend;

/// The word pack migration sits at slot 10. Slots 5, 7, 8 and 9 are held
/// (retired or used by the hosted service), so a fresh database must skip
/// them and still end up with every table.
#[tokio::test]
async fn fresh_database_skips_held_slots_and_records_word_packs_at_10() {
    let app = TestApp::new().await;
    let db = &app.state.db;
    match db.backend() {
        Backend::Sqlite => {
            let version = db.query_one("PRAGMA user_version", vec![]).await.unwrap().int(0);
            assert_eq!(version, 10);
        }
        #[cfg(feature = "postgres")]
        Backend::Postgres => {
            let rows = db.query("SELECT version, description FROM _sqlx_migrations ORDER BY version", vec![]).await.unwrap();
            let applied: Vec<(i64, String)> = rows.iter().map(|r| (r.int(0), r.text(1))).collect();
            let expected: Vec<(i64, String)> =
                [(1, "accounts"), (2, "invites"), (3, "notes_meetings"), (4, "glossary"), (6, "team_snippets"), (10, "word_pack_choices")]
                    .into_iter()
                    .map(|(v, d)| (v, d.to_string()))
                    .collect();
            assert_eq!(applied, expected);
        }
    }
    db.query("SELECT user_id, pack_id, platform, enabled, updated_at FROM word_pack_choices", vec![]).await.unwrap();
}

/// Builds before the move recorded the word pack migration as version 9.
/// Such a database must start, not try to create the table a second time.
#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_that_ran_word_packs_as_version_9_still_starts() {
    let app = TestApp::new().await;
    if app.state.db.backend() != Backend::Postgres {
        return;
    }
    let url = app.state.config.database_url.clone();
    app.state.db.execute("UPDATE _sqlx_migrations SET version = 9 WHERE version = 10", vec![]).await.unwrap();

    let db = fnspeak_server::db::Db::connect(&url).await.expect("reconnect after the old slot");

    let rows = db.query("SELECT version FROM _sqlx_migrations WHERE description = 'word_pack_choices'", vec![]).await.unwrap();
    let versions: Vec<i64> = rows.iter().map(|r| r.int(0)).collect();
    assert_eq!(versions, vec![10]);
}
