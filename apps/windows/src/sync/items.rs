// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notes and meetings in step with the server, as SyncEngine.syncItems
//! does on the Mac: pull what changed since the last cursor, then push what
//! changed here. The newest `updated_at` wins; deletions travel as
//! tombstones. Written against two small traits, so the rules are tested
//! here with fakes and run in the tray against notes.db and the server.

use super::state::{fingerprint, Item, LocalActionItem, LocalMeeting, LocalNote, LocalSegment, SyncState};
use crate::account::shapes::{ActionItemUpload, Changes, MeetingUpload, NoteUpload, PushResult, RemoteMeeting, RemoteNote, RemoteSegment};
use crate::account::text::ServerError;
use std::collections::HashMap;

/// Notes pushed in one request.
pub const NOTES_PER_PUSH: usize = 200;

/// The server, as sync needs it.
pub trait Remote {
    fn pull(&self, cursor: i64) -> Result<Changes, ServerError>;
    fn push(&self, notes: &[NoteUpload], meetings: &[MeetingUpload]) -> Result<Vec<PushResult>, ServerError>;
    fn note(&self, id: &str) -> Result<RemoteNote, ServerError>;
    /// With its transcript.
    fn meeting(&self, id: &str) -> Result<RemoteMeeting, ServerError>;
}

/// A note as it's written from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteWrite {
    pub title: String,
    pub body_md: String,
    pub source: String,
    pub meeting_id: Option<i64>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

/// A whole meeting as it's written from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeetingWrite {
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub title: String,
    pub participants: Vec<String>,
    pub status: String,
    pub summary_md: Option<String>,
    pub action_items: Vec<LocalActionItem>,
    pub transcript_md: Option<String>,
    pub segments: Vec<LocalSegment>,
}

/// The notes database, as sync needs it. Errors are the store's words.
pub trait Local {
    fn notes(&mut self) -> Result<Vec<LocalNote>, String>;
    fn meetings(&mut self) -> Result<Vec<LocalMeeting>, String>;
    /// A meeting's transcript lines; None when it's gone.
    fn segments(&mut self, id: i64) -> Result<Option<Vec<LocalSegment>>, String>;
    /// Create (`id` None) or overwrite a note, keeping the given times
    /// (Unix seconds). Also mirrors it to the Markdown folder.
    fn put_note(&mut self, id: Option<i64>, note: &NoteWrite, created_at: i64, updated_at: i64) -> Result<LocalNote, String>;
    fn put_meeting(&mut self, id: Option<i64>, meeting: &MeetingWrite) -> Result<LocalMeeting, String>;
    /// Also removes its Markdown file.
    fn delete_note(&mut self, id: i64) -> Result<(), String>;
    fn delete_meeting(&mut self, id: i64) -> Result<(), String>;
}

/// Why a run stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Server(ServerError),
    Store(String),
}

impl From<ServerError> for Failure {
    fn from(e: ServerError) -> Failure {
        Failure::Server(e)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Server(e) => e.fmt(f),
            Failure::Store(e) => f.write_str(e),
        }
    }
}

/// What a run changed here, and the last item the server wouldn't take.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub notes_changed: bool,
    pub meetings_changed: bool,
    pub item_error: Option<String>,
}

/// Everything a run needs besides the server and the store.
pub struct Run<'a> {
    pub state: &'a mut SyncState,
    /// Now, in ms.
    pub now_ms: i64,
    /// The meeting being recorded, if any: never pushed or overwritten.
    pub recording: Option<i64>,
    /// A fresh server id.
    pub new_id: &'a mut dyn FnMut() -> String,
    /// Called whenever the state should be written down.
    pub save: &'a mut dyn FnMut(&SyncState),
}

struct Maps {
    notes: HashMap<i64, LocalNote>,
    meetings: HashMap<i64, LocalMeeting>,
}

fn store<T>(r: Result<T, String>) -> Result<T, Failure> {
    r.map_err(Failure::Store)
}

/// One sync of notes and meetings.
pub fn sync_items(remote: &dyn Remote, local: &mut dyn Local, run: &mut Run) -> Result<Outcome, Failure> {
    let mut maps = Maps {
        notes: store(local.notes())?.into_iter().map(|n| (n.id, n)).collect(),
        meetings: store(local.meetings())?.into_iter().map(|m| (m.id, m)).collect(),
    };
    let mut outcome = Outcome::default();

    // Pull.
    let mut more = true;
    while more {
        let changes = remote.pull(run.state.cursor)?;
        for m in &changes.meetings {
            outcome.meetings_changed |= apply_meeting(m.clone(), false, run, &mut maps, remote, local)?;
        }
        for n in &changes.notes {
            outcome.notes_changed |= apply_note(n, false, run, &mut maps, local)?;
        }
        run.state.cursor = changes.cursor;
        more = changes.more;
        (run.save)(run.state);
    }

    // Push meetings first, so notes can point at them.
    push_meetings(remote, local, run, &mut maps, &mut outcome)?;
    push_notes(remote, local, run, &mut maps, &mut outcome)?;
    (run.save)(run.state);
    Ok(outcome)
}

