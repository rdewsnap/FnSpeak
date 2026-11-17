// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Account tab, after AccountTab.swift, SyncSettingsSection.swift and
//! TeamsSection.swift, and the window's side of AccountController: signing
//! in, the plan, sync, and teams with their members, invites and glossary.
//! Requests run on threads of their own and come back here.
//!
//! The tray syncs; the window asks it to (`Request::SyncNow`) when
//! something here changes what a sync would pull, as the Mac's
//! `accountChanged` notification does.

use super::kit::{self, Kind, Size};
use super::theme::{fonts, icon, p};
use super::{data, App, Tab};
use crate::account::client::Client;
use crate::account::session::{self, SignedIn};
use crate::account::shapes::{GlossaryTerm, Invite, Me, Member, Plan, Team, TeamDetail};
use crate::account::text::{self, ServerError};
use crate::config::CLOUD_URL;
use crate::ipc;
use crate::request::Request;
use crate::sync::state::SyncState;
use eframe::egui::{self, Align, Layout, RichText};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    SignedOut,
    /// A sign-in link is on its way to this address.
    WaitingForLink(String),
}

/// What a request brings back.
enum Update {
    Me(Me),
    Plan(Option<Plan>),
    Team {
        id: String,
        detail: TeamDetail,
        invites: Option<Vec<Invite>>,
        glossary: Vec<GlossaryTerm>,
    },
    Providers(bool),
    Phase(Phase),
    SignedIn(Box<SignedIn>),
    Notice(String),
    /// Tell the tray to sync: what the account pulls changed.
    SyncNow,
    /// Open a page of the plan's in the browser.
    OpenUrl(String),
}

type Work = Box<dyn FnOnce(&Client) -> Result<Vec<Update>, ServerError> + Send>;

struct Job {
    rx: Receiver<Result<Vec<Update>, ServerError>>,
    quiet: bool,
}

/// Someone about to be removed, or the signed-in person about to leave.
struct Pending {
    member: Member,
    team: Team,
}

#[derive(Default)]
pub struct Model {
    phase: Phase,
    pub me: Option<Me>,
    plan: Option<Plan>,
    team_details: HashMap<String, TeamDetail>,
    pending_invites: HashMap<String, Vec<Invite>>,
    team_glossaries: HashMap<String, Vec<GlossaryTerm>>,
    offers_google: bool,
    busy: bool,
    error: Option<String>,
    notice: Option<String>,
    jobs: Vec<Job>,
    /// The account the model was loaded for, to notice a sign-in or out
    /// made by the tray.
    loaded_for: Option<String>,
    providers_for: Option<String>,
    last_note: u64,
    /// The share menus' view of sync-state.json, read every few seconds.
    pub sync_state: Option<SyncState>,
    sync_state_read: Option<Instant>,
    focused: bool,
    // Fields.
    email: String,
    pasted: String,
    own_server: Option<bool>,
    server_field: String,
    new_team: String,
    invite_link: String,
    invite_email: HashMap<String, String>,
    invite_role: HashMap<String, String>,
    open: HashSet<String>,
    rename: HashMap<String, String>,
    new_terms: HashMap<String, String>,
    leaving: Option<Pending>,
}

impl Model {
    /// Teams other than the personal one.
    pub fn shared_teams(&self) -> Vec<Team> {
        self.me.as_ref().map(Me::shared_teams).unwrap_or_default()
    }

    pub fn my_id(&self) -> Option<&str> {
        self.me.as_ref().map(|m| m.user.id.as_str())
    }
}

pub fn is_signed_in(app: &App) -> bool {
    !app.settings.account_user_id.is_empty()
}

/// Run `work` against the server off the window's thread (AccountController.run).
fn run(app: &mut App, quiet: bool, work: impl FnOnce(&Client) -> Result<Vec<Update>, ServerError> + Send + 'static) {
    let Some(client) = session::client(&app.settings) else {
        app.account.error = Some(ServerError::InvalidUrl.to_string());
        return;
    };
    if !quiet {
        app.account.busy = true;
        app.account.error = None;
        app.account.notice = None;
    }
    let (tx, rx) = channel();
    let work: Work = Box::new(work);
    std::thread::spawn(move || {
        let _ = tx.send(work(&client));
    });
    app.account.jobs.push(Job { rx, quiet });
}

