// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The tray's side of sync, after SyncEngine.swift: runs every minute,
//! shortly after notes change, and when the account changes, only while
//! signed in, and only syncs notes and meetings when that's switched on.
//! Each run pulls the team glossary and team snippets into the engine,
//! syncs the word pack choices (word_packs.rs), then notes and meetings
//! (items.rs). Nothing syncs while a meeting
//! is recording or being summarized; the finished meeting goes up next time.
//!
//! Runs on a thread of its own, one run at a time; requests that arrive
//! during a run are folded into one more run after it.

use super::items::{self, Failure, Local, MeetingWrite, NoteWrite, Remote, Run};
use super::state::{Item, LocalActionItem, LocalMeeting, LocalNote, LocalSegment, SyncState};
use super::word_packs;
use crate::account::client::Client;
use crate::account::session;
use crate::account::shapes::{Changes, MeetingUpload, NoteUpload, PushResult, RemoteMeeting, RemoteNote, TeamSnippet};
use crate::account::text::ServerError;
use crate::config::Settings;
use crate::engine::{Job, Worker};
use crate::ipc::SyncStatus;
use crate::notes::store::Store;
use crate::paths;
use fnspeak_core::notes::{ActionItem, MeetingImport, MeetingStatus, NoteDraft, NoteSource, SegmentImport};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

/// How often sync runs on its own.
pub const INTERVAL: Duration = Duration::from_secs(60);
/// How long after a local change sync waits for more.
pub const DEBOUNCE: Duration = Duration::from_secs(3);

/// A note or a meeting, for sharing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Note,
    Meeting,
}

/// What the tray knows that a run needs.
#[derive(Clone)]
pub struct Snapshot {
    pub settings: Settings,
    /// The meeting being recorded, if any.
    pub recording: Option<i64>,
    /// No meeting is being recorded or finished.
    pub meetings_idle: bool,
}

enum Msg {
    Run(Box<Snapshot>),
    Share { kind: Kind, local_id: i64, team_id: Option<String>, snapshot: Box<Snapshot> },
    SignedOut,
}

/// What a run tells the tray.
pub struct Report {
    pub status: SyncStatus,
    /// The server no longer takes the token: sign out.
    pub token_rejected: bool,
    /// The run wrote to notes.db (so the tray doesn't take it for a change of yours).
    pub wrote: bool,
}

#[derive(Clone)]
pub struct Runner {
    tx: Sender<Msg>,
}

impl Runner {
    pub fn spawn(worker: Worker, report: impl Fn(Report) + Send + 'static) -> Runner {
        let (tx, rx) = channel();
        let _ = std::thread::Builder::new().name("sync".into()).spawn(move || {
            Thread { worker, applied_glossary: None, applied_snippets: None, store: None, status: SyncStatus::default() }.run(rx, report)
        });
        Runner { tx }
    }

    /// Sync now (or right after the run under way).
    pub fn request(&self, snapshot: Snapshot) {
        let _ = self.tx.send(Msg::Run(Box::new(snapshot)));
    }

    /// Share an item with a team, or make it private (None), then sync.
    pub fn share(&self, kind: Kind, local_id: i64, team_id: Option<String>, snapshot: Snapshot) {
        let _ = self.tx.send(Msg::Share { kind, local_id, team_id, snapshot: Box::new(snapshot) });
    }

    /// Forget status and drop the team's terms and snippets from the engine.
    /// The id mapping stays on disk so signing in again doesn't duplicate anything.
    pub fn signed_out(&self) {
        let _ = self.tx.send(Msg::SignedOut);
    }
}

pub fn state_file() -> PathBuf {
    paths::data_dir().join("sync-state.json")
}

/// Changes when notes.db is replaced, e.g. the data folder was reset.
pub fn database_stamp() -> String {
    std::fs::metadata(paths::data_dir().join("notes.db"))
        .and_then(|m| m.created())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|| "none".into())
}

/// The saved state for the signed-in account and this notes database.
pub fn load_state(settings: &Settings) -> Option<SyncState> {
    if settings.account_user_id.is_empty() {
        return None;
    }
    Some(SyncState::load(&state_file(), &settings.server_url, &settings.account_user_id, &database_stamp()))
}

