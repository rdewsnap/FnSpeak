// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

mod common;

use axum::http::StatusCode;
use common::{team_with_member, TestApp};
use serde_json::{json, Value};

#[tokio::test]
async fn create_team_invite_and_accept() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "owner@example.com", "member@example.com").await;

    let (status, team) = app.get(&format!("/v1/teams/{team_id}"), &member).await;
    assert_eq!(status, StatusCode::OK);
    let members = team["members"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    let roles: Vec<(&str, &str)> = members.iter().map(|m| (m["email"].as_str().unwrap(), m["role"].as_str().unwrap())).collect();
    assert!(roles.contains(&("owner@example.com", "owner")));
    assert!(roles.contains(&("member@example.com", "member")));

    let (_, teams) = app.get("/v1/teams", &member).await;
    assert_eq!(teams["teams"].as_array().unwrap().len(), 2, "personal team plus the new one");

    // Members can't invite.
    let (status, _) = app.post(&format!("/v1/teams/{team_id}/invites"), &member, json!({ "email": "x@example.com" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The owner can promote them, after which they can.
    let member_id = members.iter().find(|m| m["role"] == "member").unwrap()["user_id"].as_str().unwrap();
    let (status, _) =
        app.call("PATCH", &format!("/v1/teams/{team_id}/members/{member_id}"), Some(&owner), Some(json!({ "role": "admin" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app.post(&format!("/v1/teams/{team_id}/invites"), &member, json!({ "email": "x@example.com" })).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn invite_is_bound_to_its_email_and_single_use() {
    let app = TestApp::new().await;
    let owner = app.sign_in("o@example.com").await;
    let stranger = app.sign_in("stranger@example.com").await;
    let (_, team) = app.post("/v1/teams", &owner, json!({ "name": "Design" })).await;
    let team_id = team["id"].as_str().unwrap();
    app.post(&format!("/v1/teams/{team_id}/invites"), &owner, json!({ "email": "Invitee@Example.com" })).await;
    let invite = app.last_token_for("invitee@example.com", "/v1/invites/");

    let (status, info) = app.call("GET", &format!("/v1/invites/{invite}"), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(info["team"]["name"], "Design");
    assert_eq!(info["status"], "pending");

    let (status, _) = app.post(&format!("/v1/invites/{invite}/accept"), &stranger, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let invitee = app.sign_in("invitee@example.com").await;
    let (status, _) = app.post(&format!("/v1/invites/{invite}/accept"), &invitee, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = app.post(&format!("/v1/invites/{invite}/accept"), &invitee, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn outsiders_cant_see_a_team_and_personal_teams_cant_invite() {
    let app = TestApp::new().await;
    let a = app.sign_in("a@example.com").await;
    let b = app.sign_in("b@example.com").await;
    let (_, team) = app.post("/v1/teams", &a, json!({ "name": "Secret" })).await;
    let (status, _) = app.get(&format!("/v1/teams/{}", team["id"].as_str().unwrap()), &b).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, me) = app.get("/v1/me", &a).await;
    let personal = me["teams"].as_array().unwrap().iter().find(|t| t["personal"] == Value::Bool(true)).unwrap();
    let (status, _) =
        app.post(&format!("/v1/teams/{}/invites", personal["id"].as_str().unwrap()), &a, json!({ "email": "b@example.com" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn last_owner_cant_leave() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "solo@example.com", "m@example.com").await;
    let (_, me) = app.get("/v1/me", &owner).await;
    let owner_id = me["user"]["id"].as_str().unwrap();
    let (status, _) = app.call("DELETE", &format!("/v1/teams/{team_id}/members/{owner_id}"), Some(&owner), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (_, me) = app.get("/v1/me", &member).await;
    let member_id = me["user"]["id"].as_str().unwrap();
    let (status, _) = app.call("DELETE", &format!("/v1/teams/{team_id}/members/{member_id}"), Some(&member), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_team_always_keeps_one_owner() {
    let app = TestApp::new().await;
    let (owner, member, team_id) = team_with_member(&app, "keep@example.com", "co@example.com").await;
    let id_of = |v: &serde_json::Value| v["user"]["id"].as_str().unwrap().to_string();
    let owner_id = id_of(&app.get("/v1/me", &owner).await.1);
    let member_id = id_of(&app.get("/v1/me", &member).await.1);
    let path = |id: &str| format!("/v1/teams/{team_id}/members/{id}");
    let set = |id: String, role: &'static str| {
        let path = path(&id);
        let owner = owner.clone();
        let app = &app;
        async move { app.call("PATCH", &path, Some(&owner), Some(json!({ "role": role }))).await.0 }
    };

    // The only owner can't step down, and a non-member is a 404.
    assert_eq!(set(owner_id.clone(), "admin").await, StatusCode::BAD_REQUEST);
    assert_eq!(set("nobody".into(), "admin").await, StatusCode::NOT_FOUND);
    // With a co-owner, one can step down, and then the other can't leave.
    assert_eq!(set(member_id.clone(), "owner").await, StatusCode::NO_CONTENT);
    assert_eq!(set(owner_id.clone(), "member").await, StatusCode::NO_CONTENT);
    let (status, _) = app.call("DELETE", &path(&member_id), Some(&member), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Promoting is always fine, and then the first owner may leave.
    let (status, _) = app.call("PATCH", &path(&owner_id), Some(&member), Some(json!({ "role": "owner" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app.call("DELETE", &path(&owner_id), Some(&owner), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, team) = app.get(&format!("/v1/teams/{team_id}"), &member).await;
    assert_eq!(team["members"].as_array().unwrap().len(), 1);
    assert_eq!(team["members"][0]["role"], "owner");
}