/// Every frame: collect finished requests, follow sign-ins and outs the
/// tray made, keep the account loaded for the share menus, and collect a
/// Google sign-in when the window comes back to the front.
pub fn tick(app: &mut App, ctx: &egui::Context) {
    let mut finished = Vec::new();
    app.account.jobs.retain(|job| match job.rx.try_recv() {
        Ok(result) => {
            finished.push((result, job.quiet));
            false
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => true,
        Err(_) => false,
    });
    for (result, quiet) in finished {
        if !quiet {
            app.account.busy = app.account.jobs.iter().any(|j| !j.quiet);
        }
        match result {
            Ok(updates) => {
                for update in updates {
                    apply(app, update);
                }
            }
            Err(ServerError::SignedOut) if is_signed_in(app) => token_rejected(app),
            Err(e) => {
                if !quiet || app.account.error.is_none() {
                    app.account.error = Some(e.to_string());
                }
                log::error!("Account: {e}");
            }
        }
    }
    if !app.account.jobs.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    // A sign-in the tray finished from a link, or its sign-out.
    let account = Some(app.settings.account_user_id.clone()).filter(|a| !a.is_empty());
    if account != app.account.loaded_for {
        app.account.loaded_for = account.clone();
        app.account.me = None;
        app.account.plan = None;
        app.account.team_details.clear();
        app.account.pending_invites.clear();
        app.account.team_glossaries.clear();
        app.account.sync_state = None;
        app.account.sync_state_read = None;
        if account.is_some() {
            app.account.phase = Phase::SignedOut;
            refresh(app);
        }
    }
    if let Some(note) = app.status.as_ref().and_then(|s| s.account_note.clone()) {
        if note.seq != app.account.last_note {
            // The first look only learns where the count is.
            if app.account.last_note != 0 {
                if note.error {
                    app.account.error = Some(note.text);
                    app.account.notice = None;
                } else {
                    app.account.notice = Some(note.text);
                    app.account.error = None;
                    app.account.phase = Phase::SignedOut;
                }
            }
            app.account.last_note = note.seq;
        }
    } else if app.account.last_note == 0 {
        app.account.last_note = u64::MAX;
    }
    if is_signed_in(app) && app.account.sync_state_read.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
        app.account.sync_state = crate::sync::runner::load_state(&app.settings);
        app.account.sync_state_read = Some(Instant::now());
    }
    let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
    if focused && !app.account.focused {
        // Coming back from the browser: a Google sign-in may be done, or a plan changed.
        if is_signed_in(app) {
            if app.settings_open && app.settings_page == Tab::Account {
                refresh(app);
            }
        } else if session::google_pending() {
            finish_google(app);
        }
    }
    app.account.focused = focused;
}

fn apply(app: &mut App, update: Update) {
    let model = &mut app.account;
    match update {
        Update::Me(me) => model.me = Some(me),
        Update::Plan(plan) => model.plan = plan,
        Update::Team { id, detail, invites, glossary } => {
            if let Some(invites) = invites {
                model.pending_invites.insert(id.clone(), invites);
            }
            model.team_details.insert(id.clone(), detail);
            model.team_glossaries.insert(id, glossary);
        }
        Update::Providers(google) => model.offers_google = google,
        Update::Phase(phase) => model.phase = phase,
        Update::Notice(text) => model.notice = Some(text),
        Update::SyncNow => {
            ipc::send_request(&Request::SyncNow);
        }
        Update::OpenUrl(url) => data::open_url(&url),
        Update::SignedIn(signed_in) => did_sign_in(app, *signed_in),
    }
}

fn did_sign_in(app: &mut App, signed_in: SignedIn) {
    if let Err(e) = session::store(&mut app.settings, &signed_in) {
        app.account.error = Some(e);
        return;
    }
    // Saved now, so the tray rebuilds cleanup with the token and syncs.
    app.commit();
    app.account.loaded_for = Some(app.settings.account_user_id.clone());
    app.account.me = Some(signed_in.me.clone());
    app.account.phase = Phase::SignedOut;
    refresh(app);
    app.account.notice = Some(format!("Signed in as {}.", signed_in.me.user.email));
}

/// The server says the token is no longer good.
fn token_rejected(app: &mut App) {
    log::info!("Server rejected the account token; signing out");
    sign_out(app);
    app.account.error = Some(ServerError::SignedOut.to_string());
}

// ---- Signing in ----

fn request_link(app: &mut App, email: String) {
    let email = email.trim().to_string();
    if !email.contains('@') {
        app.account.error = Some("Enter your email address.".into());
        return;
    }
    let settings = app.settings.clone();
    run(app, false, move |_| {
        session::request_link(&settings, &email).map_err(|e| ServerError::Rejected { status: 0, message: e })?;
        Ok(vec![
            Update::Phase(Phase::WaitingForLink(email)),
            Update::Notice("Check your email and click the link. It signs you in here.".into()),
        ])
    });
}

fn complete_sign_in(app: &mut App, pasted: String) {
    if text::token("fst_", &pasted).is_none() && text::token("fsl_", &pasted).is_none() {
        app.account.error = Some("Paste the whole sign-in link from the email.".into());
        return;
    }
    let settings = app.settings.clone();
    run(app, false, move |_| Ok(vec![Update::SignedIn(Box::new(session::complete(&settings, &pasted)?))]));
}

fn sign_in_with_google(app: &mut App) {
    match session::google_start(&app.settings) {
        Ok(url) => {
            app.account.error = None;
            app.account.notice = Some("Finish signing in with Google in your browser, then come back here.".into());
            data::open_url(&url);
        }
        Err(e) => app.account.error = Some(e),
    }
}

fn finish_google(app: &mut App) {
    let settings = app.settings.clone();
    run(app, true, move |_| match session::google_finish(&settings) {
        Ok(Some(signed_in)) => Ok(vec![Update::SignedIn(Box::new(signed_in))]),
        Ok(None) => Ok(vec![]),
        Err(e) => {
            log::error!("Google sign-in: {e}");
            Ok(vec![])
        }
    });
}

fn cancel_sign_in(app: &mut App) {
    session::cancel();
    app.account.phase = Phase::SignedOut;
    app.account.notice = None;
    app.account.error = None;
}

