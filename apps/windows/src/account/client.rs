// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Talks to a FnSpeak server, as ServerClient.swift does: FnSpeak Cloud,
//! or anyone's own copy of crates/fnspeak-server. The same endpoints, JSON
//! and `Authorization: Bearer` header. Calls block; callers run them off
//! the UI and the tray's threads.

use super::shapes::*;
use super::text::{normalize, Network, ServerError};
use fnspeak_core::vocab::PackChoice;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The answer to `GET` and `POST /v1/word-pack-choices`.
#[derive(Deserialize)]
struct PackChoices {
    choices: Vec<PackChoice>,
}

pub struct Client {
    /// The server's address as normalized, without `/v1`.
    base: String,
    pub token: Option<String>,
    http: reqwest::blocking::Client,
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Client {
    /// None when the address isn't a usable URL.
    pub fn new(server: &str, token: Option<String>) -> Option<Client> {
        let base = normalize(server)?;
        // As URLSession is set up on the Mac: 30 s a request.
        let http =
            reqwest::blocking::Client::builder().timeout(Duration::from_secs(30)).connect_timeout(Duration::from_secs(15)).build().ok()?;
        Some(Client { base, token: token.filter(|t| !t.is_empty()), http })
    }

    // ---- Sign-in ----

    /// Ask for a sign-in link. With a `challenge` (the SHA-256 of a secret
    /// this PC keeps) the link opens the app and only this PC can finish it.
    pub fn request_sign_in_link(&self, email: &str, challenge: Option<&str>) -> Result<(), ServerError> {
        let mut body = serde_json::json!({ "email": email });
        if let Some(challenge) = challenge {
            body["challenge"] = challenge.into();
        }
        let _: Status = self.send("POST", "auth/magic-link", &[], Some(&body), false)?;
        Ok(())
    }

    /// Swap a sign-in link's token (or a Google verifier) for an API token
    /// named after this PC.
    pub fn verify(&self, link_token: &str, device_name: &str, verifier: Option<&str>) -> Result<Verified, ServerError> {
        let mut body = serde_json::json!({ "token": link_token, "name": device_name });
        if let Some(verifier) = verifier {
            body["verifier"] = verifier.into();
        }
        self.send("POST", "auth/verify", &[], Some(&body), false)
    }

    /// Ways to sign in besides an emailed link.
    pub fn sign_in_providers(&self) -> Result<SignInProviders, ServerError> {
        self.send("GET", "auth/providers", &[], None::<&()>, false)
    }

    pub fn me(&self) -> Result<Me, ServerError> {
        self.send("GET", "me", &[], None::<&()>, true)
    }

    /// The account's plan; a server without plans has no such page.
    pub fn plan(&self) -> Result<Plan, ServerError> {
        self.send("GET", "billing", &[], None::<&()>, true)
    }

    pub fn plan_link(&self, action: &str) -> Result<String, ServerError> {
        let link: Link = self.send("POST", "billing/open", &[], Some(&serde_json::json!({ "id": action })), true)?;
        Ok(link.url)
    }

    pub fn revoke_token(&self, id: &str) -> Result<(), ServerError> {
        self.send_empty("DELETE", &format!("tokens/{id}"))
    }

    // ---- Teams ----

    pub fn create_team(&self, name: &str) -> Result<Team, ServerError> {
        self.send("POST", "teams", &[], Some(&serde_json::json!({ "name": name })), true)
    }

    pub fn team(&self, id: &str) -> Result<TeamDetail, ServerError> {
        self.send("GET", &format!("teams/{id}"), &[], None::<&()>, true)
    }

    pub fn rename_team(&self, id: &str, name: &str) -> Result<(), ServerError> {
        self.send_ignoring("PATCH", &format!("teams/{id}"), &serde_json::json!({ "name": name }))
    }

    pub fn set_role(&self, role: &str, user_id: &str, team_id: &str) -> Result<(), ServerError> {
        self.send_ignoring("PATCH", &format!("teams/{team_id}/members/{user_id}"), &serde_json::json!({ "role": role }))
    }

    /// Removes someone from a team, or the caller if it's their own id.
    pub fn remove_member(&self, user_id: &str, team_id: &str) -> Result<(), ServerError> {
        self.send_empty("DELETE", &format!("teams/{team_id}/members/{user_id}"))
    }

    pub fn revoke_invite(&self, id: &str, team_id: &str) -> Result<(), ServerError> {
        self.send_empty("DELETE", &format!("teams/{team_id}/invites/{id}"))
    }

    pub fn invite(&self, email: &str, role: &str, team_id: &str) -> Result<Invite, ServerError> {
        self.send("POST", &format!("teams/{team_id}/invites"), &[], Some(&serde_json::json!({ "email": email, "role": role })), true)
    }

    pub fn invites(&self, team_id: &str) -> Result<Vec<Invite>, ServerError> {
        Ok(self.send::<InviteList>("GET", &format!("teams/{team_id}/invites"), &[], None::<&()>, true)?.invites)
    }

    pub fn accept_invite(&self, token: &str) -> Result<AcceptedInvite, ServerError> {
        self.send("POST", &format!("invites/{token}/accept"), &[], Some(&serde_json::json!({})), true)
    }

    // ---- Glossary ----

    /// Terms from every team the user is on.
    pub fn glossary(&self) -> Result<Vec<GlossaryTerm>, ServerError> {
        Ok(self.send::<GlossaryList>("GET", "glossary", &[], None::<&()>, true)?.terms)
    }

    /// One team's terms, with who added each.
    pub fn team_glossary(&self, team_id: &str) -> Result<Vec<GlossaryTerm>, ServerError> {
        Ok(self.send::<GlossaryList>("GET", &format!("teams/{team_id}/glossary"), &[], None::<&()>, true)?.terms)
    }

    pub fn remove_glossary_term(&self, id: &str, team_id: &str) -> Result<(), ServerError> {
        self.send_empty("DELETE", &format!("teams/{team_id}/glossary/{id}"))
    }

    pub fn add_glossary_terms(&self, terms: &[String], team_id: &str) -> Result<(), ServerError> {
        let _: Ignored =
            self.send("POST", &format!("teams/{team_id}/glossary"), &[], Some(&serde_json::json!({ "terms": terms })), true)?;
        Ok(())
    }

    // ---- Snippets ----

    /// Snippets from every team the user is on.
    pub fn team_snippets(&self) -> Result<Vec<TeamSnippet>, ServerError> {
        Ok(self.send::<TeamSnippetList>("GET", "snippets", &[], None::<&()>, true)?.snippets)
    }

    pub fn add_team_snippet(&self, trigger: &str, text: &str, team_id: &str) -> Result<TeamSnippet, ServerError> {
        self.send("POST", &format!("teams/{team_id}/snippets"), &[], Some(&serde_json::json!({ "trigger": trigger, "text": text })), true)
    }

    pub fn update_team_snippet(&self, id: &str, team_id: &str, trigger: &str, text: &str) -> Result<TeamSnippet, ServerError> {
        self.send(
            "PATCH",
            &format!("teams/{team_id}/snippets/{id}"),
            &[],
            Some(&serde_json::json!({ "trigger": trigger, "text": text })),
            true,
        )
    }

    pub fn remove_team_snippet(&self, id: &str, team_id: &str) -> Result<(), ServerError> {
        self.send_empty("DELETE", &format!("teams/{team_id}/snippets/{id}"))
    }

    // ---- Word packs ----

    /// Which word packs are on or off for each platform, as chosen on any device.
    pub fn word_pack_choices(&self) -> Result<Vec<PackChoice>, ServerError> {
        Ok(self.send::<PackChoices>("GET", "word-pack-choices", &[], None::<&()>, true)?.choices)
    }

    /// Send choices the server doesn't have yet. Answers with all of them as they now are.
    pub fn push_word_pack_choices(&self, choices: &[PackChoice]) -> Result<Vec<PackChoice>, ServerError> {
        Ok(self.send::<PackChoices>("POST", "word-pack-choices", &[], Some(&serde_json::json!({ "choices": choices })), true)?.choices)
    }

    // ---- Sync ----

    pub fn pull(&self, cursor: i64, limit: usize) -> Result<Changes, ServerError> {
        self.send("GET", "sync", &[("since", cursor.to_string()), ("limit", limit.to_string())], None::<&()>, true)
    }

    pub fn push(&self, notes: &[NoteUpload], meetings: &[MeetingUpload]) -> Result<Vec<PushResult>, ServerError> {
        Ok(self.send::<PushResponse>("POST", "sync", &[], Some(&PushBatch { notes, meetings }), true)?.results)
    }

    pub fn note(&self, id: &str) -> Result<RemoteNote, ServerError> {
        self.send("GET", &format!("notes/{id}"), &[], None::<&()>, true)
    }

    pub fn meeting(&self, id: &str) -> Result<RemoteMeeting, ServerError> {
        self.send("GET", &format!("meetings/{id}"), &[("include_transcript", "true".into())], None::<&()>, true)
    }

    // ---- Plumbing ----

    fn send<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&impl Serialize>,
        authorized: bool,
    ) -> Result<T, ServerError> {
        let bytes = self.perform(method, path, query, body, authorized)?;
        serde_json::from_slice(&bytes).map_err(|e| {
            log::error!("Server: unexpected answer to {method} /v1/{}: {e}", path.split('/').next().unwrap_or(path));
            ServerError::UnexpectedResponse
        })
    }