fn note_source(name: &str) -> &'static str {
    match name {
        "meeting" => "meeting",
        "dictation" => "dictation",
        _ => "quick",
    }
}

/// Apply a note from the server. Whether anything here changed.
fn apply_note(remote: &RemoteNote, force: bool, run: &mut Run, maps: &mut Maps, local: &mut dyn Local) -> Result<bool, Failure> {
    let state = &mut *run.state;
    let mut entry = state.notes.get(&remote.id).cloned();
    if remote.deleted {
        let Some(entry) = entry else { return Ok(false) };
        state.notes.remove(&remote.id);
        if !maps.notes.contains_key(&entry.local_id) {
            return Ok(false);
        }
        store(local.delete_note(entry.local_id))?;
        maps.notes.remove(&entry.local_id);
        return Ok(true);
    }
    if let Some(e) = &entry {
        if !force && remote.updated_at <= e.updated_at {
            return Ok(false);
        }
        if !force && e.owner == state.user_id {
            if let Some(note) = maps.notes.get(&e.local_id) {
                // Edited here since the last sync, and more recently: ours wins and goes up next.
                if fingerprint::note(note) != e.fingerprint && note.updated_at * 1000 > remote.updated_at {
                    return Ok(false);
                }
            }
        }
    }
    if entry.is_none() {
        // The same note already here (say, after signing in again): link it instead of duplicating.
        let mapped: std::collections::HashSet<i64> = state.notes.values().map(|i| i.local_id).collect();
        let mut twins: Vec<&LocalNote> =
            maps.notes.values().filter(|n| !mapped.contains(&n.id) && n.title == remote.title && n.body_md == remote.body_md).collect();
        twins.sort_by_key(|n| n.id);
        if let Some(twin) = twins.first() {
            entry = Some(Item::new(twin.id, &remote.user_id));
        }
    }
    let write = NoteWrite {
        title: remote.title.clone(),
        body_md: remote.body_md.clone(),
        source: note_source(&remote.source).into(),
        meeting_id: remote.meeting_id.as_ref().and_then(|m| state.meetings.get(m).map(|i| i.local_id)),
        tags: serde_json::from_str(&remote.tags_json).unwrap_or_default(),
        pinned: remote.pinned,
    };
    let local_id = entry.as_ref().map(|e| e.local_id).filter(|id| maps.notes.contains_key(id));
    let note = store(local.put_note(local_id, &write, remote.created_at / 1000, remote.updated_at / 1000))?;
    let mut item = Item::new(note.id, &remote.user_id);
    item.fingerprint = fingerprint::note(&note);
    item.updated_at = remote.updated_at;
    item.team_id = if remote.visibility == "team" { remote.shared_with_team_id.clone() } else { None };
    state.notes.insert(remote.id.clone(), item);
    maps.notes.insert(note.id, note);
    Ok(true)
}