fn check_providers(app: &mut App) {
    if is_signed_in(app) {
        return;
    }
    app.account.providers_for = Some(app.settings.server_url.clone());
    run(app, true, |client| Ok(vec![Update::Providers(client.sign_in_providers().map(|p| p.google.unwrap_or(false)).unwrap_or(false))]));
}

pub fn sign_out(app: &mut App) {
    session::sign_out(&mut app.settings);
    let model = &mut app.account;
    model.me = None;
    model.plan = None;
    model.team_details.clear();
    model.pending_invites.clear();
    model.team_glossaries.clear();
    model.phase = Phase::SignedOut;
    model.notice = None;
    model.error = None;
    model.loaded_for = None;
    model.sync_state = None;
    // The tray hears of it from settings, drops the team's terms and
    // snippets and rebuilds cleanup.
    app.commit();
}

/// Point the app at another server. Signs out of the current one.
fn use_server(app: &mut App, typed: &str) {
    let Some(url) = text::normalize(typed) else {
        app.account.error = Some(ServerError::InvalidUrl.to_string());
        return;
    };
    if is_signed_in(app) {
        sign_out(app);
    }
    app.settings.server_url = url;
    app.commit();
    app.account.phase = Phase::SignedOut;
    app.account.error = None;
    app.account.notice = None;
    session::cancel();
    check_providers(app);
}

// ---- Account details ----

fn load_team(client: &Client, id: &str) -> Result<Update, ServerError> {
    let detail = client.team(id)?;
    let invites = if detail.role == "owner" || detail.role == "admin" { Some(client.invites(id)?) } else { None };
    let glossary = client.team_glossary(id)?;
    Ok(Update::Team { id: id.to_string(), detail, invites, glossary })
}

pub fn refresh(app: &mut App) {
    if !is_signed_in(app) {
        return;
    }
    run(app, true, |client| {
        let me = client.me()?;
        let plan = client.plan().ok();
        let mut updates = vec![Update::Plan(plan)];
        // Every member can see who is on a team and what it shares.
        for team in me.shared_teams() {
            updates.push(load_team(client, &team.id)?);
        }
        updates.insert(0, Update::Me(me));
        Ok(updates)
    });
}

fn open_plan_action(app: &mut App, id: String) {
    run(app, false, move |client| {
        let url = client.plan_link(&id)?;
        // A web page and nothing else: never a file or another app's link.
        let local =
            ["http://localhost", "http://127.0.0.1"].iter().any(|p| url.starts_with(&format!("{p}/")) || url.starts_with(&format!("{p}:")));
        if !url.starts_with("https://") && !local {
            return Err(ServerError::UnexpectedResponse);
        }
        Ok(vec![Update::OpenUrl(url), Update::Notice("Finish in your browser. This page updates when you come back.".into())])
    });
}

// ---- Teams (AccountController+Teams.swift) ----

fn create_team(app: &mut App, name: String) {
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    run(app, false, move |client| {
        let team = client.create_team(&name)?;
        let me = client.me()?;
        let loaded = load_team(client, &team.id)?;
        Ok(vec![Update::Me(me), loaded, Update::Notice(format!("Created {}.", team.name))])
    });
}

fn invite(app: &mut App, email: String, role: String, team: Team) {
    let email = email.trim().to_string();
    if !email.contains('@') {
        app.account.error = Some("Enter their email address.".into());
        return;
    }
    run(app, false, move |client| {
        client.invite(&email, &role, &team.id)?;
        Ok(vec![load_team(client, &team.id)?, Update::Notice(format!("Invited {email} to {}.", team.name))])
    });
}

/// Accept an invite from the link in the email, or the token from it.
fn accept_invite(app: &mut App, pasted: String) {
    let Some(token) = text::token("fsi_", &pasted) else {
        app.account.error = Some("Paste the invite link from the email.".into());
        return;
    };
    run(app, false, move |client| {
        let accepted = client.accept_invite(&token)?;
        let me = client.me()?;
        let notice = if accepted.joined {
            format!("You joined {}.", accepted.team.name)
        } else {
            format!("You're already on {}.", accepted.team.name)
        };
        let mut updates = vec![Update::Me(me)];
        if let Ok(team) = load_team(client, &accepted.team.id) {
            updates.push(team);
        }
        // Pull what the team shares, and its glossary.
        updates.extend([Update::Notice(notice), Update::SyncNow]);
        Ok(updates)
    });
}

fn rename_team(app: &mut App, team: Team, name: String) {
    let name = name.trim().to_string();
    if name.is_empty() || name == team.name {
        return;
    }
    run(app, false, move |client| {
        client.rename_team(&team.id, &name)?;
        let me = client.me()?;
        Ok(vec![Update::Me(me), load_team(client, &team.id)?, Update::Notice(format!("Renamed to {name}."))])
    });
}

fn set_role(app: &mut App, role: String, member: Member, team: Team) {
    run(app, false, move |client| {
        let result = client.set_role(&role, &member.user_id, &team.id);
        // Reload either way, so a refused change shows the role it still is.
        let reloaded = load_team(client, &team.id);
        result?;
        let what = if role == "admin" { "an admin".to_string() } else { format!("a {role}") };
        let mut updates = vec![Update::Notice(format!("{} is now {what} of {}.", member.email, team.name))];
        if let Ok(update) = reloaded {
            updates.insert(0, update);
        }
        Ok(updates)
    });
}