struct Thread {
    worker: Worker,
    applied_glossary: Option<Vec<String>>,
    applied_snippets: Option<Vec<TeamSnippet>>,
    store: Option<Store>,
    status: SyncStatus,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Thread {
    fn run(mut self, rx: Receiver<Msg>, report: impl Fn(Report)) {
        while let Ok(first) = rx.recv() {
            // Fold everything queued meanwhile into one run.
            let mut wanted: Option<Box<Snapshot>> = None;
            for msg in std::iter::once(first).chain(rx.try_iter()) {
                match msg {
                    Msg::Run(snapshot) => wanted = Some(snapshot),
                    Msg::Share { kind, local_id, team_id, snapshot } => {
                        self.share(kind, local_id, team_id, &snapshot.settings);
                        wanted = Some(snapshot);
                    }
                    Msg::SignedOut => {
                        wanted = None;
                        self.signed_out(&report);
                    }
                }
            }
            if let Some(snapshot) = wanted {
                self.sync(&snapshot, &report);
            }
        }
    }

    fn engine(&self, job: impl FnOnce(Sender<Result<(), String>>) -> Job) -> Result<(), String> {
        let (tx, rx) = channel();
        self.worker.send(job(tx));
        rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| Err("the engine didn't answer".into()))
    }

    fn signed_out(&mut self, report: &impl Fn(Report)) {
        self.status = SyncStatus::default();
        self.applied_glossary = None;
        self.applied_snippets = None;
        let _ = self.engine(|tx| Job::ReplaceTeamTerms(vec![], tx));
        let _ = self.engine(|tx| Job::ReplaceTeamSnippets(vec![], tx));
        report(Report { status: self.status.clone(), token_rejected: false, wrote: false });
    }

    fn share(&mut self, kind: Kind, local_id: i64, team_id: Option<String>, settings: &Settings) {
        let Some(mut state) = load_state(settings) else { return };
        let map = match kind {
            Kind::Note => &mut state.notes,
            Kind::Meeting => &mut state.meetings,
        };
        let id = map.iter().find(|(_, i)| i.local_id == local_id).map(|(k, _)| k.clone()).unwrap_or_else(session::new_id);
        let mut item = map.get(&id).cloned().unwrap_or_else(|| Item::new(local_id, &settings.account_user_id));
        if item.owner != settings.account_user_id {
            return;
        }
        item.team_id = team_id;
        item.fingerprint.clear();
        map.insert(id, item);
        if let Err(e) = state.save(&state_file()) {
            log::error!("Sync: couldn't save state ({e})");
        }
    }

    fn sync(&mut self, snapshot: &Snapshot, report: &impl Fn(Report)) {
        let settings = &snapshot.settings;
        if settings.account_user_id.is_empty() || !session::is_signed_in() {
            return;
        }
        let Some(client) = session::client(settings) else { return };
        self.status.syncing = true;
        report(Report { status: self.status.clone(), token_rejected: false, wrote: false });
        let mut wrote = false;
        let result = self.run_once(&client, snapshot, &mut wrote);
        let mut token_rejected = false;
        match result {
            Ok(snippet_error) => {
                self.status.last_error = snippet_error;
                self.status.plan_note = None;
            }
            Err(Failure::Server(ServerError::SignedOut)) => token_rejected = true,
            Err(Failure::Server(ServerError::PlanRequired(message))) => {
                if self.status.plan_note.is_none() {
                    log::info!("Sync: not part of this account's plan");
                }
                self.status.plan_note = Some(message);
                self.status.last_error = None;
            }
            Err(e) => {
                log::error!("Sync: {e}");
                self.status.last_error = Some(e.to_string());
            }
        }
        self.status.syncing = false;
        report(Report { status: self.status.clone(), token_rejected, wrote });
    }

