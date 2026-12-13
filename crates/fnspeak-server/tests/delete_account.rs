// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

mod common;

use axum::http::StatusCode;
use common::{team_with_member, TestApp};
use fnspeak_server::args;
use fnspeak_server::auth::delete_account;
use fnspeak_server::db::Backend;
use fnspeak_server::error::ApiError;
use serde_json::{json, Value};

const CONFIRM: &str = "delete my account";

fn id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn note(id: &str, title: &str) -> Value {
    json!({ "id": id, "created_at": 1_000, "updated_at": 2_000, "title": title, "body_md": "pgvector notes",
            "source": "dictation", "tags_json": "[]", "pinned": 0 })
}

fn meeting(title: &str) -> Value {
    json!({ "started_at": 1, "updated_at": 2, "title": title,
            "segments": [{ "started_ms": 0, "ended_ms": 10, "speaker": "A", "text": "hello" }] })
}

async fn user_id(app: &TestApp, token: &str) -> String {
    let (status, me) = app.get("/v1/me", token).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    me["user"]["id"].as_str().unwrap().to_string()
}

async fn count(app: &TestApp, sql: &str, arg: &str) -> i64 {
    app.state.db.query_one(sql, args![arg]).await.unwrap().int(0)
}

/// Every row any table holds for `user`, summed. Zero means nothing is left.
async fn rows_for(app: &TestApp, user: &str, email: &str) -> Vec<(&'static str, i64)> {
    let mut out = Vec::new();
    for (name, sql) in [
        ("users", "SELECT COUNT(*) FROM users WHERE id = $1"),
        ("api_tokens", "SELECT COUNT(*) FROM api_tokens WHERE user_id = $1"),
        ("memberships", "SELECT COUNT(*) FROM memberships WHERE user_id = $1"),
        ("teams", "SELECT COUNT(*) FROM teams WHERE created_by = $1"),
        ("notes", "SELECT COUNT(*) FROM notes WHERE user_id = $1"),
        ("meetings", "SELECT COUNT(*) FROM meetings WHERE user_id = $1"),
        ("word_pack_choices", "SELECT COUNT(*) FROM word_pack_choices WHERE user_id = $1"),
        ("glossary_terms", "SELECT COUNT(*) FROM glossary_terms WHERE added_by = $1"),
        ("team_snippets", "SELECT COUNT(*) FROM team_snippets WHERE added_by = $1"),
        ("invites", "SELECT COUNT(*) FROM invites WHERE invited_by = $1 OR accepted_by = $1"),
    ] {
        out.push((name, count(app, sql, user).await));
    }
    out.push(("invites to", count(app, "SELECT COUNT(*) FROM invites WHERE email = $1", email).await));
    out.push(("login_tokens", count(app, "SELECT COUNT(*) FROM login_tokens WHERE email = $1", email).await));
    out
}

/// Rows in the SQLite search indexes that match the word only Ada's note
/// and meeting use. MATCH reads the index itself, not the notes table, so a
/// row whose trigger didn't fire would still show. Postgres keeps its search
/// columns in the rows, so there is nothing separate to check there.
async fn fts_hits(app: &TestApp) -> (i64, i64) {
    if app.state.db.backend() != Backend::Sqlite {
        return (0, 0);
    }
    let notes = count(app, "SELECT COUNT(*) FROM notes_fts WHERE notes_fts MATCH $1", "zanzibarquux").await;
    let meetings = count(app, "SELECT COUNT(*) FROM meetings_fts WHERE meetings_fts MATCH $1", "zanzibarquux").await;
    (notes, meetings)
}

fn all_zero(rows: &[(&str, i64)]) -> bool {
    rows.iter().all(|(_, n)| *n == 0)
}