    fn send_ignoring(&self, method: &str, path: &str, body: &impl Serialize) -> Result<(), ServerError> {
        self.perform(method, path, &[], Some(body), true).map(|_| ())
    }

    fn send_empty(&self, method: &str, path: &str) -> Result<(), ServerError> {
        self.perform(method, path, &[], None::<&()>, true).map(|_| ())
    }

    fn perform(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&impl Serialize>,
        authorized: bool,
    ) -> Result<Vec<u8>, ServerError> {
        let mut url = format!("{}/v1/{path}", self.base);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&query.iter().map(|(k, v)| format!("{k}={}", percent_encode(v))).collect::<Vec<_>>().join("&"));
        }
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| ServerError::InvalidUrl)?;
        let mut request = self
            .http
            .request(method, &url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, format!("FnSpeak/{} (Windows)", env!("CARGO_PKG_VERSION")));
        if authorized {
            let token = self.token.as_deref().ok_or(ServerError::SignedOut)?;
            request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(body) = body {
            let bytes = serde_json::to_vec(body).map_err(|_| ServerError::UnexpectedResponse)?;
            request = request.header(reqwest::header::CONTENT_TYPE, "application/json").body(bytes);
        }
        let response = request.send().map_err(|e| ServerError::Network(network(e, &self.base)))?;
        let status = response.status().as_u16();
        let bytes = response.bytes().map_err(|e| ServerError::Network(network(e, &self.base)))?.to_vec();
        if !(200..300).contains(&status) {
            return Err(ServerError::from_status(status, &bytes));
        }
        Ok(bytes)
    }
}

fn network(e: reqwest::Error, base: &str) -> Network {
    if e.is_timeout() {
        return Network::Timeout;
    }
    let text = format!("{e:?}").to_lowercase();
    if text.contains("certificate") || text.contains("tls") {
        return Network::Secure;
    }
    if e.is_connect() {
        return Network::Unreachable(super::text::host(base));
    }
    // Without the URL: paths can carry sign-in and invite tokens.
    Network::Other(e.without_url().to_string())
}