fn remove_member(app: &mut App, member: Member, team: Team) {
    let leaving = Some(member.user_id.as_str()) == app.account.my_id();
    run(app, false, move |client| {
        client.remove_member(&member.user_id, &team.id)?;
        let me = client.me()?;
        if leaving {
            // Stop using what the team shared.
            Ok(vec![Update::Me(me), Update::Notice(format!("You left {}.", team.name)), Update::SyncNow])
        } else {
            Ok(vec![Update::Me(me), load_team(client, &team.id)?, Update::Notice(format!("Removed {} from {}.", member.email, team.name))])
        }
    });
}

fn revoke_invite(app: &mut App, invite: Invite, team: Team) {
    run(app, false, move |client| {
        client.revoke_invite(&invite.id, &team.id)?;
        Ok(vec![load_team(client, &team.id)?, Update::Notice(format!("Withdrew the invite to {}.", invite.email))])
    });
}

/// Add terms typed into a team's panel, separated by commas or new lines.
fn add_terms(app: &mut App, typed: String, team: Team) {
    let terms: Vec<String> = typed.split([',', '\n', '\r']).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
    if terms.is_empty() {
        return;
    }
    run(app, false, move |client| {
        client.add_glossary_terms(&terms, &team.id)?;
        let notice = if terms.len() == 1 {
            format!("Added {} to {}'s glossary.", terms[0], team.name)
        } else {
            format!("Added {} terms to {}'s glossary.", terms.len(), team.name)
        };
        Ok(vec![load_team(client, &team.id)?, Update::Notice(notice), Update::SyncNow])
    });
}

fn remove_term(app: &mut App, term: GlossaryTerm, team: Team) {
    run(app, false, move |client| {
        client.remove_glossary_term(&term.id, &team.id)?;
        Ok(vec![
            load_team(client, &team.id)?,
            Update::Notice(format!("Removed {} from {}'s glossary.", term.term, team.name)),
            Update::SyncNow,
        ])
    });
}

/// From Vocabulary: one of your own terms, into a team's glossary.
pub fn add_term(app: &mut App, term: String, team: Team) {
    run(app, false, move |client| {
        client.add_glossary_terms(std::slice::from_ref(&term), &team.id)?;
        let mut updates = vec![Update::Notice(format!("Added {term} to {}'s glossary.", team.name)), Update::SyncNow];
        if let Ok(update) = load_team(client, &team.id) {
            updates.insert(0, update);
        }
        Ok(updates)
    });
}

/// Post a personal snippet to a team. The personal copy stays.
pub fn share_snippet(app: &mut App, trigger: String, snippet_text: String, team: Team) {
    run(app, false, move |client| {
        client.add_team_snippet(&trigger, &snippet_text, &team.id)?;
        Ok(vec![Update::Notice(format!("Shared \"{trigger}\" with {}.", team.name)), Update::SyncNow])
    });
}

/// Edit a team snippet. Its author and the team's admins can.
pub fn update_team_snippet(app: &mut App, id: String, team_id: String, trigger: String, snippet_text: String) {
    run(app, false, move |client| {
        client.update_team_snippet(&id, &team_id, &trigger, &snippet_text)?;
        Ok(vec![Update::Notice(format!("Updated \"{trigger}\".")), Update::SyncNow])
    });
}

pub fn remove_team_snippet(app: &mut App, id: String, team_id: String, trigger: String, team_name: Option<String>) {
    run(app, false, move |client| {
        client.remove_team_snippet(&id, &team_id)?;
        Ok(vec![Update::Notice(format!("Removed \"{trigger}\" from {}.", team_name.unwrap_or_else(|| "the team".into()))), Update::SyncNow])
    });
}

/// What the last account request said, for pages other than this one.
pub fn message(app: &App) -> Option<(String, bool)> {
    app.account.error.clone().map(|e| (e, true)).or_else(|| app.account.notice.clone().map(|n| (n, false)))
}

// ---- Drawing ----

fn small(ui: &mut egui::Ui, label: &str) -> bool {
    kit::button_kind(ui, label, Kind::Secondary, Size::Small, true).clicked()
}

fn small_enabled(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    kit::button_kind(ui, label, Kind::Secondary, Size::Small, enabled).clicked()
}

fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(fonts::support()).color(p().text_soft));
}