    /// One run. Ok with the team snippets' or word packs' problem, if only they failed.
    fn run_once(&mut self, client: &Client, snapshot: &Snapshot, wrote: &mut bool) -> Result<Option<String>, Failure> {
        let settings = &snapshot.settings;
        if settings.sync_glossary {
            self.pull_glossary(client)?;
        } else if self.applied_glossary.as_ref().is_none_or(|g| !g.is_empty()) {
            self.engine(|tx| Job::ReplaceTeamTerms(vec![], tx)).map_err(Failure::Store)?;
            self.applied_glossary = Some(vec![]);
        }
        let mut snippet_error = None;
        if settings.sync_team_snippets {
            match self.pull_snippets(client) {
                Ok(_) => {}
                Err(Failure::Server(ServerError::SignedOut)) => return Err(Failure::Server(ServerError::SignedOut)),
                Err(e) => {
                    // Notes and meetings still sync; the team snippets already in the engine stay.
                    log::error!("Sync: team snippets: {e}");
                    snippet_error = Some(e.to_string());
                }
            }
        } else if self.applied_snippets.as_ref().is_none_or(|s| !s.is_empty()) {
            self.engine(|tx| Job::ReplaceTeamSnippets(vec![], tx)).map_err(Failure::Store)?;
            self.applied_snippets = Some(vec![]);
        }
        match word_packs::sync(client, settings) {
            // Another device changed this PC's column: load the packs again.
            Ok(true) => self.worker.send(Job::Refresh(Box::new(settings.clone()))),
            Ok(false) => {}
            Err(Failure::Server(ServerError::SignedOut)) => return Err(Failure::Server(ServerError::SignedOut)),
            Err(e) => {
                // Like the team snippets: everything else still syncs.
                log::error!("Sync: word packs: {e}");
                snippet_error.get_or_insert_with(|| e.to_string());
            }
        }
        if settings.sync_enabled {
            if snapshot.meetings_idle {
                self.sync_items(client, snapshot, wrote)?;
                self.status.last_synced = Some(now_ms() / 1000);
            } else {
                // Picked up again when the meeting finishes.
                log::debug!("Sync: waiting for the meeting to finish");
            }
        }
        Ok(snippet_error)
    }

    fn pull_glossary(&mut self, client: &Client) -> Result<(), Failure> {
        let mut seen = std::collections::HashSet::new();
        let mut terms: Vec<String> = client.glossary()?.into_iter().map(|t| t.term).filter(|t| seen.insert(t.to_lowercase())).collect();
        terms.sort();
        if self.applied_glossary.as_ref() == Some(&terms) {
            return Ok(());
        }
        let count = terms.len();
        self.engine(|tx| Job::ReplaceTeamTerms(terms.clone(), tx)).map_err(Failure::Store)?;
        self.applied_glossary = Some(terms);
        log::info!("Sync: {count} team glossary terms");
        Ok(())
    }

    /// A failed pull returns before anything is replaced, so the snippets
    /// already in the engine stay as they were. Whether they changed.
    fn pull_snippets(&mut self, client: &Client) -> Result<bool, Failure> {
        let remote = client.team_snippets()?;
        // A sign-out during the fetch has already cleared the engine; don't put them back.
        if !session::is_signed_in() {
            return Ok(false);
        }
        if self.applied_snippets.as_ref() == Some(&remote) {
            return Ok(false);
        }
        let input: Vec<fnspeak_ffi::TeamSnippetInput> = remote
            .iter()
            .map(|s| fnspeak_ffi::TeamSnippetInput {
                id: s.id.clone(),
                trigger: s.trigger.clone(),
                text: s.text.clone(),
                team_id: s.team_id.clone(),
                team_name: s.team_name.clone(),
                can_edit: s.can_edit,
                updated_at: s.updated_at,
            })
            .collect();
        self.engine(|tx| Job::ReplaceTeamSnippets(input, tx)).map_err(Failure::Store)?;
        log::info!("Sync: {} team snippets", remote.len());
        self.applied_snippets = Some(remote);
        Ok(true)
    }

    fn sync_items(&mut self, client: &Client, snapshot: &Snapshot, wrote: &mut bool) -> Result<(), Failure> {
        let settings = &snapshot.settings;
        let Some(mut state) = load_state(settings) else { return Ok(()) };
        if self.store.is_none() {
            self.store = Store::open();
        }
        let Some(store) = &self.store else { return Err(Failure::Store("notes aren't available".into())) };
        let mut local = StoreLocal { store, export_folder: &settings.notes_export_folder };
        let remote = ServerRemote(client);
        let file = state_file();
        let mut new_id = session::new_id;
        let mut save = |s: &SyncState| {
            if let Err(e) = s.save(&file) {
                log::error!("Sync: couldn't save state ({e})");
            }
        };
        let mut run = Run { state: &mut state, now_ms: now_ms(), recording: snapshot.recording, new_id: &mut new_id, save: &mut save };
        let outcome = items::sync_items(&remote, &mut local, &mut run)?;
        if let Some(error) = &outcome.item_error {
            // As on the Mac, the run's status line ends up saying how the
            // team snippets went; the item's problem is in the log.
            log::info!("Sync: {error}");
        }
        *wrote = outcome.notes_changed || outcome.meetings_changed;
        Ok(())
    }
}

