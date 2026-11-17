// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What a FnSpeak server sends and takes, as ServerClient.swift decodes
//! them (crates/fnspeak-server is the source of truth). Field names are the
//! server's snake_case. Plain Rust, tested on every platform.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Status {
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub email: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Verified {
    pub token: String,
    pub token_id: String,
    pub user: User,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub personal: bool,
    pub role: String,
}

impl Team {
    /// Owners and admins manage who's on a team.
    pub fn can_manage(&self) -> bool {
        self.role == "owner" || self.role == "admin"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Member {
    pub user_id: String,
    pub email: String,
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TeamDetail {
    pub id: String,
    pub name: String,
    pub personal: bool,
    pub role: String,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Invite {
    pub id: String,
    pub email: String,
    pub role: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct InviteList {
    pub invites: Vec<Invite>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TeamRef {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AcceptedInvite {
    pub team: TeamRef,
    pub role: String,
    pub joined: bool,
}

/// What a server with plans tells the app to show.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Plan {
    pub summary: Option<String>,
    pub detail: Option<String>,
    pub progress: Option<f64>,
    pub actions: Option<Vec<PlanAction>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PlanAction {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Link {
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct SignInProviders {
    pub google: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Me {
    pub user: User,
    pub teams: Vec<Team>,
}

impl Me {
    /// Teams other than the personal one, which is just the user.
    pub fn shared_teams(&self) -> Vec<Team> {
        self.teams.iter().filter(|t| !t.personal).cloned().collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct GlossaryTerm {
    pub id: String,
    pub team_id: String,
    pub term: String,
    /// The email of whoever added it, when the server says.
    #[serde(default)]
    pub added_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct GlossaryList {
    pub terms: Vec<GlossaryTerm>,
}

/// The answer to a change whose details the app doesn't need.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Ignored {}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TeamSnippet {
    pub id: String,
    pub team_id: String,
    pub team_name: String,
    pub trigger: String,
    pub text: String,
    #[serde(default)]
    pub added_by: Option<String>,
    pub can_edit: bool,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TeamSnippetList {
    pub snippets: Vec<TeamSnippet>,
}

// ---- Sync ----

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RemoteNote {
    pub id: String,
    pub user_id: String,
    pub shared_with_team_id: Option<String>,
    pub visibility: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub title: String,
    pub body_md: String,
    pub source: String,
    pub meeting_id: Option<String>,
    pub tags_json: String,
    pub pinned: bool,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSegment {
    pub started_ms: i64,
    pub ended_ms: i64,
    pub speaker: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RemoteMeeting {
    pub id: String,
    pub user_id: String,
    pub shared_with_team_id: Option<String>,
    pub visibility: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub updated_at: i64,
    pub title: String,
    pub participants_json: String,
    pub status: String,
    pub summary_md: String,
    pub action_items_json: String,
    pub deleted: bool,
    #[serde(default)]
    pub raw_transcript_md: Option<String>,
    #[serde(default)]
    pub segments: Option<Vec<RemoteSegment>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Changes {
    pub notes: Vec<RemoteNote>,
    pub meetings: Vec<RemoteMeeting>,
    pub cursor: i64,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NoteUpload {
    pub id: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub title: String,
    pub body_md: String,
    pub source: String,
    pub meeting_id: Option<String>,
    pub tags_json: Vec<String>,
    pub pinned: bool,
    pub shared_with_team_id: Option<String>,
    pub visibility: String,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionItemUpload {
    pub owner: Option<String>,
    pub task: String,
    pub due: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MeetingUpload {
    pub id: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub updated_at: i64,
    pub title: String,
    pub participants_json: Vec<String>,
    pub status: String,
    pub summary_md: String,
    pub action_items_json: Vec<ActionItemUpload>,
    pub raw_transcript_md: String,
    pub shared_with_team_id: Option<String>,
    pub visibility: String,
    pub deleted: bool,
    /// Only sent when the transcript changed; the server keeps what it has otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<RemoteSegment>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PushBatch<'a> {
    pub notes: &'a [NoteUpload],
    pub meetings: &'a [MeetingUpload],
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PushResult {
    pub kind: String,
    pub id: String,
    /// `applied`, `stale`, `forbidden` or `rejected`.
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PushResponse {
    pub results: Vec<PushResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bodies as crates/fnspeak-server writes them (auth.rs, teams.rs,
    // glossary.rs, snippets.rs, store.rs, sync.rs).

    #[test]
    fn reads_accounts_and_teams() {
        let me: Me = serde_json::from_str(r#"{"user":{"id":"u1","email":"a@x.test","created_at":5},"teams":[{"id":"p","name":"Personal","personal":true,"role":"owner"},{"id":"t","name":"Acme","personal":false,"role":"member"}]}"#).unwrap();
        assert_eq!(me.shared_teams().len(), 1);
        assert!(!me.shared_teams()[0].can_manage());
        let v: Verified = serde_json::from_str(r#"{"token":"fst_x","token_id":"tid","user":{"id":"u1","email":"a@x.test"}}"#).unwrap();
        assert_eq!(v.token_id, "tid");
        let d: TeamDetail = serde_json::from_str(r#"{"id":"t","name":"Acme","personal":false,"created_at":1,"role":"owner","members":[{"user_id":"u1","email":"a@x.test","role":"owner","joined_at":1}]}"#).unwrap();
        assert_eq!(d.members[0].user_id, "u1");
        let i: InviteList =
            serde_json::from_str(r#"{"invites":[{"id":"i","email":"b@x.test","role":"member","created_at":1,"expires_at":2}]}"#).unwrap();
        assert_eq!(i.invites[0].expires_at, 2);
        let a: AcceptedInvite = serde_json::from_str(r#"{"team":{"id":"t","name":"Acme"},"role":"member","joined":true}"#).unwrap();
        assert!(a.joined);
        let p: SignInProviders = serde_json::from_str(r#"{"google":false}"#).unwrap();
        assert_eq!(p.google, Some(false));
    }

    #[test]
    fn reads_glossary_and_snippets() {
        let g: GlossaryList =
            serde_json::from_str(r#"{"terms":[{"id":"g","team_id":"t","term":"pgvector","added_by":null,"created_at":1}]}"#).unwrap();
        assert_eq!(g.terms[0].added_by, None);
        let s: TeamSnippetList = serde_json::from_str(r#"{"snippets":[{"id":"s","team_id":"t","team_name":"Acme","trigger":"sig","text":"Best","added_by":"a@x.test","can_edit":true,"created_at":1,"updated_at":2}]}"#).unwrap();
        assert!(s.snippets[0].can_edit);
        let _: Ignored = serde_json::from_str(r#"{"added":[{"id":"g","term":"x"}]}"#).unwrap();
    }

    #[test]
    fn reads_changes_and_push_results() {
        let c: Changes = serde_json::from_str(r#"{"notes":[{"id":"n","user_id":"u","shared_with_team_id":null,"visibility":"private","created_at":1000,"updated_at":2000,"title":"T","body_md":"B","source":"quick","meeting_id":null,"tags_json":"[\"a\"]","pinned":false,"deleted":false,"seq":3}],"meetings":[{"id":"m","user_id":"u","shared_with_team_id":"t","visibility":"team","started_at":1000,"ended_at":null,"updated_at":3000,"title":"M","participants_json":"[]","status":"done","summary_md":"","action_items_json":"[]","deleted":false,"seq":4}],"cursor":4,"more":false}"#).unwrap();
        assert_eq!(c.notes[0].tags_json, "[\"a\"]");
        assert_eq!(c.meetings[0].segments, None);
        assert_eq!(c.meetings[0].raw_transcript_md, None);
        let r: PushResponse = serde_json::from_str(
            r#"{"results":[{"kind":"note","id":"n","status":"applied"},{"kind":"note","id":"x","status":"rejected","error":"bad"}]}"#,
        )
        .unwrap();
        assert_eq!(r.results[1].error.as_deref(), Some("bad"));
    }

    #[test]
    fn writes_uploads_as_the_server_takes_them() {
        let m = MeetingUpload {
            id: "m".into(),
            started_at: 1,
            ended_at: None,
            updated_at: 2,
            title: "M".into(),
            participants_json: vec!["Ana".into()],
            status: "done".into(),
            summary_md: String::new(),
            action_items_json: vec![ActionItemUpload { owner: None, task: "Ship".into(), due: None, done: false }],
            raw_transcript_md: String::new(),
            shared_with_team_id: None,
            visibility: "private".into(),
            deleted: false,
            segments: None,
        };
        let text = serde_json::to_string(&m).unwrap();
        assert!(
            text.contains(r#""participants_json":["Ana"]"#)
                && text.contains(r#""action_items_json":[{"owner":null,"task":"Ship","due":null,"done":false}]"#)
        );
        assert!(!text.contains("segments"));
    }
}