fn capitalized(role: &str) -> String {
    let mut chars = role.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

pub fn tab(app: &mut App, ui: &mut egui::Ui) {
    if app.account.own_server.is_none() {
        let cloud = text::uses_cloud(&app.settings.server_url);
        app.account.own_server = Some(!cloud);
        app.account.server_field = if cloud { String::new() } else { app.settings.server_url.clone() };
        app.account.email = app.settings.account_email.clone();
        refresh(app);
    }
    if !is_signed_in(app) && app.account.providers_for.as_deref() != Some(app.settings.server_url.as_str()) {
        check_providers(app);
    }
    let busy = app.account.busy;
    kit::form(ui, |ui| {
        ui.add_enabled_ui(!busy, |ui| {
            ui.spacing_mut().item_spacing.y = super::theme::space::XL;
            intro(app, ui);
            if is_signed_in(app) {
                signed_in(app, ui);
                plan(app, ui);
                sync(app, ui);
                teams(app, ui);
            } else {
                sign_in(app, ui);
            }
            if let Some(error) = app.account.error.clone() {
                kit::section(ui, None, |rows| {
                    rows.row(|ui| {
                        ui.horizontal(|ui| {
                            kit::glyph(ui, icon::WARNING, 12.0, p().warning);
                            kit::colored_note(ui, &error, p().warning);
                        });
                    })
                });
            } else if let Some(notice) = app.account.notice.clone() {
                kit::section(ui, None, |rows| {
                    rows.row(|ui| {
                        ui.horizontal(|ui| {
                            kit::glyph(ui, icon::CHECK_CIRCLE, 12.0, p().text_soft);
                            kit::note(ui, &notice);
                        });
                    })
                });
            }
            privacy(ui);
            self_hosted(app, ui);
        });
    });
}

fn intro(app: &App, ui: &mut egui::Ui) {
    kit::section(ui, None, |rows| {
        rows.row(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            kit::body(ui, "An account adds sync between your PCs, teams with a shared glossary, and hosted cleanup and meeting summaries for when you'd rather not run the model here.");
            if !text::uses_cloud(&app.settings.server_url) {
                kit::note(ui, &format!("Using your own server at {}.", app.settings.server_url));
            }
        });
    });
}

/// Out of the way at the bottom: almost nobody runs their own server, and
/// nobody should have to decide about it before signing in.
fn self_hosted(app: &mut App, ui: &mut egui::Ui) {
    kit::section(ui, None, |rows| {
        rows.row(|ui| {
            let open = app.account.own_server.unwrap_or(false);
            let shown = egui::CollapsingHeader::new(RichText::new("Use a self-hosted server").font(fonts::body()))
                .id_salt("self-hosted")
                .open(Some(open))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.horizontal(|ui| {
                        let response = kit::field(ui, &mut app.account.server_field, "https://fnspeak.example.com", 360.0);
                        let typed = text::normalize(&app.account.server_field);
                        let usable = typed.is_some() && typed != text::normalize(&app.settings.server_url);
                        let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (kit::button_kind(ui, "Use", Kind::Secondary, Size::Regular, usable).clicked() || (submitted && usable))
                            && usable
                        {
                            let field = app.account.server_field.clone();
                            use_server(app, &field);
                            if let Some(url) = text::normalize(&field) {
                                app.account.server_field = url;
                            }
                        }
                    });
                    kit::note(
                        ui,
                        "For people who run their own copy of fnspeak-server, for example with Docker. Changing the server signs you out.",
                    );
                    if !text::uses_cloud(&app.settings.server_url) && kit::button(ui, "Go back to FnSpeak Cloud").clicked() {
                        use_server(app, CLOUD_URL);
                        app.account.server_field.clear();
                        app.account.own_server = Some(false);
                    }
                });
            if shown.header_response.clicked() {
                app.account.own_server = Some(!open);
            }
        });
    });
}

fn sign_in(app: &mut App, ui: &mut egui::Ui) {
    kit::section(ui, Some("Sign in"), |rows| match app.account.phase.clone() {
        Phase::WaitingForLink(address) => {
            rows.row(|ui| kit::body(ui, &format!("We sent a link to {address}. Click it on this PC and you're signed in here. If the email is on another device, copy the link and paste it below.")));
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    let response = kit::field(ui, &mut app.account.pasted, "Sign-in link or token", 380.0);
                    let ready = !app.account.pasted.trim().is_empty();
                    let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (kit::button_kind(ui, "Sign in", Kind::Secondary, Size::Regular, ready).clicked() || submitted) && ready {
                        let pasted = std::mem::take(&mut app.account.pasted);
                        complete_sign_in(app, pasted);
                    }
                });
            });
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if kit::button(ui, "Send another link").clicked() {
                        request_link(app, address.clone());
                    }
                    if kit::button(ui, "Use a different email").clicked() {
                        cancel_sign_in(app);
                    }
                });
            });
        }
        Phase::SignedOut => {
            if app.account.offers_google {
                rows.row(|ui| {
                    if kit::primary(ui, "Continue with Google").clicked() {
                        sign_in_with_google(app);
                    }
                });
                rows.note("Or use your email:");
            }
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    let response = kit::field(ui, &mut app.account.email, "you@example.com", 300.0);
                    let ready = app.account.email.contains('@');
                    let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (kit::button_kind(ui, "Email me a sign-in link", Kind::Secondary, Size::Regular, ready).clicked() || submitted)
                        && ready
                    {
                        let email = app.account.email.clone();
                        request_link(app, email);
                    }
                });
            });
            rows.note("No password: you get a link that works once, for 15 minutes.");
            if app.account.busy {
                rows.row(|ui| {
                    ui.spinner();
                });
            }
        }
    });
}