fn apply_meeting(
    mut remote: RemoteMeeting,
    force: bool,
    run: &mut Run,
    maps: &mut Maps,
    server: &dyn Remote,
    local: &mut dyn Local,
) -> Result<bool, Failure> {
    let mut entry = run.state.meetings.get(&remote.id).cloned();
    if remote.deleted {
        let Some(entry) = entry else { return Ok(false) };
        run.state.meetings.remove(&remote.id);
        if !maps.meetings.contains_key(&entry.local_id) {
            return Ok(false);
        }
        // As on the Mac, a meeting that won't go is left be.
        let _ = local.delete_meeting(entry.local_id);
        maps.meetings.remove(&entry.local_id);
        return Ok(true);
    }
    if let Some(e) = &entry {
        if !force && remote.updated_at <= e.updated_at {
            return Ok(false);
        }
        if !force && e.owner == run.state.user_id {
            if let Some(meeting) = maps.meetings.get(&e.local_id) {
                // Changed here since the last sync; ours goes up next with a newer time.
                if fingerprint::meeting(meeting) != e.fingerprint {
                    return Ok(false);
                }
            }
        }
        if run.recording == Some(e.local_id) {
            return Ok(false);
        }
    }
    if entry.is_none() {
        let mapped: std::collections::HashSet<i64> = run.state.meetings.values().map(|i| i.local_id).collect();
        let mut twins: Vec<&LocalMeeting> = maps
            .meetings
            .values()
            .filter(|m| !mapped.contains(&m.id) && m.started_at == remote.started_at / 1000 && m.title == remote.title)
            .collect();
        twins.sort_by_key(|m| m.id);
        if let Some(twin) = twins.first() {
            entry = Some(Item::new(twin.id, &remote.user_id));
        }
    }
    if remote.segments.is_none() {
        remote = server.meeting(&remote.id)?;
    }
    let items: Vec<ActionItemUpload> = serde_json::from_str(&remote.action_items_json).unwrap_or_default();
    let write = MeetingWrite {
        started_at: remote.started_at / 1000,
        ended_at: remote.ended_at.map(|e| e / 1000),
        title: remote.title.clone(),
        participants: serde_json::from_str(&remote.participants_json).unwrap_or_default(),
        status: if remote.status == "done" { "done".into() } else { "processing".into() },
        summary_md: Some(remote.summary_md.clone()).filter(|s| !s.is_empty()),
        action_items: items.into_iter().map(|a| LocalActionItem { owner: a.owner, task: a.task, due: a.due, done: a.done }).collect(),
        transcript_md: remote.raw_transcript_md.clone().filter(|t| !t.is_empty()),
        segments: remote
            .segments
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|s| LocalSegment { started_ms: s.started_ms, ended_ms: s.ended_ms, speaker: s.speaker, text: s.text })
            .collect(),
    };
    let local_id = entry.as_ref().map(|e| e.local_id).filter(|id| maps.meetings.contains_key(id));
    let meeting = store(local.put_meeting(local_id, &write))?;
    let mut item = Item::new(meeting.id, &remote.user_id);
    item.fingerprint = fingerprint::meeting(&meeting);
    item.transcript = Some(fingerprint::transcript(&meeting));
    item.updated_at = remote.updated_at;
    item.team_id = if remote.visibility == "team" { remote.shared_with_team_id.clone() } else { None };
    item.started_at = Some(remote.started_at);
    run.state.meetings.insert(remote.id.clone(), item);
    maps.meetings.insert(meeting.id, meeting);
    Ok(true)
}

fn push_notes(remote: &dyn Remote, local: &mut dyn Local, run: &mut Run, maps: &mut Maps, outcome: &mut Outcome) -> Result<(), Failure> {
    let now = run.now_ms;
    let mut uploads: Vec<(NoteUpload, String)> = Vec::new();
    let mut by_local: HashMap<i64, String> = HashMap::new();
    for (id, item) in &run.state.notes {
        by_local.entry(item.local_id).or_insert_with(|| id.clone());
    }
    let mut notes: Vec<&LocalNote> = maps.notes.values().collect();
    notes.sort_by_key(|n| (n.updated_at, n.id));
    for note in notes {
        let fp = fingerprint::note(note);
        let id = by_local.get(&note.id).cloned().unwrap_or_else(|| (run.new_id)());
        let item = run.state.notes.get(&id).cloned().unwrap_or_else(|| Item::new(note.id, &run.state.user_id));
        if item.owner != run.state.user_id || fp == item.fingerprint {
            continue;
        }
        if !run.state.notes.contains_key(&id) {
            run.state.notes.insert(id.clone(), item.clone());
            by_local.insert(note.id, id.clone());
        }
        uploads.push((
            NoteUpload {
                id: id.clone(),
                created_at: note.created_at * 1000,
                updated_at: (note.updated_at * 1000).max(item.updated_at + 1),
                title: note.title.clone(),
                body_md: note.body_md.clone(),
                source: note.source.clone(),
                meeting_id: note.meeting_id.and_then(|m| run.state.meeting_id(m)),
                tags_json: note.tags.clone(),
                pinned: note.pinned,
                shared_with_team_id: item.team_id.clone(),
                visibility: if item.team_id.is_none() { "private".into() } else { "team".into() },
                deleted: false,
            },
            fp,
        ));
    }
    // Deleted here: tell the server, if it ever had them.
    let gone: Vec<(String, Item)> =
        run.state.notes.iter().filter(|(_, i)| !maps.notes.contains_key(&i.local_id)).map(|(k, i)| (k.clone(), i.clone())).collect();
    for (id, item) in gone {
        if item.owner != run.state.user_id || item.updated_at <= 0 {
            run.state.notes.remove(&id);
            continue;
        }
        uploads.push((
            NoteUpload {
                id,
                created_at: now,
                updated_at: now.max(item.updated_at + 1),
                title: String::new(),
                body_md: String::new(),
                source: "quick".into(),
                meeting_id: None,
                tags_json: vec![],
                pinned: false,
                shared_with_team_id: None,
                visibility: "private".into(),
                deleted: true,
            },
            String::new(),
        ));
    }

    for batch in uploads.chunks(NOTES_PER_PUSH) {
        let sent: Vec<NoteUpload> = batch.iter().map(|(u, _)| u.clone()).collect();
        let results = remote.push(&sent, &[])?;
        for result in results {
            let Some((upload, fp)) = batch.iter().find(|(u, _)| u.id == result.id) else { continue };
            if upload.deleted {
                run.state.notes.remove(&result.id);
                continue;
            }
            match result.status.as_str() {
                "applied" => {
                    if let Some(item) = run.state.notes.get_mut(&result.id) {
                        item.fingerprint = fp.clone();
                        item.updated_at = upload.updated_at;
                    }
                }
                "stale" => {
                    // The server has a newer copy: take it.
                    let newer = remote.note(&result.id)?;
                    outcome.notes_changed |= apply_note(&newer, true, run, maps, local)?;
                }
                _ => {
                    // Don't retry until it changes again.
                    if let Some(item) = run.state.notes.get_mut(&result.id) {
                        item.fingerprint = fp.clone();
                    }
                    let why = result.error.clone().unwrap_or_else(|| result.status.clone());
                    log::error!("Sync: note {} {}: {}", result.id, result.status, result.error.clone().unwrap_or_default());
                    outcome.item_error = Some(format!("Couldn't sync “{}”: {why}", upload.title));
                }
            }
        }
    }
    Ok(())
}