async fn fill(app: &TestApp, token: &str) {
    let n = id();
    assert_eq!(app.put(&format!("/v1/notes/{n}"), token, note(&n, "Mine")).await.0, StatusCode::OK);
    assert_eq!(app.put(&format!("/v1/meetings/{}", id()), token, meeting("1:1")).await.0, StatusCode::OK);
    let (status, _) = app
        .post(
            "/v1/word-pack-choices",
            token,
            json!({ "choices": [{ "pack_id": "medical", "platform": "macos", "enabled": true, "updated_at": 1 }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn deletes_everything_for_the_user_and_nothing_else() {
    let app = TestApp::new().await;
    let ada = app.sign_in("ada@example.com").await;
    let second_device = app.sign_in("ada@example.com").await;
    let bo = app.sign_in("bo@example.com").await;
    let ada_id = user_id(&app, &ada).await;
    let bo_id = user_id(&app, &bo).await;
    fill(&app, &ada).await;
    fill(&app, &bo).await;

    // Ada's personal team glossary and snippets.
    let (_, me) = app.get("/v1/me", &ada).await;
    let personal = me["teams"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(app.post(&format!("/v1/teams/{personal}/glossary"), &ada, json!({ "terms": ["Corvane"] })).await.0, StatusCode::CREATED);
    assert_eq!(
        app.post(&format!("/v1/teams/{personal}/snippets"), &ada, json!({ "trigger": "my address", "text": "1 Main St" })).await.0,
        StatusCode::CREATED
    );
    // An unused sign-in link for Ada.
    app.call("POST", "/v1/auth/magic-link", None, Some(json!({ "email": "ada@example.com" }))).await;

    // Words only Ada's note and meeting have, to find them in the search index.
    let n = id();
    let mut marked = note(&n, "Zanzibarquux");
    marked["body_md"] = json!("zanzibarquux");
    assert_eq!(app.put(&format!("/v1/notes/{n}"), &ada, marked).await.0, StatusCode::OK);
    assert_eq!(app.put(&format!("/v1/meetings/{}", id()), &ada, meeting("Zanzibarquux sync")).await.0, StatusCode::OK);
    if app.state.db.backend() == Backend::Sqlite {
        assert_eq!(fts_hits(&app).await, (1, 1));
    }

    let before_bo = rows_for(&app, &bo_id, "bo@example.com").await;
    assert!(!all_zero(&rows_for(&app, &ada_id, "ada@example.com").await));

    let (status, body) = app.call("DELETE", "/v1/me", Some(&ada), Some(json!({ "confirm": CONFIRM }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(body, Value::Null);

    let left = rows_for(&app, &ada_id, "ada@example.com").await;
    assert!(all_zero(&left), "left behind: {left:?}");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM teams WHERE id = $1", &personal).await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM glossary_terms WHERE team_id = $1", &personal).await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM team_snippets WHERE team_id = $1", &personal).await, 0);

    // Bo is untouched.
    assert_eq!(rows_for(&app, &bo_id, "bo@example.com").await, before_bo);
    assert_eq!(app.get("/v1/me", &bo).await.0, StatusCode::OK);

    // Every device is signed out.
    assert_eq!(app.get("/v1/me", &ada).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get("/v1/me", &second_device).await.0, StatusCode::UNAUTHORIZED);
    let (status, body) = app.call("DELETE", "/v1/me", Some(&ada), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "unauthorized");

    // Nothing of Ada's is left in the search index.
    assert_eq!(fts_hits(&app).await, (0, 0));

    // Signing in again starts a fresh account.
    let again = app.sign_in("ada@example.com").await;
    assert_ne!(user_id(&app, &again).await, ada_id);
}

#[tokio::test]
async fn no_body_is_fine() {
    let app = TestApp::new().await;
    let token = app.sign_in("cy@example.com").await;
    let (status, _) = app.call("DELETE", "/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/v1/me", &token).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_wrong_confirmation_deletes_nothing() {
    let app = TestApp::new().await;
    let token = app.sign_in("di@example.com").await;
    for body in [
        json!({ "confirm": "delete my acount" }),
        json!({ "confirm": "DELETE MY ACCOUNT" }),
        json!({}),
        json!({ "confirm": 1 }),
        json!("x"),
    ] {
        let (status, err) = app.call("DELETE", "/v1/me", Some(&token), Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(err["error"]["code"], "bad_request");
    }
    // Not JSON at all.
    let req = axum::http::Request::builder()
        .method("DELETE")
        .uri("/v1/me")
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::from("yes please"))
        .unwrap();
    assert_eq!(app.send(req).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(app.get("/v1/me", &token).await.0, StatusCode::OK);
}

#[tokio::test]
async fn owner_of_a_team_with_members_gets_409_and_nothing_is_deleted() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "own@example.com", "mem@example.com").await;
    let owner_id = user_id(&app, &owner).await;
    fill(&app, &owner).await;
    let before = rows_for(&app, &owner_id, "own@example.com").await;

    let (status, body) = app.call("DELETE", "/v1/me", Some(&owner), Some(json!({ "confirm": CONFIRM }))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "team_has_members");
    assert_eq!(
        body["error"]["message"],
        "Remove the other members of your team, or make one of them the owner, before deleting your account."
    );
    assert_eq!(rows_for(&app, &owner_id, "own@example.com").await, before);
    assert_eq!(app.get("/v1/me", &owner).await.0, StatusCode::OK);
    assert_eq!(app.get(&format!("/v1/teams/{team_id}"), &member).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_member_leaves_their_team_behind() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "boss@example.com", "staff@example.com").await;
    let member_id = user_id(&app, &member).await;
    let path = format!("/v1/teams/{team_id}/glossary");
    assert_eq!(app.post(&path, &member, json!({ "terms": ["Priya Raman"] })).await.0, StatusCode::CREATED);

    let (status, body) = app.call("DELETE", "/v1/me", Some(&member), Some(json!({ "confirm": CONFIRM }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // The team and the term stay for the owner; the term no longer names the member.
    let (status, team) = app.get(&format!("/v1/teams/{team_id}"), &owner).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(team["members"].as_array().unwrap().len(), 1);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM glossary_terms WHERE team_id = $1", &team_id).await, 1);
    assert!(all_zero(&rows_for(&app, &member_id, "staff@example.com").await));
}

#[tokio::test]
async fn a_co_owner_can_leave_and_the_team_stays() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "first@example.com", "second@example.com").await;
    let member_id = user_id(&app, &member).await;
    let owner_id = user_id(&app, &owner).await;
    let (status, _) =
        app.call("PATCH", &format!("/v1/teams/{team_id}/members/{member_id}"), Some(&owner), Some(json!({ "role": "owner" }))).await;
    assert!(status.is_success(), "{status}");

    // The team's creator deletes their account: the other owner keeps the team.
    let (status, body) = app.call("DELETE", "/v1/me", Some(&owner), Some(json!({ "confirm": CONFIRM }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(all_zero(&rows_for(&app, &owner_id, "first@example.com").await));
    let (status, team) = app.get(&format!("/v1/teams/{team_id}"), &member).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(team["members"].as_array().unwrap().len(), 1);
    let created_by = app.state.db.query_one("SELECT created_by FROM teams WHERE id = $1", args![&team_id]).await.unwrap().text(0);
    assert_eq!(created_by, member_id);
}

#[tokio::test]
async fn a_shared_team_with_only_the_owner_goes_with_the_account() {
    let app = TestApp::new().await;
    let token = app.sign_in("solo@example.com").await;
    let (status, team) = app.post("/v1/teams", &token, json!({ "name": "Side project" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let team_id = team["id"].as_str().unwrap().to_string();
    app.post(&format!("/v1/teams/{team_id}/glossary"), &token, json!({ "terms": ["Talvik"] })).await;
    // A pending invite to someone who never answered.
    let (status, _) = app.post(&format!("/v1/teams/{team_id}/invites"), &token, json!({ "email": "later@example.com" })).await;
    assert_eq!(status, StatusCode::CREATED);
    // A note shared with that team.
    let n = id();
    let mut shared = note(&n, "Plan");
    shared["visibility"] = json!("team");
    shared["shared_with_team_id"] = json!(team_id);
    assert_eq!(app.put(&format!("/v1/notes/{n}"), &token, shared).await.0, StatusCode::OK);

    let (status, body) = app.call("DELETE", "/v1/me", Some(&token), Some(json!({ "confirm": CONFIRM }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM teams WHERE id = $1", &team_id).await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM glossary_terms WHERE team_id = $1", &team_id).await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM invites WHERE team_id = $1", &team_id).await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM notes WHERE id = $1", &n).await, 0);
}

/// The check before the transaction passed, then someone joined: the
/// transaction itself must refuse, and leave everything in place.
#[tokio::test]
async fn someone_joining_after_the_check_stops_the_delete() {
    let app = TestApp::new().await;
    let owner = app.sign_in("late@example.com").await;
    let owner_id = user_id(&app, &owner).await;
    let joiner = app.sign_in("joiner@example.com").await;
    let (status, team) = app.post("/v1/teams", &owner, json!({ "name": "Racing" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let team_id = team["id"].as_str().unwrap().to_string();
    fill(&app, &owner).await;

    // The handler's check would pass here: the owner is alone. Then the
    // invite is accepted before the delete runs.
    assert_eq!(
        app.post(&format!("/v1/teams/{team_id}/invites"), &owner, json!({ "email": "joiner@example.com" })).await.0,
        StatusCode::CREATED
    );
    let invite = app.last_token_for("joiner@example.com", "/v1/invites/");
    assert_eq!(app.post(&format!("/v1/invites/{invite}/accept"), &joiner, json!({})).await.0, StatusCode::OK);
    let before = rows_for(&app, &owner_id, "late@example.com").await;

    let result = delete_account(&app.state.db, &owner_id, "late@example.com").await;
    assert!(matches!(result, Err(ApiError::TeamHasMembers)), "{result:?}");
    assert_eq!(rows_for(&app, &owner_id, "late@example.com").await, before);
    assert_eq!(app.get("/v1/me", &owner).await.0, StatusCode::OK);
    assert_eq!(app.get(&format!("/v1/teams/{team_id}"), &joiner).await.0, StatusCode::OK);
}

/// A user already gone (another request deleted them first) rolls the whole
/// thing back, so nothing keyed to the email is touched either.
#[tokio::test]
async fn a_user_who_is_already_gone_changes_nothing() {
    let app = TestApp::new().await;
    app.call("POST", "/v1/auth/magic-link", None, Some(json!({ "email": "ghost@example.com" }))).await;
    let links = || count(&app, "SELECT COUNT(*) FROM login_tokens WHERE email = $1", "ghost@example.com");
    assert_eq!(links().await, 1);
    let result = delete_account(&app.state.db, &id(), "ghost@example.com").await;
    assert!(matches!(result, Err(ApiError::Unauthorized)), "{result:?}");
    assert_eq!(links().await, 1);
}

/// An invite the user accepted names the address it was sent to. The server
/// only lets the invited address accept, but a row can still differ from the
/// account's email (written before a rule change, or by hand), so it goes with
/// the account by `accepted_by` too.
#[tokio::test]
async fn invites_the_user_accepted_are_deleted() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "lead@example.com", "dev@example.com").await;
    let owner_id = user_id(&app, &owner).await;
    let member_id = user_id(&app, &member).await;
    app.state
        .db
        .execute(
            "INSERT INTO invites (id, team_id, email, role, token_hash, invited_by, created_at, expires_at, accepted_at, accepted_by)
             VALUES ($1, $2, $3, 'member', $4, $5, 1, 2, 1, $6)",
            args![id(), &team_id, "dev.alias@example.com", id(), &owner_id, &member_id],
        )
        .await
        .unwrap();

    let (status, _) = app.call("DELETE", "/v1/me", Some(&member), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM invites WHERE email = $1", "dev.alias@example.com").await, 0);
}