/// The server, for items.rs.
struct ServerRemote<'a>(&'a Client);

impl Remote for ServerRemote<'_> {
    fn pull(&self, cursor: i64) -> Result<Changes, ServerError> {
        self.0.pull(cursor, 200)
    }
    fn push(&self, notes: &[NoteUpload], meetings: &[MeetingUpload]) -> Result<Vec<PushResult>, ServerError> {
        self.0.push(notes, meetings)
    }
    fn note(&self, id: &str) -> Result<RemoteNote, ServerError> {
        self.0.note(id)
    }
    fn meeting(&self, id: &str) -> Result<RemoteMeeting, ServerError> {
        self.0.meeting(id)
    }
}

/// notes.db, for items.rs.
struct StoreLocal<'a> {
    store: &'a Store,
    export_folder: &'a str,
}

fn local_note(n: fnspeak_core::notes::Note) -> LocalNote {
    LocalNote {
        id: n.id,
        created_at: n.created_at,
        updated_at: n.updated_at,
        title: n.title,
        body_md: n.body_md,
        source: n.source.as_str().into(),
        meeting_id: n.meeting_id,
        tags: n.tags,
        pinned: n.pinned,
    }
}

fn local_meeting(m: fnspeak_core::notes::Meeting) -> LocalMeeting {
    LocalMeeting {
        id: m.id,
        started_at: m.started_at,
        ended_at: m.ended_at,
        title: m.title,
        participants: m.participants,
        status: m.status.as_str().into(),
        summary_md: m.summary_md,
        action_items: m
            .action_items
            .into_iter()
            .map(|a| LocalActionItem { owner: a.owner, task: a.task, due: a.due, done: a.done })
            .collect(),
        transcript_md: m.raw_transcript_md,
    }
}

impl Local for StoreLocal<'_> {
    fn notes(&mut self) -> Result<Vec<LocalNote>, String> {
        Ok(self.store.notes(usize::MAX).into_iter().map(local_note).collect())
    }
    fn meetings(&mut self) -> Result<Vec<LocalMeeting>, String> {
        Ok(self.store.meetings(100_000).into_iter().map(local_meeting).collect())
    }
    fn segments(&mut self, id: i64) -> Result<Option<Vec<LocalSegment>>, String> {
        Ok(self.store.meeting(id).map(|(_, segments)| {
            segments
                .into_iter()
                .map(|s| LocalSegment { started_ms: s.started_ms, ended_ms: s.ended_ms, speaker: s.speaker, text: s.text })
                .collect()
        }))
    }
    fn put_note(&mut self, id: Option<i64>, note: &NoteWrite, created_at: i64, updated_at: i64) -> Result<LocalNote, String> {
        let draft = NoteDraft {
            title: note.title.clone(),
            body_md: note.body_md.clone(),
            source: NoteSource::parse(&note.source),
            meeting_id: note.meeting_id,
            tags: note.tags.clone(),
            pinned: note.pinned,
        };
        self.store.put_synced_note(id, &draft, created_at, updated_at, self.export_folder).map(local_note)
    }
    fn put_meeting(&mut self, id: Option<i64>, m: &MeetingWrite) -> Result<LocalMeeting, String> {
        let import = MeetingImport {
            started_at: m.started_at,
            ended_at: m.ended_at,
            title: m.title.clone(),
            participants: m.participants.clone(),
            status: MeetingStatus::parse(&m.status),
            summary_md: m.summary_md.clone(),
            action_items: m
                .action_items
                .iter()
                .map(|a| ActionItem { owner: a.owner.clone(), task: a.task.clone(), due: a.due.clone(), done: a.done })
                .collect(),
            raw_transcript_md: m.transcript_md.clone(),
            segments: m
                .segments
                .iter()
                .map(|s| SegmentImport { started_ms: s.started_ms, ended_ms: s.ended_ms, speaker: s.speaker.clone(), text: s.text.clone() })
                .collect(),
        };
        self.store.put_synced_meeting(id, &import).map(local_meeting)
    }
    fn delete_note(&mut self, id: i64) -> Result<(), String> {
        self.store.delete(id, self.export_folder);
        Ok(())
    }
    fn delete_meeting(&mut self, id: i64) -> Result<(), String> {
        self.store.delete_meeting(id);
        Ok(())
    }
}