fn signed_in(app: &mut App, ui: &mut egui::Ui) {
    let email = app.account.me.as_ref().map(|m| m.user.email.clone()).unwrap_or_else(|| app.settings.account_email.clone());
    kit::section(ui, Some("Signed in"), |rows| {
        rows.value("Email", if email.is_empty() { "—" } else { &email });
        if !text::uses_cloud(&app.settings.server_url) {
            rows.value("Server", &app.settings.server_url.clone());
        }
        rows.row(|ui| {
            ui.horizontal(|ui| {
                if kit::button(ui, "Refresh").clicked() {
                    refresh(app);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::button_kind(ui, "Sign out", Kind::Destructive, Size::Regular, true).clicked() {
                        sign_out(app);
                    }
                });
            });
        });
    });
}

/// Shown only when the server describes a plan. Its words and buttons come from the server.
fn plan(app: &mut App, ui: &mut egui::Ui) {
    let Some(plan) = app.account.plan.clone() else { return };
    let Some(summary) = plan.summary.clone() else { return };
    kit::section(ui, Some("Plan"), |rows| {
        rows.row(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            kit::body(ui, &summary);
            if let Some(detail) = &plan.detail {
                kit::note(ui, detail);
            }
        });
        for action in plan.actions.clone().unwrap_or_default() {
            rows.row(|ui| {
                if kit::button(ui, &action.title).clicked() {
                    open_plan_action(app, action.id.clone());
                }
            });
        }
    });
}

/// SyncSettingsSection.swift.
fn sync(app: &mut App, ui: &mut egui::Ui) {
    let status = app.status.as_ref().map(|s| s.sync.clone()).unwrap_or_default();
    kit::section(ui, Some("Sync"), |rows| {
        let mut on = app.settings.sync_enabled;
        if rows.toggle("Sync notes and meetings", &mut on) {
            app.settings.sync_enabled = on;
            // The tray syncs when it reads the change.
        }
        rows.note("Keeps notes and meeting transcripts the same on every PC signed in to this account, and makes them searchable from AI assistants connected to the server. Notes and meetings stay private unless you share one with a team.");
        if !app.settings.sync_enabled {
            return;
        }
        if let Some(note) = status.plan_note.clone() {
            // Not on the plan: say so plainly, with the way to get it.
            let action = app.account.plan.as_ref().and_then(|p| p.actions.clone()).and_then(|a| a.into_iter().find(|a| a.id != "manage"));
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    kit::glyph(ui, icon::LOCK, 12.0, p().text_soft);
                    kit::note(ui, &note);
                    if let Some(action) = action {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button(ui, &action.title).clicked() {
                                open_plan_action(app, action.id.clone());
                            }
                        });
                    }
                });
            });
        } else {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if let Some(error) = &status.last_error {
                        kit::glyph(ui, icon::WARNING, 12.0, p().warning);
                        kit::colored_note(ui, error, p().warning);
                    } else if status.syncing {
                        kit::note(ui, "Syncing…");
                    } else if let Some(last) = status.last_synced {
                        kit::glyph(ui, icon::CHECK_CIRCLE, 12.0, p().text_soft);
                        kit::note(ui, &format!("Synced {}", relative(last)));
                    } else {
                        kit::note(ui, "Not synced yet");
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::button_kind(ui, "Sync now", Kind::Secondary, Size::Regular, !status.syncing).clicked() {
                            ipc::send_request(&Request::SyncNow);
                        }
                        if status.syncing {
                            ui.spinner();
                        }
                    });
                });
            });
        }
    });
}

/// "just now", "5 min. ago", as RelativeDateTimeFormatter's short style.
fn relative(when: i64) -> String {
    let ago = (data::now() - when).max(0);
    match ago {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min. ago", ago / 60),
        3600..=86_399 => format!("{} hr. ago", ago / 3600),
        _ => format!("{} days ago", ago / 86_400),
    }
}

/// TeamsSection.swift.
fn teams(app: &mut App, ui: &mut egui::Ui) {
    let teams = app.account.shared_teams();
    let my_id = app.account.my_id().map(str::to_string);
    let my_email = app.account.me.as_ref().map(|m| m.user.email.clone());
    kit::section(ui, Some("Teams"), |rows| {
        if teams.is_empty() {
            rows.note("You're not on a team yet. Create one and invite people, or accept an invite someone sent you.");
        }
        for team in &teams {
            let open = app.account.open.contains(&team.id);
            let clicked = rows.row(|ui| {
                let response = ui
                    .horizontal(|ui| {
                        kit::glyph(ui, if open { icon::CHEVRON } else { icon::CHEVRON_RIGHT }, 10.0, p().text_soft);
                        kit::body(ui, &team.name);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| caption(ui, &capitalized(&team.role)));
                    })
                    .response;
                ui.interact(response.rect, ui.make_persistent_id(("team", &team.id)), egui::Sense::click()).clicked()
            });
            if clicked {
                if open {
                    app.account.open.remove(&team.id);
                } else {
                    app.account.open.insert(team.id.clone());
                }
            }
            if open {
                team_detail(app, rows, team, my_id.as_deref(), my_email.as_deref());
            }
        }
        rows.row(|ui| {
            ui.horizontal(|ui| {
                let response = kit::field(ui, &mut app.account.new_team, "New team name", 300.0);
                let ready = !app.account.new_team.trim().is_empty();
                let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (kit::button_kind(ui, "Create team", Kind::Secondary, Size::Regular, ready).clicked() || submitted) && ready {
                    let name = std::mem::take(&mut app.account.new_team);
                    create_team(app, name);
                }
            });
        });
        rows.row(|ui| {
            ui.horizontal(|ui| {
                let response = kit::field(ui, &mut app.account.invite_link, "https://…/v1/invites/fsi_…", 300.0);
                let ready = !app.account.invite_link.trim().is_empty();
                let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (kit::button_kind(ui, "Accept invite", Kind::Secondary, Size::Regular, ready).clicked() || submitted) && ready {
                    let link = std::mem::take(&mut app.account.invite_link);
                    accept_invite(app, link);
                }
            });
        });
        let mut glossary = app.settings.sync_glossary;
        if rows.toggle("Add my teams' glossaries to Vocabulary", &mut glossary) {
            app.settings.sync_glossary = glossary;
        }
        let mut snippets = app.settings.sync_team_snippets;
        if rows.toggle("Use my teams' snippets", &mut snippets) {
            app.settings.sync_team_snippets = snippets;
        }
        rows.note("Names and jargon your teammates add are spelled the team's way in your dictations. Add terms in a team's panel above, or one of your own from its menu in Vocabulary. Snippets your teammates share expand in your dictations too, and are managed in Snippets.");
    });
}