fn push_meetings(remote: &dyn Remote, local: &mut dyn Local, run: &mut Run, maps: &mut Maps, outcome: &mut Outcome) -> Result<(), Failure> {
    let now = run.now_ms;
    let mut by_local: HashMap<i64, String> = HashMap::new();
    for (id, item) in &run.state.meetings {
        by_local.entry(item.local_id).or_insert_with(|| id.clone());
    }
    let mut meetings: Vec<LocalMeeting> = maps.meetings.values().cloned().collect();
    meetings.sort_by_key(|m| (m.started_at, m.id));
    for summary in meetings {
        if summary.status == "recording" || Some(summary.id) == run.recording {
            continue;
        }
        let fp = fingerprint::meeting(&summary);
        let id = by_local.get(&summary.id).cloned().unwrap_or_else(|| (run.new_id)());
        let item = run.state.meetings.get(&id).cloned().unwrap_or_else(|| Item::new(summary.id, &run.state.user_id));
        if item.owner != run.state.user_id || fp == item.fingerprint {
            continue;
        }
        let transcript = fingerprint::transcript(&summary);
        let mut segments = None;
        if item.updated_at == 0 || item.transcript.as_deref() != Some(transcript.as_str()) {
            let Some(full) = store(local.segments(summary.id))? else { continue };
            segments = Some(
                full.into_iter()
                    .map(|s| RemoteSegment { started_ms: s.started_ms, ended_ms: s.ended_ms, speaker: s.speaker, text: s.text })
                    .collect(),
            );
        }
        let upload = MeetingUpload {
            id: id.clone(),
            started_at: summary.started_at * 1000,
            ended_at: summary.ended_at.map(|e| e * 1000),
            updated_at: now.max(item.updated_at + 1),
            title: summary.title.clone(),
            participants_json: summary.participants.clone(),
            status: summary.status.clone(),
            summary_md: summary.summary_md.clone().unwrap_or_default(),
            action_items_json: summary
                .action_items
                .iter()
                .map(|a| ActionItemUpload { owner: a.owner.clone(), task: a.task.clone(), due: a.due.clone(), done: a.done })
                .collect(),
            raw_transcript_md: summary.transcript_md.clone().unwrap_or_default(),
            shared_with_team_id: item.team_id.clone(),
            visibility: if item.team_id.is_none() { "private".into() } else { "team".into() },
            deleted: false,
            segments,
        };
        run.state.meetings.insert(id.clone(), item);
        let result = remote.push(&[], std::slice::from_ref(&upload))?.into_iter().next();
        match result.as_ref().map(|r| r.status.as_str()) {
            Some("applied") => {
                if let Some(item) = run.state.meetings.get_mut(&id) {
                    item.fingerprint = fp;
                    item.transcript = Some(transcript);
                    item.updated_at = upload.updated_at;
                    item.started_at = Some(upload.started_at);
                }
            }
            Some("stale") => {
                let newer = remote.meeting(&id)?;
                outcome.meetings_changed |= apply_meeting(newer, true, run, maps, remote, local)?;
            }
            _ => {
                if let Some(item) = run.state.meetings.get_mut(&id) {
                    item.fingerprint = fp;
                }
                let why =
                    result.as_ref().map(|r| r.error.clone().unwrap_or_else(|| r.status.clone())).unwrap_or_else(|| "no answer".into());
                log::error!(
                    "Sync: meeting {id} {}: {}",
                    result.as_ref().map(|r| r.status.as_str()).unwrap_or("-"),
                    result.as_ref().and_then(|r| r.error.clone()).unwrap_or_default()
                );
                outcome.item_error = Some(format!("Couldn't sync the meeting “{}”: {why}", summary.title));
            }
        }
    }

    let gone: Vec<(String, Item)> =
        run.state.meetings.iter().filter(|(_, i)| !maps.meetings.contains_key(&i.local_id)).map(|(k, i)| (k.clone(), i.clone())).collect();
    let mut tombstones = Vec::new();
    for (id, item) in gone {
        let (true, true, Some(started_at)) = (item.owner == run.state.user_id, item.updated_at > 0, item.started_at) else {
            run.state.meetings.remove(&id);
            continue;
        };
        tombstones.push(MeetingUpload {
            id,
            started_at,
            ended_at: None,
            updated_at: now.max(item.updated_at + 1),
            title: String::new(),
            participants_json: vec![],
            status: "done".into(),
            summary_md: String::new(),
            action_items_json: vec![],
            raw_transcript_md: String::new(),
            shared_with_team_id: None,
            visibility: "private".into(),
            deleted: true,
            segments: None,
        });
    }
    if !tombstones.is_empty() {
        remote.push(&[], &tombstones)?;
        for t in &tombstones {
            run.state.meetings.remove(&t.id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A server that keeps items the way crates/fnspeak-server does: newer
    /// `updated_at` wins, a cursor counts every write, tombstones stay.
    #[derive(Default)]
    struct Server {
        notes: RefCell<Vec<(i64, RemoteNote)>>,
        meetings: RefCell<Vec<(i64, RemoteMeeting)>>,
        seq: RefCell<i64>,
        user: String,
        pushes: RefCell<usize>,
    }

    impl Server {
        fn new(user: &str) -> Server {
            Server { user: user.into(), ..Default::default() }
        }
        fn next(&self) -> i64 {
            *self.seq.borrow_mut() += 1;
            *self.seq.borrow()
        }
        fn put_note(&self, n: RemoteNote) {
            let seq = self.next();
            let mut notes = self.notes.borrow_mut();
            notes.retain(|(_, x)| x.id != n.id);
            notes.push((seq, n));
        }
        fn note_by(&self, id: &str) -> Option<RemoteNote> {
            self.notes.borrow().iter().find(|(_, n)| n.id == id).map(|(_, n)| n.clone())
        }
        fn meeting_by(&self, id: &str) -> Option<RemoteMeeting> {
            self.meetings.borrow().iter().find(|(_, m)| m.id == id).map(|(_, m)| m.clone())
        }
    }

    impl Remote for Server {
        fn pull(&self, cursor: i64) -> Result<Changes, ServerError> {
            let notes = self.notes.borrow().iter().filter(|(s, _)| *s > cursor).map(|(_, n)| n.clone()).collect();
            let meetings = self
                .meetings
                .borrow()
                .iter()
                .filter(|(s, _)| *s > cursor)
                .map(|(_, m)| RemoteMeeting { segments: None, raw_transcript_md: None, ..m.clone() })
                .collect();
            Ok(Changes { notes, meetings, cursor: *self.seq.borrow(), more: false })
        }
        fn push(&self, notes: &[NoteUpload], meetings: &[MeetingUpload]) -> Result<Vec<PushResult>, ServerError> {
            *self.pushes.borrow_mut() += 1;
            let mut results = vec![];
            for n in notes {
                let status = match self.note_by(&n.id) {
                    Some(old) if old.user_id != self.user => "forbidden",
                    Some(old) if old.updated_at >= n.updated_at => "stale",
                    _ => {
                        self.put_note(RemoteNote {
                            id: n.id.clone(),
                            user_id: self.user.clone(),
                            shared_with_team_id: n.shared_with_team_id.clone(),
                            visibility: n.visibility.clone(),
                            created_at: n.created_at,
                            updated_at: n.updated_at,
                            title: n.title.clone(),
                            body_md: n.body_md.clone(),
                            source: n.source.clone(),
                            meeting_id: n.meeting_id.clone(),
                            tags_json: serde_json::to_string(&n.tags_json).unwrap(),
                            pinned: n.pinned,
                            deleted: n.deleted,
                        });
                        "applied"
                    }
                };
                results.push(PushResult { kind: "note".into(), id: n.id.clone(), status: status.into(), error: None });
            }
            for m in meetings {
                let status = match self.meeting_by(&m.id) {
                    Some(old) if old.updated_at >= m.updated_at => "stale",
                    old => {
                        let segments = m.segments.clone().or_else(|| old.and_then(|o| o.segments)).unwrap_or_default();
                        let seq = self.next();
                        let mut all = self.meetings.borrow_mut();
                        all.retain(|(_, x)| x.id != m.id);
                        all.push((
                            seq,
                            RemoteMeeting {
                                id: m.id.clone(),
                                user_id: self.user.clone(),
                                shared_with_team_id: m.shared_with_team_id.clone(),
                                visibility: m.visibility.clone(),
                                started_at: m.started_at,
                                ended_at: m.ended_at,
                                updated_at: m.updated_at,
                                title: m.title.clone(),
                                participants_json: serde_json::to_string(&m.participants_json).unwrap(),
                                status: m.status.clone(),
                                summary_md: m.summary_md.clone(),
                                action_items_json: serde_json::to_string(&m.action_items_json).unwrap(),
                                deleted: m.deleted,
                                raw_transcript_md: Some(m.raw_transcript_md.clone()),
                                segments: Some(segments),
                            },
                        ));
                        "applied"
                    }
                };
                results.push(PushResult { kind: "meeting".into(), id: m.id.clone(), status: status.into(), error: None });
            }
            Ok(results)
        }
        fn note(&self, id: &str) -> Result<RemoteNote, ServerError> {
            self.note_by(id).ok_or(ServerError::Rejected { status: 404, message: "not found".into() })
        }
        fn meeting(&self, id: &str) -> Result<RemoteMeeting, ServerError> {
            self.meeting_by(id).ok_or(ServerError::Rejected { status: 404, message: "not found".into() })
        }
    }

    /// An in-memory notes database.
    #[derive(Default)]
    struct Db {
        notes: Vec<LocalNote>,
        meetings: Vec<(LocalMeeting, Vec<LocalSegment>)>,
        next: i64,
    }

    impl Db {
        fn add_note(&mut self, title: &str, body: &str, updated_at: i64) -> i64 {
            self.next += 1;
            self.notes.push(LocalNote {
                id: self.next,
                created_at: updated_at,
                updated_at,
                title: title.into(),
                body_md: body.into(),
                source: "quick".into(),
                meeting_id: None,
                tags: vec![],
                pinned: false,
            });
            self.next
        }
        fn edit(&mut self, id: i64, body: &str, updated_at: i64) {
            let n = self.notes.iter_mut().find(|n| n.id == id).unwrap();
            n.body_md = body.into();
            n.updated_at = updated_at;
        }
        fn body(&self, id: i64) -> Option<String> {
            self.notes.iter().find(|n| n.id == id).map(|n| n.body_md.clone())
        }
        fn add_meeting(&mut self, title: &str, status: &str) -> i64 {
            self.next += 1;
            let m = LocalMeeting {
                id: self.next,
                started_at: 1000,
                ended_at: Some(1600),
                title: title.into(),
                participants: vec!["Ana".into()],
                status: status.into(),
                summary_md: Some("## Summary".into()),
                action_items: vec![],
                transcript_md: Some("[00:00:00] Me: hi\n".into()),
            };
            self.meetings.push((m, vec![LocalSegment { started_ms: 0, ended_ms: 900, speaker: "me".into(), text: "hi".into() }]));
            self.next
        }
    }

    impl Local for Db {
        fn notes(&mut self) -> Result<Vec<LocalNote>, String> {
            Ok(self.notes.clone())
        }
        fn meetings(&mut self) -> Result<Vec<LocalMeeting>, String> {
            Ok(self.meetings.iter().map(|(m, _)| m.clone()).collect())
        }
        fn segments(&mut self, id: i64) -> Result<Option<Vec<LocalSegment>>, String> {
            Ok(self.meetings.iter().find(|(m, _)| m.id == id).map(|(_, s)| s.clone()))
        }
        fn put_note(&mut self, id: Option<i64>, w: &NoteWrite, created_at: i64, updated_at: i64) -> Result<LocalNote, String> {
            let id = match id.filter(|id| self.notes.iter().any(|n| n.id == *id)) {
                Some(id) => id,
                None => {
                    self.next += 1;
                    self.notes.push(LocalNote {
                        id: self.next,
                        created_at: 0,
                        updated_at: 0,
                        title: String::new(),
                        body_md: String::new(),
                        source: String::new(),
                        meeting_id: None,
                        tags: vec![],
                        pinned: false,
                    });
                    self.next
                }
            };
            let n = self.notes.iter_mut().find(|n| n.id == id).unwrap();
            *n = LocalNote {
                id,
                created_at,
                updated_at,
                title: w.title.clone(),
                body_md: w.body_md.clone(),
                source: w.source.clone(),
                meeting_id: w.meeting_id,
                tags: w.tags.clone(),
                pinned: w.pinned,
            };
            Ok(n.clone())
        }
        fn put_meeting(&mut self, id: Option<i64>, w: &MeetingWrite) -> Result<LocalMeeting, String> {
            let id = id.filter(|id| self.meetings.iter().any(|(m, _)| m.id == *id)).unwrap_or_else(|| {
                self.next += 1;
                self.next
            });
            self.meetings.retain(|(m, _)| m.id != id);
            let m = LocalMeeting {
                id,
                started_at: w.started_at,
                ended_at: w.ended_at,
                title: w.title.clone(),
                participants: w.participants.clone(),
                status: w.status.clone(),
                summary_md: w.summary_md.clone(),
                action_items: w.action_items.clone(),
                transcript_md: w.transcript_md.clone(),
            };
            self.meetings.push((m.clone(), w.segments.clone()));
            Ok(m)
        }
        fn delete_note(&mut self, id: i64) -> Result<(), String> {
            self.notes.retain(|n| n.id != id);
            Ok(())
        }
        fn delete_meeting(&mut self, id: i64) -> Result<(), String> {
            self.meetings.retain(|(m, _)| m.id != id);
            Ok(())
        }
    }

    /// One device: its database, its sync state, and a counter for ids.
    struct Device {
        db: Db,
        state: SyncState,
        ids: u32,
        name: &'static str,
    }

    impl Device {
        fn new(name: &'static str) -> Device {
            Device { db: Db::default(), state: SyncState::new("s", "u1", "db"), ids: 0, name }
        }
        fn sync(&mut self, server: &Server, now_ms: i64) -> Outcome {
            self.sync_recording(server, now_ms, None)
        }
        fn sync_recording(&mut self, server: &Server, now_ms: i64, recording: Option<i64>) -> Outcome {
            let name = self.name;
            let ids = &mut self.ids;
            let mut new_id = move || {
                *ids += 1;
                format!("{name}-{ids}")
            };
            let mut save = |_: &SyncState| {};
            let mut run = Run { state: &mut self.state, now_ms, recording, new_id: &mut new_id, save: &mut save };
            sync_items(server, &mut self.db, &mut run).unwrap()
        }
    }

    #[test]
    fn a_note_goes_up_and_comes_down_on_the_other_device() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        let id = a.db.add_note("Plan", "ship friday", 100);
        a.sync(&server, 200_000);
        let item = &a.state.notes[&a.state.note_id(id).unwrap()];
        assert_eq!(item.updated_at, 100_000);
        assert_eq!(server.notes.borrow().len(), 1);

        let outcome = b.sync(&server, 201_000);
        assert!(outcome.notes_changed);
        assert_eq!(b.db.notes.len(), 1);
        assert_eq!(b.db.notes[0].body_md, "ship friday");
        assert_eq!((b.db.notes[0].created_at, b.db.notes[0].updated_at), (100, 100));
        // Nothing new: a second run pushes nothing.
        let pushes = *server.pushes.borrow();
        b.sync(&server, 202_000);
        a.sync(&server, 202_000);
        assert_eq!(*server.pushes.borrow(), pushes);
    }

    #[test]
    fn edits_travel_and_the_newest_wins() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        let on_a = a.db.add_note("Plan", "v1", 100);
        a.sync(&server, 100_000);
        b.sync(&server, 100_000);
        let on_b = b.db.notes[0].id;

        // Edited on both; B's edit is later.
        a.db.edit(on_a, "from a", 150);
        b.db.edit(on_b, "from b", 160);
        a.sync(&server, 150_000);
        // B pulls A's older edit but keeps its own newer one, then pushes it.
        b.sync(&server, 160_000);
        assert_eq!(b.db.body(on_b).as_deref(), Some("from b"));
        a.sync(&server, 170_000);
        assert_eq!(a.db.body(on_a).as_deref(), Some("from b"));
    }

    #[test]
    fn a_stale_push_takes_the_servers_copy() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        let on_a = a.db.add_note("Plan", "v1", 100);
        a.sync(&server, 100_000);
        b.sync(&server, 100_000);
        let on_b = b.db.notes[0].id;
        // B edits at a later time and pushes; A edits with an older clock and
        // hasn't pulled yet when it pushes: the server refuses it as stale.
        b.db.edit(on_b, "newer", 300);
        b.sync(&server, 300_000);
        a.db.edit(on_a, "older", 200);
        let id = a.state.note_id(on_a).unwrap();
        // Make A push without pulling first: a server copy newer than A's edit.
        let mut state = a.state.clone();
        state.cursor = *server.seq.borrow();
        a.state = state;
        let outcome = a.sync(&server, 200_000);
        assert!(outcome.notes_changed);
        assert_eq!(a.db.body(on_a).as_deref(), Some("newer"));
        assert_eq!(a.state.notes[&id].updated_at, 300_000);
    }

    #[test]
    fn deletions_travel_as_tombstones() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        let on_a = a.db.add_note("Plan", "v1", 100);
        a.sync(&server, 100_000);
        b.sync(&server, 100_000);
        a.db.delete_note(on_a).unwrap();
        a.sync(&server, 110_000);
        assert!(a.state.notes.is_empty());
        let remote = server.notes.borrow()[0].1.clone();
        assert!(remote.deleted && remote.title.is_empty() && remote.updated_at == 110_000);
        let outcome = b.sync(&server, 120_000);
        assert!(outcome.notes_changed);
        assert!(b.db.notes.is_empty() && b.state.notes.is_empty());
    }

    #[test]
    fn a_note_never_pushed_is_just_forgotten_when_deleted() {
        let server = Server::new("u1");
        let mut a = Device::new("a");
        let id = a.db.add_note("Draft", "x", 100);
        a.state.notes.insert("never".into(), Item::new(id, "u1"));
        a.db.delete_note(id).unwrap();
        a.sync(&server, 100_000);
        assert!(a.state.notes.is_empty());
        assert!(server.notes.borrow().is_empty());
    }

    #[test]
    fn links_a_twin_instead_of_duplicating_it() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        a.db.add_note("Same", "body", 100);
        a.sync(&server, 100_000);
        // B already has the very same note, never synced (say, signed in again).
        let twin = b.db.add_note("Same", "body", 90);
        b.sync(&server, 110_000);
        assert_eq!(b.db.notes.len(), 1);
        assert_eq!(b.state.notes.values().next().unwrap().local_id, twin);
    }

    #[test]
    fn meetings_go_up_with_their_transcript_once() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        let id = a.db.add_meeting("Launch", "done");
        let note = a.db.add_note("Notes", "from the launch", 100);
        a.db.notes.iter_mut().find(|n| n.id == note).unwrap().meeting_id = Some(id);
        a.sync(&server, 500_000);
        let remote = server.meetings.borrow()[0].1.clone();
        assert_eq!(remote.segments.as_ref().map(|s| s.len()), Some(1));
        assert_eq!(remote.started_at, 1_000_000);
        // The note points at the meeting by its server id.
        assert_eq!(server.notes.borrow()[0].1.meeting_id.as_deref(), Some(remote.id.as_str()));

        b.sync(&server, 510_000);
        assert_eq!(b.db.meetings.len(), 1);
        let (m, segments) = &b.db.meetings[0];
        assert_eq!((m.title.as_str(), m.started_at, m.ended_at, segments.len()), ("Launch", 1000, Some(1600), 1));
        assert_eq!(b.db.notes[0].meeting_id, Some(m.id));

        // A rename goes up without the segments.
        a.db.meetings[0].0.title = "Launch v2".into();
        a.sync(&server, 520_000);
        b.sync(&server, 530_000);
        assert_eq!(b.db.meetings[0].0.title, "Launch v2");
        assert_eq!(b.db.meetings[0].1.len(), 1);
    }

    #[test]
    fn the_meeting_being_recorded_stays_here() {
        let server = Server::new("u1");
        let mut a = Device::new("a");
        let live = a.db.add_meeting("Live", "recording");
        let other = a.db.add_meeting("Being finished", "processing");
        a.sync_recording(&server, 100_000, Some(other));
        assert!(server.meetings.borrow().is_empty());
        let _ = live;
    }

    #[test]
    fn meeting_deletions_travel_too() {
        let server = Server::new("u1");
        let (mut a, mut b) = (Device::new("a"), Device::new("b"));
        let id = a.db.add_meeting("Launch", "done");
        a.sync(&server, 100_000);
        b.sync(&server, 100_000);
        a.db.delete_meeting(id).unwrap();
        a.sync(&server, 200_000);
        assert!(server.meetings.borrow()[0].1.deleted);
        assert!(b.sync(&server, 210_000).meetings_changed);
        assert!(b.db.meetings.is_empty());
    }

    #[test]
    fn a_teammates_items_are_read_only() {
        let server = Server::new("u1");
        let mut a = Device::new("a");
        server.put_note(RemoteNote {
            id: "theirs".into(),
            user_id: "u2".into(),
            shared_with_team_id: Some("t".into()),
            visibility: "team".into(),
            created_at: 1000,
            updated_at: 2000,
            title: "Shared".into(),
            body_md: "from a teammate".into(),
            source: "quick".into(),
            meeting_id: None,
            tags_json: "[\"x\"]".into(),
            pinned: false,
            deleted: false,
        });
        a.sync(&server, 100_000);
        let item = &a.state.notes["theirs"];
        assert_eq!((item.owner.as_str(), item.team_id.as_deref()), ("u2", Some("t")));
        assert_eq!(a.db.notes[0].tags, vec!["x".to_string()]);
        // Edited here, it isn't pushed: only the owner can change it.
        let local = a.db.notes[0].id;
        a.db.edit(local, "mine now?", 5000);
        let pushes = *server.pushes.borrow();
        a.sync(&server, 110_000);
        assert_eq!(*server.pushes.borrow(), pushes);
    }

    #[test]
    fn sharing_goes_up_with_the_team() {
        let server = Server::new("u1");
        let mut a = Device::new("a");
        let id = a.db.add_note("Plan", "v1", 100);
        a.sync(&server, 100_000);
        let key = a.state.note_id(id).unwrap();
        let item = a.state.notes.get_mut(&key).unwrap();
        item.team_id = Some("t".into());
        item.fingerprint.clear();
        a.sync(&server, 110_000);
        let remote = server.note_by(&key).unwrap();
        assert_eq!((remote.visibility.as_str(), remote.shared_with_team_id.as_deref(), remote.updated_at), ("team", Some("t"), 100_001));
    }
}
