// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

mod common;

use axum::http::StatusCode;
use common::TestApp;
use serde_json::{json, Value};

const PATH: &str = "/v1/word-pack-choices";

fn cell(choices: &Value, pack: &str, platform: &str) -> Option<(bool, i64)> {
    choices["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["pack_id"] == pack && c["platform"] == platform)
        .map(|c| (c["enabled"].as_bool().unwrap(), c["updated_at"].as_i64().unwrap()))
}

fn statuses(answer: &Value) -> Vec<String> {
    answer["results"].as_array().unwrap().iter().map(|r| r["status"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn newest_choice_wins_per_cell() {
    let app = TestApp::new().await;
    let user = app.sign_in("packs@example.com").await;

    let (status, empty) = app.get(PATH, &user).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty, json!({ "choices": [] }));

    // A Mac turns the pack off for the iPhone and on for itself.
    let (status, answer) = app
        .post(
            PATH,
            &user,
            json!({ "choices": [
                { "pack_id": "phone-apps", "platform": "ios", "enabled": false, "updated_at": 1000 },
                { "pack_id": "phone-apps", "platform": "macos", "enabled": true, "updated_at": 1000 },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(statuses(&answer), ["applied", "applied"]);
    assert_eq!(cell(&answer, "phone-apps", "ios"), Some((false, 1000)));
    assert_eq!(cell(&answer, "phone-apps", "macos"), Some((true, 1000)));
    assert_eq!(cell(&answer, "phone-apps", "windows"), None);

    // An older write and one at the same time both lose; a newer one wins.
    // Each cell is decided on its own.
    let (_, answer) = app
        .post(
            PATH,
            &user,
            json!({ "choices": [
                { "pack_id": "phone-apps", "platform": "ios", "enabled": true, "updated_at": 999 },
                { "pack_id": "phone-apps", "platform": "macos", "enabled": false, "updated_at": 1000 },
                { "pack_id": "phone-apps", "platform": "windows", "enabled": false, "updated_at": 5 },
            ] }),
        )
        .await;
    assert_eq!(statuses(&answer), ["stale", "stale", "applied"]);
    assert_eq!(cell(&answer, "phone-apps", "ios"), Some((false, 1000)));
    assert_eq!(cell(&answer, "phone-apps", "macos"), Some((true, 1000)));
    assert_eq!(cell(&answer, "phone-apps", "windows"), Some((false, 5)));

    let (_, answer) = app
        .post(PATH, &user, json!({ "choices": [{ "pack_id": "phone-apps", "platform": "ios", "enabled": true, "updated_at": 2000 }] }))
        .await;
    assert_eq!(statuses(&answer), ["applied"]);

    // Another device reads exactly what's stored, ordered by pack and platform.
    let (_, all) = app.get(PATH, &user).await;
    assert_eq!(
        all,
        json!({ "choices": [
            { "pack_id": "phone-apps", "platform": "ios", "enabled": true, "updated_at": 2000 },
            { "pack_id": "phone-apps", "platform": "macos", "enabled": true, "updated_at": 1000 },
            { "pack_id": "phone-apps", "platform": "windows", "enabled": false, "updated_at": 5 },
        ] })
    );
}

#[tokio::test]
async fn bad_cells_are_rejected_one_by_one() {
    let app = TestApp::new().await;
    let user = app.sign_in("packs-bad@example.com").await;
    let (status, answer) = app
        .post(
            PATH,
            &user,
            json!({ "choices": [
                { "pack_id": "Phone Apps", "platform": "ios", "enabled": true, "updated_at": 1 },
                { "pack_id": "phone-apps", "platform": "android", "enabled": true, "updated_at": 1 },
                { "pack_id": "phone-apps", "platform": "ios", "enabled": true, "updated_at": 0 },
                { "pack_id": "x".repeat(65), "platform": "ios", "enabled": true, "updated_at": 1 },
                { "pack_id": "a-pack-this-app-doesnt-know-2", "platform": "windows", "enabled": true, "updated_at": 1 },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(statuses(&answer), ["rejected", "rejected", "rejected", "rejected", "applied"]);
    assert!(answer["results"][1]["error"].as_str().unwrap().contains("macos, ios, windows"));
    assert_eq!(answer["choices"].as_array().unwrap().len(), 1);

    let too_many: Vec<Value> =
        (0..301).map(|i| json!({ "pack_id": format!("p{i}"), "platform": "ios", "enabled": true, "updated_at": 1 })).collect();
    assert_eq!(app.post(PATH, &user, json!({ "choices": too_many })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(app.call("GET", PATH, None, None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn choices_are_per_user() {
    let app = TestApp::new().await;
    let alice = app.sign_in("packs-alice@example.com").await;
    let bob = app.sign_in("packs-bob@example.com").await;
    let off = json!({ "choices": [{ "pack_id": "phone-apps", "platform": "windows", "enabled": false, "updated_at": 10 }] });
    assert_eq!(statuses(&app.post(PATH, &alice, off.clone()).await.1), ["applied"]);
    // Bob's identical cell is his own, not a stale copy of Alice's.
    assert_eq!(statuses(&app.post(PATH, &bob, off).await.1), ["applied"]);
    let on = json!({ "choices": [{ "pack_id": "phone-apps", "platform": "windows", "enabled": true, "updated_at": 20 }] });
    app.post(PATH, &bob, on).await;
    assert_eq!(cell(&app.get(PATH, &alice).await.1, "phone-apps", "windows"), Some((false, 10)));
    assert_eq!(cell(&app.get(PATH, &bob).await.1, "phone-apps", "windows"), Some((true, 20)));
}