fn team_detail(app: &mut App, rows: &mut kit::Rows, team: &Team, my_id: Option<&str>, my_email: Option<&str>) {
    let indent = 18.0;
    if team.can_manage() {
        rows.row(|ui| {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                let field = app.account.rename.entry(team.id.clone()).or_insert_with(|| team.name.clone());
                let response = kit::field(ui, field, "Team name", 260.0);
                let name = field.trim().to_string();
                let ready = !name.is_empty() && name != team.name;
                let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (small_enabled(ui, "Rename", ready) || submitted) && ready {
                    rename_team(app, team.clone(), name);
                }
            });
        });
    }
    if let Some(detail) = app.account.team_details.get(&team.id).cloned() {
        for member in &detail.members {
            let is_me = Some(member.user_id.as_str()) == my_id;
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    kit::body(ui, &member.email);
                    if is_me {
                        caption(ui, "you");
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let confirming =
                            app.account.leaving.as_ref().is_some_and(|l| l.member.user_id == member.user_id && l.team.id == team.id);
                        if is_me {
                            // The last owner can't leave; the server says so if they try.
                            if !confirming && kit::button_kind(ui, "Leave", Kind::Destructive, Size::Small, true).clicked() {
                                app.account.leaving = Some(Pending { member: member.clone(), team: team.clone() });
                            }
                        } else if (team.role == "owner" || (team.role == "admin" && member.role == "member"))
                            && !confirming
                            && kit::button_kind(ui, "Remove", Kind::Destructive, Size::Small, true).clicked()
                        {
                            app.account.leaving = Some(Pending { member: member.clone(), team: team.clone() });
                        }
                        if team.role == "owner" && !is_me {
                            let mut role = member.role.clone();
                            let options = kit::options(&[("owner", "Owner"), ("admin", "Admin"), ("member", "Member")]);
                            if kit::picker(ui, ("role", &team.id, &member.user_id), &mut role, &options, 110.0) {
                                set_role(app, role, member.clone(), team.clone());
                            }
                        } else {
                            caption(ui, &capitalized(&member.role));
                        }
                    });
                });
            });
            let confirming = app.account.leaving.as_ref().is_some_and(|l| l.member.user_id == member.user_id && l.team.id == team.id);
            if confirming {
                rows.row(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(indent);
                        let (question, why, verb) = if is_me {
                            (
                                format!("Leave {}?", team.name),
                                "You'll stop getting this team's glossary and snippets. Someone on the team can invite you back.",
                                "Leave",
                            )
                        } else {
                            (
                                format!("Remove {} from {}?", member.email, team.name),
                                "They'll stop getting this team's glossary and snippets. You can invite them back.",
                                "Remove",
                            )
                        };
                        kit::medium(ui, &question);
                        kit::note(ui, why);
                        if kit::button_kind(ui, verb, Kind::Destructive, Size::Small, true).clicked() {
                            if let Some(pending) = app.account.leaving.take() {
                                remove_member(app, pending.member, pending.team);
                            }
                        }
                        if small(ui, "Cancel") {
                            app.account.leaving = None;
                        }
                    });
                });
            }
        }
        for invite in app.account.pending_invites.get(&team.id).cloned().unwrap_or_default() {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.label(RichText::new(&invite.email).font(fonts::body()).color(p().text_soft));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small(ui, "Withdraw") {
                            revoke_invite(app, invite.clone(), team.clone());
                        }
                        caption(ui, &format!("Invited as {}", invite.role));
                    });
                });
            });
        }
    }
    if team.can_manage() {
        rows.row(|ui| {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                let email = app.account.invite_email.entry(team.id.clone()).or_default();
                kit::field(ui, email, "teammate@example.com", 240.0);
                let ready = email.contains('@');
                let role = app.account.invite_role.entry(team.id.clone()).or_insert_with(|| "member".into());
                kit::picker(ui, ("invite-role", &team.id), role, &kit::options(&[("member", "Member"), ("admin", "Admin")]), 110.0);
                if small_enabled(ui, "Invite", ready) {
                    let email = app.account.invite_email.insert(team.id.clone(), String::new()).unwrap_or_default();
                    let role = app.account.invite_role.get(&team.id).cloned().unwrap_or_else(|| "member".into());
                    invite(app, email, role, team.clone());
                }
            });
        });
        rows.row(|ui| {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                kit::note(ui, "They get an email with a link to join. Members can read what's shared with the team and add to its glossary; admins can also invite.");
            });
        });
    } else {
        rows.row(|ui| {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                kit::note(ui, "Owners and admins manage who's on this team.");
            });
        });
    }

    // The team's shared glossary: admins can remove any term; anyone their own.
    let terms = app.account.team_glossaries.get(&team.id).cloned().unwrap_or_default();
    rows.row(|ui| {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            kit::medium(ui, "Glossary");
        });
    });
    if terms.is_empty() {
        rows.row(|ui| {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                kit::note(ui, "No shared terms yet.");
            });
        });
    }
    for term in terms {
        rows.row(|ui| {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                kit::body(ui, &term.term);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if (team.can_manage() || term.added_by.as_deref() == my_email) && small(ui, "Remove") {
                        remove_term(app, term.clone(), team.clone());
                    }
                    if let Some(by) = &term.added_by {
                        caption(ui, by);
                    }
                });
            });
        });
    }
    rows.row(|ui| {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            let field = app.account.new_terms.entry(team.id.clone()).or_default();
            let response = kit::field(ui, field, "Separate several with commas", 300.0);
            let ready = !field.trim().is_empty();
            let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (small_enabled(ui, "Add", ready) || submitted) && ready {
                let typed = app.account.new_terms.insert(team.id.clone(), String::new()).unwrap_or_default();
                add_terms(app, typed, team.clone());
            }
        });
    });
}

fn privacy(ui: &mut egui::Ui) {
    kit::section(ui, Some("What is sent"), |rows| {
        rows.row(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for line in [
                "Signed out, nothing is sent and FnSpeak works entirely on this PC.",
                "Signed in, the server gets your email address and, when you use them:",
                "• Audio, never. Speech is always transcribed on this PC.",
                "• Notes and meetings (titles, text, summaries, action items and transcript text) only while Sync is on. They're private to you unless you share one with a team.",
                "• Shared items are readable by every member of that team. Only you can change or delete them.",
                "• Your teams' glossaries are downloaded into your vocabulary. Nothing from your own vocabulary is uploaded unless you add it to a team's glossary.",
                "• Dictation text is sent for cleanup only when Cleanup uses FnSpeak Cloud, and meeting transcripts for summaries. The server stores token counts, not the text.",
            ] {
                kit::note(ui, line);
            }
        });
    });
}

// ---- Sharing a note or meeting (ShareWithTeamMenu.swift) ----

/// "Private" or "Shared with <team>" for a note or meeting, as a menu.
/// Shows nothing unless signed in, syncing, and on a team.
pub fn share_menu(app: &mut App, ui: &mut egui::Ui, kind: &str, local_id: i64) {
    let teams = app.account.shared_teams();
    if !is_signed_in(app) || !app.settings.sync_enabled || teams.is_empty() {
        return;
    }
    let entry = app.account.sync_state.as_ref().and_then(|s| {
        let map = if kind == "meeting" { &s.meetings } else { &s.notes };
        map.values().find(|i| i.local_id == local_id).cloned()
    });
    let current = entry.as_ref().and_then(|e| e.team_id.clone());
    let mine = entry.as_ref().is_none_or(|e| e.owner == app.settings.account_user_id);
    let label = match current.as_ref().and_then(|c| teams.iter().find(|t| &t.id == c)) {
        Some(team) => format!("Shared with {}", team.name),
        None => "Private".to_string(),
    };
    let tip = if mine { "Who can see this on the server" } else { "Shared with you by a teammate; only they can change it" };
    let glyph = if current.is_none() { icon::LOCK } else { icon::PEOPLE };
    let response = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            kit::glyph(ui, glyph, 11.0, p().text_soft);
            ui.add_enabled(mine, egui::Button::new(RichText::new(label).font(fonts::support()).color(p().text_soft)).frame(false))
        })
        .inner
        .on_hover_text(tip);
    let mut chosen: Option<Option<String>> = None;
    egui::Popup::menu(&response).show(|ui| {
        if ui.selectable_label(current.is_none(), "Private").clicked() {
            chosen = Some(None);
        }
        ui.separator();
        for team in &teams {
            if ui.selectable_label(current.as_deref() == Some(team.id.as_str()), format!("Share with {}", team.name)).clicked() {
                chosen = Some(Some(team.id.clone()));
            }
        }
    });
    if let Some(team) = chosen {
        ipc::send_request(&Request::Share { kind: kind.into(), id: local_id, team: team.clone() });
        // Show it straight away; the tray writes it down.
        if let Some(state) = &mut app.account.sync_state {
            let map = if kind == "meeting" { &mut state.meetings } else { &mut state.notes };
            match map.values_mut().find(|i| i.local_id == local_id) {
                Some(item) => item.team_id = team,
                None => {
                    let mut item = crate::sync::state::Item::new(local_id, &app.settings.account_user_id);
                    item.team_id = team;
                    map.insert(format!("pending-{local_id}"), item);
                }
            }
        }
        app.account.sync_state_read = Some(Instant::now());
    }
}
