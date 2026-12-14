// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Quick notes and meeting transcripts, in SQLite next to the dictation
//! history. Notes, meeting titles and summaries, and transcript segments are
//! all indexed with FTS5 so one search box finds any of them.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub use rusqlite::{Error, Result};

mod sync;
pub use sync::{MeetingImport, SegmentImport};

/// Speaker label for audio from the user's microphone.
pub const SPEAKER_ME: &str = "me";
/// Speaker label for audio the computer played: everyone else on the call.
pub const SPEAKER_OTHERS: &str = "others";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteSource {
    /// Typed or dictated into the floating note bar.
    Quick,
    /// Jotted down during a meeting.
    Meeting,
    /// Saved from a regular dictation.
    Dictation,
}

impl NoteSource {
    pub fn as_str(self) -> &'static str {
        match self {
            NoteSource::Quick => "quick",
            NoteSource::Meeting => "meeting",
            NoteSource::Dictation => "dictation",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "meeting" => NoteSource::Meeting,
            "dictation" => NoteSource::Dictation,
            _ => NoteSource::Quick,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeetingStatus {
    Recording,
    /// Recording stopped; the summary isn't written yet.
    Processing,
    Done,
}

impl MeetingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MeetingStatus::Recording => "recording",
            MeetingStatus::Processing => "processing",
            MeetingStatus::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "recording" => MeetingStatus::Recording,
            "processing" => MeetingStatus::Processing,
            _ => MeetingStatus::Done,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub title: String,
    pub body_md: String,
    pub source: NoteSource,
    pub meeting_id: Option<i64>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

/// The editable part of a note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoteDraft {
    pub title: String,
    pub body_md: String,
    pub source: NoteSource,
    pub meeting_id: Option<i64>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

impl Default for NoteDraft {
    fn default() -> Self {
        NoteDraft { title: String::new(), body_md: String::new(), source: NoteSource::Quick, meeting_id: None, tags: vec![], pinned: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionItem {
    /// Only set when the transcript says who.
    pub owner: Option<String>,
    pub task: String,
    /// Only set when the transcript says when, in the words used.
    pub due: Option<String>,
    #[serde(default)]
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meeting {
    pub id: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub participants: Vec<String>,
    pub status: MeetingStatus,
    pub summary_md: Option<String>,
    pub action_items: Vec<ActionItem>,
    /// The timestamped transcript as Markdown, frozen when recording stops.
    pub raw_transcript_md: Option<String>,
    /// What the user typed on the meeting's pad. Theirs alone: it feeds the
    /// summary but isn't shared or synced.
    #[serde(default)]
    pub notes_md: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub id: i64,
    pub meeting_id: i64,
    /// Offsets from the start of the meeting.
    pub started_ms: i64,
    pub ended_ms: i64,
    /// [`SPEAKER_ME`], [`SPEAKER_OTHERS`], or a name.
    pub speaker: String,
    /// Exactly what the speech engine heard.
    pub raw: String,
    /// After the filler filter and vocabulary fixes. Never rewritten by a model.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HitKind {
    Note,
    Meeting,
    Segment,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub kind: HitKind,
    pub note_id: Option<i64>,
    /// Set for meeting and segment hits.
    pub meeting_id: Option<i64>,
    pub segment_id: Option<i64>,
    /// The note's or meeting's title.
    pub title: String,
    /// Matching text with matched terms wrapped in `**`.
    pub snippet: String,
    /// When the note was last edited or the meeting started.
    pub at: i64,
    /// Where in the meeting a segment hit was said.
    pub started_ms: Option<i64>,
    /// BM25 score; lower is better.
    pub rank: f64,
}

pub struct NotesStore {
    conn: Connection,
}

const NOTE_COLUMNS: &str = "id, created_at, updated_at, title, body_md, source, meeting_id, tags_json, pinned";
const MEETING_COLUMNS: &str =
    "id, started_at, ended_at, title, calendar_event_id, participants_json, status, summary_md, action_items_json, raw_transcript_md, notes_md";
const SEGMENT_COLUMNS: &str = "id, meeting_id, started_ms, ended_ms, speaker, raw, text";

impl NotesStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;

             CREATE TABLE IF NOT EXISTS meetings (
                 id                INTEGER PRIMARY KEY,
                 started_at        INTEGER NOT NULL,
                 ended_at          INTEGER,
                 title             TEXT NOT NULL,
                 calendar_event_id TEXT,
                 participants_json TEXT NOT NULL DEFAULT '[]',
                 status            TEXT NOT NULL CHECK (status IN ('recording', 'processing', 'done')),
                 summary_md        TEXT,
                 action_items_json TEXT,
                 raw_transcript_md TEXT,
                 notes_md          TEXT
             );
             CREATE INDEX IF NOT EXISTS meetings_started ON meetings (started_at);

             CREATE TABLE IF NOT EXISTS segments (
                 id         INTEGER PRIMARY KEY,
                 meeting_id INTEGER NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
                 started_ms INTEGER NOT NULL,
                 ended_ms   INTEGER NOT NULL,
                 speaker    TEXT NOT NULL,
                 raw        TEXT NOT NULL,
                 text       TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS segments_meeting ON segments (meeting_id, started_ms);

             -- Names the user gave far-side voices while a meeting is being
             -- recorded, so what's still to come gets them too. Names only:
             -- nothing about how anyone sounds is ever stored. Emptied when
             -- the meeting finishes, by which time the names are in segments.
             CREATE TABLE IF NOT EXISTS speaker_names (
                 meeting_id INTEGER NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
                 label      TEXT NOT NULL,
                 name       TEXT NOT NULL,
                 PRIMARY KEY (meeting_id, label)
             );

             CREATE TABLE IF NOT EXISTS notes (
                 id         INTEGER PRIMARY KEY,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 title      TEXT NOT NULL,
                 body_md    TEXT NOT NULL,
                 source     TEXT NOT NULL CHECK (source IN ('quick', 'meeting', 'dictation')),
                 -- A note outlives the meeting it was taken in.
                 meeting_id INTEGER REFERENCES meetings (id) ON DELETE SET NULL,
                 tags_json  TEXT NOT NULL DEFAULT '[]',
                 pinned     INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS notes_updated ON notes (updated_at);

             -- External-content FTS tables, kept in sync by the triggers below.
             CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
                 title, body_md, content = 'notes', content_rowid = 'id', tokenize = 'porter unicode61 remove_diacritics 2'
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS meetings_fts USING fts5(
                 title, summary_md, content = 'meetings', content_rowid = 'id', tokenize = 'porter unicode61 remove_diacritics 2'
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
                 text, content = 'segments', content_rowid = 'id', tokenize = 'porter unicode61 remove_diacritics 2'
             );

             CREATE TRIGGER IF NOT EXISTS notes_ai AFTER INSERT ON notes BEGIN
                 INSERT INTO notes_fts (rowid, title, body_md) VALUES (new.id, new.title, new.body_md);
             END;
             CREATE TRIGGER IF NOT EXISTS notes_ad AFTER DELETE ON notes BEGIN
                 INSERT INTO notes_fts (notes_fts, rowid, title, body_md) VALUES ('delete', old.id, old.title, old.body_md);
             END;
             CREATE TRIGGER IF NOT EXISTS notes_au AFTER UPDATE OF title, body_md ON notes BEGIN
                 INSERT INTO notes_fts (notes_fts, rowid, title, body_md) VALUES ('delete', old.id, old.title, old.body_md);
                 INSERT INTO notes_fts (rowid, title, body_md) VALUES (new.id, new.title, new.body_md);
             END;

             CREATE TRIGGER IF NOT EXISTS meetings_ai AFTER INSERT ON meetings BEGIN
                 INSERT INTO meetings_fts (rowid, title, summary_md) VALUES (new.id, new.title, new.summary_md);
             END;
             CREATE TRIGGER IF NOT EXISTS meetings_ad AFTER DELETE ON meetings BEGIN
                 INSERT INTO meetings_fts (meetings_fts, rowid, title, summary_md) VALUES ('delete', old.id, old.title, old.summary_md);
             END;
             CREATE TRIGGER IF NOT EXISTS meetings_au AFTER UPDATE OF title, summary_md ON meetings BEGIN
                 INSERT INTO meetings_fts (meetings_fts, rowid, title, summary_md) VALUES ('delete', old.id, old.title, old.summary_md);
                 INSERT INTO meetings_fts (rowid, title, summary_md) VALUES (new.id, new.title, new.summary_md);
             END;

             CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
                 INSERT INTO segments_fts (rowid, text) VALUES (new.id, new.text);
             END;
             CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
                 INSERT INTO segments_fts (segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
             END;
             CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE OF text ON segments BEGIN
                 INSERT INTO segments_fts (segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
                 INSERT INTO segments_fts (rowid, text) VALUES (new.id, new.text);
             END;",
        )?;
        // Databases from before the meeting pad don't have its column.
        let has_notes = conn.prepare("SELECT 1 FROM pragma_table_info('meetings') WHERE name = 'notes_md'")?.exists([])?;
        if !has_notes {
            conn.execute("ALTER TABLE meetings ADD COLUMN notes_md TEXT", [])?;
        }
        Ok(NotesStore { conn })
    }

    // Notes

    pub fn create_note(&self, draft: &NoteDraft) -> Result<Note> {
        let now = now();
        self.conn.execute(
            "INSERT INTO notes (created_at, updated_at, title, body_md, source, meeting_id, tags_json, pinned)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now, draft.title, draft.body_md, draft.source.as_str(), draft.meeting_id, to_json(&draft.tags), draft.pinned],
        )?;
        self.note(self.conn.last_insert_rowid())?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    /// Replace a note's contents. Fails with `QueryReturnedNoRows` if it's gone.
    pub fn update_note(&self, id: i64, draft: &NoteDraft) -> Result<Note> {
        let changed = self.conn.execute(
            "UPDATE notes SET updated_at = ?2, title = ?3, body_md = ?4, source = ?5, meeting_id = ?6, tags_json = ?7, pinned = ?8
             WHERE id = ?1",
            params![id, now(), draft.title, draft.body_md, draft.source.as_str(), draft.meeting_id, to_json(&draft.tags), draft.pinned],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.note(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn delete_note(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM notes WHERE id = ?1", [id])? > 0)
    }

    pub fn note(&self, id: i64) -> Result<Option<Note>> {
        self.conn.query_row(&format!("SELECT {NOTE_COLUMNS} FROM notes WHERE id = ?1"), [id], row_to_note).optional()
    }

    /// Pinned notes first, then most recently edited.
    pub fn notes(&self, limit: usize) -> Result<Vec<Note>> {
        let mut stmt =
            self.conn.prepare(&format!("SELECT {NOTE_COLUMNS} FROM notes ORDER BY pinned DESC, updated_at DESC, id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit as i64], row_to_note)?;
        rows.collect()
    }

    // Meetings

    pub fn start_meeting(&self, title: &str, calendar_event_id: Option<&str>, participants: &[String]) -> Result<Meeting> {
        self.conn.execute(
            "INSERT INTO meetings (started_at, title, calendar_event_id, participants_json, status) VALUES (?1, ?2, ?3, ?4, 'recording')",
            params![now(), title, calendar_event_id, to_json(participants)],
        )?;
        self.meeting_row(self.conn.last_insert_rowid())?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn append_segment(&self, meeting_id: i64, started_ms: i64, ended_ms: i64, speaker: &str, raw: &str, text: &str) -> Result<Segment> {
        self.conn.execute(
            "INSERT INTO segments (meeting_id, started_ms, ended_ms, speaker, raw, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![meeting_id, started_ms, ended_ms, speaker, raw, text],
        )?;
        Ok(Segment {
            id: self.conn.last_insert_rowid(),
            meeting_id,
            started_ms,
            ended_ms,
            speaker: speaker.to_string(),
            raw: raw.to_string(),
            text: text.to_string(),
        })
    }

    /// Change who a segment is attributed to.
    pub fn set_segment_speaker(&self, id: i64, speaker: &str) -> Result<()> {
        self.conn.execute("UPDATE segments SET speaker = ?2 WHERE id = ?1", params![id, speaker])?;
        Ok(())
    }

    /// Take a segment out of its meeting's transcript.
    pub fn delete_segment(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM segments WHERE id = ?1", [id])? > 0)
    }

    /// Replace one segment with several that cover the same time, for when
    /// it turns out more than one person spoke in it. The first part keeps
    /// the segment's id. Each part is (started_ms, ended_ms, speaker, raw, text).
    pub fn split_segment(&self, id: i64, parts: &[(i64, i64, String, String, String)]) -> Result<Vec<Segment>> {
        let Some((first, rest)) = parts.split_first() else { return Ok(Vec::new()) };
        let meeting_id: i64 = self.conn.query_row("SELECT meeting_id FROM segments WHERE id = ?1", [id], |r| r.get(0))?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE segments SET started_ms = ?2, ended_ms = ?3, speaker = ?4, raw = ?5, text = ?6 WHERE id = ?1",
            params![id, first.0, first.1, first.2, first.3, first.4],
        )?;
        let mut segments = vec![Segment {
            id,
            meeting_id,
            started_ms: first.0,
            ended_ms: first.1,
            speaker: first.2.clone(),
            raw: first.3.clone(),
            text: first.4.clone(),
        }];
        for part in rest {
            tx.execute(
                "INSERT INTO segments (meeting_id, started_ms, ended_ms, speaker, raw, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![meeting_id, part.0, part.1, part.2, part.3, part.4],
            )?;
            segments.push(Segment {
                id: tx.last_insert_rowid(),
                meeting_id,
                started_ms: part.0,
                ended_ms: part.1,
                speaker: part.2.clone(),
                raw: part.3.clone(),
                text: part.4.clone(),
            });
        }
        tx.commit()?;
        Ok(segments)
    }

    /// Stop recording: set the end time, freeze the transcript, and mark the
    /// meeting as waiting for its summary.
    pub fn finish_meeting(&self, id: i64) -> Result<Meeting> {
        self.conn.execute("DELETE FROM speaker_names WHERE meeting_id = ?1", [id])?;
        let transcript = transcript_markdown(&self.segments(id)?);
        let changed = self.conn.execute(
            "UPDATE meetings SET ended_at = COALESCE(ended_at, ?2), status = 'processing', raw_transcript_md = ?3 WHERE id = ?1",
            params![id, now(), transcript],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.meeting_row(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn set_summary(&self, id: i64, summary_md: &str, action_items: &[ActionItem]) -> Result<Meeting> {
        let changed = self.conn.execute(
            "UPDATE meetings SET summary_md = ?2, action_items_json = ?3, status = 'done' WHERE id = ?1",
            params![id, summary_md, to_json(action_items)],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.meeting_row(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    /// Replace the meeting's pad. Empty clears it.
    pub fn set_meeting_notes(&self, id: i64, notes_md: &str) -> Result<()> {
        let notes = Some(notes_md).filter(|n| !n.trim().is_empty());
        let changed = self.conn.execute("UPDATE meetings SET notes_md = ?2 WHERE id = ?1", params![id, notes])?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        Ok(())
    }

    pub fn rename_meeting(&self, id: i64, title: &str) -> Result<Meeting> {
        let changed = self.conn.execute("UPDATE meetings SET title = ?2 WHERE id = ?1", params![id, title])?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.meeting_row(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn set_participants(&self, id: i64, participants: &[String]) -> Result<Meeting> {
        let changed = self.conn.execute("UPDATE meetings SET participants_json = ?2 WHERE id = ?1", params![id, to_json(participants)])?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.meeting_row(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    /// Attach the calendar event a meeting turned out to be, found after it
    /// started. The event's attendees go on the meeting only when nobody is
    /// on it yet, so names the user typed are never replaced. Its title
    /// replaces the meeting's only while the meeting still has
    /// `placeholder_title`, the one it was given for want of a better; a
    /// title the user typed stays.
    pub fn attach_calendar_event(
        &self,
        id: i64,
        event_id: &str,
        event_title: &str,
        attendees: &[String],
        placeholder_title: Option<&str>,
    ) -> Result<Meeting> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute("UPDATE meetings SET calendar_event_id = ?2 WHERE id = ?1", params![id, event_id])?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        if !attendees.is_empty() {
            tx.execute(
                "UPDATE meetings SET participants_json = ?2 WHERE id = ?1 AND participants_json IN ('[]', '')",
                params![id, to_json(attendees)],
            )?;
        }
        let event_title = event_title.trim();
        if let (Some(placeholder), false) = (placeholder_title, event_title.is_empty()) {
            tx.execute("UPDATE meetings SET title = ?3 WHERE id = ?1 AND title = ?2", params![id, placeholder, event_title])?;
        }
        tx.commit()?;
        self.meeting_row(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    /// Names the user gave voices in a meeting still being recorded, as
    /// label ("Speaker 2") → name.
    pub fn speaker_names(&self, meeting_id: i64) -> Result<BTreeMap<String, String>> {
        let mut stmt = self.conn.prepare("SELECT label, name FROM speaker_names WHERE meeting_id = ?1")?;
        let rows = stmt.query_map([meeting_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Call everything `from` said in a meeting `to` instead: every segment,
    /// and while it's being recorded, everything that voice says from now
    /// on. In a finished meeting the saved transcript, the summary and
    /// action-item owners follow. Returns how many segments changed. Fails
    /// with `QueryReturnedNoRows` if there's no such meeting.
    pub fn rename_speaker(&self, meeting_id: i64, from: &str, to: &str) -> Result<usize> {
        let meeting = self.meeting_row(meeting_id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        if from == to {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let changed =
            tx.execute("UPDATE segments SET speaker = ?3 WHERE meeting_id = ?1 AND speaker = ?2", params![meeting_id, from, to])?;
        if meeting.status == MeetingStatus::Recording {
            // `from` is a voice's own label, or a name it was given earlier.
            tx.execute("UPDATE speaker_names SET name = ?3 WHERE meeting_id = ?1 AND name = ?2", params![meeting_id, from, to])?;
            tx.execute(
                "INSERT OR REPLACE INTO speaker_names (meeting_id, label, name) VALUES (?1, ?2, ?3)",
                params![meeting_id, from, to],
            )?;
        } else {
            let (old, new) = (speaker_label(from), speaker_label(to));
            let summary = meeting.summary_md.as_deref().map(|s| replace_word(s, old, new));
            let mut items = meeting.action_items.clone();
            for item in items.iter_mut() {
                if item.owner.as_deref() == Some(old) {
                    item.owner = Some(new.to_string());
                }
            }
            let transcript = match meeting.raw_transcript_md {
                Some(_) => {
                    let mut stmt =
                        tx.prepare(&format!("SELECT {SEGMENT_COLUMNS} FROM segments WHERE meeting_id = ?1 ORDER BY started_ms, id"))?;
                    let segments = stmt.query_map([meeting_id], row_to_segment)?.collect::<Result<Vec<_>>>()?;
                    Some(transcript_markdown(&segments))
                }
                None => None,
            };
            tx.execute(
                "UPDATE meetings SET summary_md = ?2, action_items_json = ?3, raw_transcript_md = ?4 WHERE id = ?1",
                params![meeting_id, summary, to_json(&items), transcript],
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Tick an action item off, or back on. `index` is its position in
    /// `action_items`. Fails with `QueryReturnedNoRows` if the meeting or the
    /// item doesn't exist.
    pub fn set_action_item_done(&self, id: i64, index: usize, done: bool) -> Result<Meeting> {
        let mut meeting = self.meeting_row(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let item = meeting.action_items.get_mut(index).ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        item.done = done;
        self.conn.execute("UPDATE meetings SET action_items_json = ?2 WHERE id = ?1", params![id, to_json(&meeting.action_items)])?;
        Ok(meeting)
    }

    /// Meetings still marked as recording when the app starts were cut off
    /// by a crash or quit. Finish them so they can be summarized; the end
    /// time is the last thing anyone said.
    pub fn recover_interrupted(&self) -> Result<Vec<i64>> {
        let ids: Vec<i64> = {
            let mut stmt = self.conn.prepare("SELECT id FROM meetings WHERE status = 'recording'")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<Result<_>>()?
        };
        for &id in &ids {
            self.conn.execute(
                "UPDATE meetings SET ended_at = started_at + COALESCE((SELECT MAX(ended_ms) FROM segments WHERE meeting_id = ?1), 0) / 1000
                 WHERE id = ?1",
                [id],
            )?;
            self.finish_meeting(id)?;
        }
        Ok(ids)
    }

    pub fn recent_meetings(&self, limit: usize) -> Result<Vec<Meeting>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {MEETING_COLUMNS} FROM meetings ORDER BY started_at DESC, id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit as i64], row_to_meeting)?;
        rows.collect()
    }

    /// A meeting and its transcript segments in order.
    pub fn meeting(&self, id: i64) -> Result<Option<(Meeting, Vec<Segment>)>> {
        match self.meeting_row(id)? {
            Some(m) => Ok(Some((m, self.segments(id)?))),
            None => Ok(None),
        }
    }

    pub fn segments(&self, meeting_id: i64) -> Result<Vec<Segment>> {
        let mut stmt =
            self.conn.prepare(&format!("SELECT {SEGMENT_COLUMNS} FROM segments WHERE meeting_id = ?1 ORDER BY started_ms, id"))?;
        let rows = stmt.query_map([meeting_id], row_to_segment)?;
        rows.collect()
    }

    /// Delete a meeting and its transcript. Notes taken in it are kept.
    pub fn delete_meeting(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM meetings WHERE id = ?1", [id])? > 0)
    }

    pub(crate) fn meeting_row(&self, id: i64) -> Result<Option<Meeting>> {
        self.conn.query_row(&format!("SELECT {MEETING_COLUMNS} FROM meetings WHERE id = ?1"), [id], row_to_meeting).optional()
    }

    /// The whole meeting as one Markdown document: title, date and
    /// participants, the summary with its action items, then the transcript.
    pub fn export_meeting_markdown(&self, id: i64) -> Result<String> {
        let (m, segments) = self.meeting(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let mut out = String::new();
        let title = if m.title.trim().is_empty() { "Meeting" } else { m.title.trim() };
        out.push_str(&format!("# {title}\n\n"));

        let mut when = local_time(m.started_at).map(|t| t.format("%A %-d %B %Y, %H:%M").to_string()).unwrap_or_default();
        if let Some(end) = m.ended_at.and_then(local_time) {
            when.push_str(&format!("–{}", end.format("%H:%M")));
        }
        // Trailing double spaces keep these as separate lines in Markdown.
        out.push_str(&format!("**Date:** {when}  \n"));
        if !m.participants.is_empty() {
            out.push_str(&format!("**Participants:** {}  \n", m.participants.join(", ")));
        }
        out.push('\n');

        // The stored action items know what's been ticked off since the
        // summary was written, so they replace the summary's own list.
        let summary = m.summary_md.as_deref().unwrap_or("");
        let summary = if m.action_items.is_empty() { summary.trim().to_string() } else { without_section(summary, "action item") };
        if !summary.is_empty() {
            out.push_str(&summary);
            out.push_str("\n\n");
        }
        if let Some(notes) = m.notes_md.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            out.push_str(&format!("## My notes\n\n{notes}\n\n"));
        }
        if !m.action_items.is_empty() {
            out.push_str("## Action items\n");
            for item in &m.action_items {
                out.push_str(&format!("- [{}] ", if item.done { "x" } else { " " }));
                if let Some(owner) = &item.owner {
                    out.push_str(&format!("{owner}: "));
                }
                out.push_str(&item.task);
                if let Some(due) = &item.due {
                    out.push_str(&format!(" ({due})"));
                }
                out.push('\n');
            }
            out.push('\n');
        }

        out.push_str("## Transcript\n\n");
        for line in transcript_markdown(&segments).lines() {
            out.push_str(line);
            out.push_str("  \n");
        }
        Ok(out)
    }

    // Search

    /// Search notes, meeting titles and summaries, and transcripts. Every
    /// word must match; the last one may be a prefix, so results show up
    /// while the user is still typing.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_with(query, limit, false)
    }

    /// The same search, but each meeting once, at its best match (its title
    /// and summary, or its best transcript line), before the limit is
    /// applied: a meeting that says the word a hundred times can't push
    /// every other meeting out. Notes are all kept, even ones taken in a
    /// meeting.
    pub fn search_one_per_meeting(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_with(query, limit, true)
    }

    fn search_with(&self, query: &str, limit: usize, one_per_meeting: bool) -> Result<Vec<SearchHit>> {
        let Some(fts) = fts_query(query) else {
            return Ok(vec![]);
        };
        let limit = limit as i64;
        let mut hits = Vec::new();

        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.meeting_id, n.title, snippet(notes_fts, -1, '**', '**', '…', 16), n.updated_at, bm25(notes_fts, 4.0, 1.0)
             FROM notes_fts JOIN notes n ON n.id = notes_fts.rowid
             WHERE notes_fts MATCH ?1 ORDER BY 6 LIMIT ?2",
        )?;
        for hit in stmt.query_map(params![fts, limit], |r| {
            Ok(SearchHit {
                kind: HitKind::Note,
                note_id: Some(r.get(0)?),
                meeting_id: r.get(1)?,
                segment_id: None,
                title: r.get(2)?,
                snippet: r.get(3)?,
                at: r.get(4)?,
                started_ms: None,
                rank: r.get(5)?,
            })
        })? {
            hits.push(hit?);
        }

        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.title, snippet(meetings_fts, -1, '**', '**', '…', 16), m.started_at, bm25(meetings_fts, 4.0, 1.0)
             FROM meetings_fts JOIN meetings m ON m.id = meetings_fts.rowid
             WHERE meetings_fts MATCH ?1 ORDER BY 5 LIMIT ?2",
        )?;
        for hit in stmt.query_map(params![fts, limit], |r| {
            Ok(SearchHit {
                kind: HitKind::Meeting,
                note_id: None,
                meeting_id: Some(r.get(0)?),
                segment_id: None,
                title: r.get(1)?,
                snippet: r.get(2)?,
                at: r.get(3)?,
                started_ms: None,
                rank: r.get(4)?,
            })
        })? {
            hits.push(hit?);
        }

        // One line per meeting, chosen and capped inside SQLite: grouped by
        // meeting on FTS5's `rank` column (its bm25, which unlike the
        // function may be used under GROUP BY), the bare `s.id` is the line
        // holding the minimum. Only the kept lines get a snippet.
        let best_lines = if one_per_meeting {
            let mut stmt = self.conn.prepare(
                "SELECT s.id, min(segments_fts.rank) FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid
                 WHERE segments_fts MATCH ?1 GROUP BY s.meeting_id ORDER BY 2 LIMIT ?2",
            )?;
            let ids = stmt.query_map(params![fts, limit], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Some(ids)
        } else {
            None
        };
        let mut stmt = self.conn.prepare(if best_lines.is_some() {
            "SELECT s.id, s.meeting_id, m.title, snippet(segments_fts, 0, '**', '**', '…', 16), m.started_at, s.started_ms, bm25(segments_fts)
             FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN meetings m ON m.id = s.meeting_id
             WHERE segments_fts MATCH ?1 AND segments_fts.rowid IN (SELECT value FROM json_each(?3)) ORDER BY 7 LIMIT ?2"
        } else {
            "SELECT s.id, s.meeting_id, m.title, snippet(segments_fts, 0, '**', '**', '…', 16), m.started_at, s.started_ms, bm25(segments_fts)
             FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN meetings m ON m.id = s.meeting_id
             WHERE segments_fts MATCH ?1 AND ?3 IS NULL ORDER BY 7 LIMIT ?2"
        })?;
        let wanted = best_lines.map(|ids| format!("{ids:?}"));
        for hit in stmt.query_map(params![fts, limit, wanted], |r| {
            Ok(SearchHit {
                kind: HitKind::Segment,
                note_id: None,
                meeting_id: Some(r.get(1)?),
                segment_id: Some(r.get(0)?),
                title: r.get(2)?,
                snippet: r.get(3)?,
                at: r.get(4)?,
                started_ms: Some(r.get(5)?),
                rank: r.get(6)?,
            })
        })? {
            hits.push(hit?);
        }

        hits.sort_by(|a, b| a.rank.total_cmp(&b.rank));
        if one_per_meeting {
            // A meeting can match on its title and on its lines: keep the better.
            let mut seen = std::collections::HashSet::new();
            hits.retain(|h| h.kind == HitKind::Note || h.meeting_id.is_none_or(|id| seen.insert(id)));
        }
        hits.truncate(limit as usize);
        // A hit that only matched its title would show the title twice:
        // show the start of the note, or the meeting's first line, instead.
        for hit in &mut hits {
            if hit.kind == HitKind::Segment {
                continue;
            }
            let rest = without_title(&hit.snippet, &hit.title);
            hit.snippet = if rest.is_empty() { self.opening_line(hit)? } else { rest };
        }
        Ok(hits)
    }

    /// The first words of a note's body, or of a meeting's transcript (else
    /// its summary). Empty when there are none: the app shows the date.
    fn opening_line(&self, hit: &SearchHit) -> Result<String> {
        let text: Option<String> = match (hit.kind, hit.note_id, hit.meeting_id) {
            (HitKind::Note, Some(id), _) => {
                self.conn.query_row("SELECT body_md FROM notes WHERE id = ?1", params![id], |r| r.get(0)).optional()?
            }
            (HitKind::Meeting, _, Some(id)) => self
                .conn
                .query_row(
                    "SELECT coalesce((SELECT text FROM segments WHERE meeting_id = ?1 ORDER BY started_ms LIMIT 1),
                                     (SELECT summary_md FROM meetings WHERE id = ?1))",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten(),
            _ => None,
        };
        Ok(text.map(|t| first_words(&t, &hit.title, 120)).unwrap_or_default())
    }
}

/// A snippet line that only repeats the title (match marks and markdown
/// heading or list marks aside).
fn is_just_title(line: &str, title: &str) -> bool {
    let line = bare(line);
    !line.is_empty() && line.eq_ignore_ascii_case(&bare(title))
}

/// A line or title with match marks, heading or tag `#` marks and
/// whitespace off, so `#roadmap` and `# **Roadmap**` compare equal. Other
/// punctuation stays: `-5 °C` is not `5 °C`.
fn bare(text: &str) -> String {
    text.replace("**", "").trim().trim_start_matches(|c: char| c == '#' || c.is_whitespace()).trim().to_string()
}

/// The snippet with lines that only repeat the title taken out, and the
/// blank lines that leaves at the start trimmed. Empty when the title was
/// all there was.
fn without_title(snippet: &str, title: &str) -> String {
    let kept: Vec<&str> = snippet.lines().filter(|l| !is_just_title(l, title)).collect();
    kept.join("\n").trim().to_string()
}

/// The first line with something in it that isn't the title again, shown as
/// written and cut at a word near `max` characters.
fn first_words(text: &str, title: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        // Compared without `#` marks, shown as written.
        .find(|l| !bare(l).is_empty() && !bare(l).eq_ignore_ascii_case(&bare(title)))
        .unwrap_or("");
    if line.chars().count() <= max {
        return line.to_string();
    }
    let cut: String = line.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end())
}

/// Turn what the user typed into an FTS5 query that can't be a syntax
/// error: every word quoted, all required, the last one a prefix.
fn fts_query(input: &str) -> Option<String> {
    let words: Vec<&str> = input.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let (last, rest) = words.split_last()?;
    let mut terms: Vec<String> = rest.iter().map(|w| format!("\"{w}\"")).collect();
    terms.push(format!("\"{last}\"*"));
    Some(terms.join(" "))
}

/// Markdown with one `#` section left out (matched by how its heading
/// starts, ignoring case), trimmed.
fn without_section(md: &str, heading: &str) -> String {
    let mut kept = Vec::new();
    let mut skipping = false;
    for line in md.lines() {
        if line.trim_start().starts_with('#') {
            skipping = line.trim().trim_start_matches('#').trim().to_lowercase().starts_with(heading);
        }
        if !skipping {
            kept.push(line);
        }
    }
    kept.join("\n").trim().to_string()
}

/// `[00:12:34] Me: …` lines, one per segment.
pub fn transcript_markdown(segments: &[Segment]) -> String {
    let mut out = String::new();
    for s in segments.iter().filter(|s| !s.text.trim().is_empty()) {
        out.push_str(&format!("[{}] {}: {}\n", timestamp(s.started_ms), speaker_label(&s.speaker), s.text.trim()));
    }
    out
}

pub fn speaker_label(speaker: &str) -> &str {
    match speaker {
        SPEAKER_ME => "Me",
        SPEAKER_OTHERS => "Others",
        other => other,
    }
}

/// `text` with each whole-word `from` swapped for `to`: "Speaker 1" but
/// not "Speaker 12".
fn replace_word(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_string();
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        out.push_str(&rest[..at]);
        let after = rest[at + from.len()..].chars().next();
        out.push_str(if word(out.chars().last()) || word(after) { from } else { to });
        rest = &rest[at + from.len()..];
    }
    out.push_str(rest);
    out
}

/// Offset into a meeting as `HH:MM:SS`.
pub fn timestamp(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn to_json<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "[]".into())
}

fn from_json<T: for<'de> Deserialize<'de> + Default>(json: Option<String>) -> T {
    json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

fn row_to_note(r: &Row<'_>) -> Result<Note> {
    Ok(Note {
        id: r.get(0)?,
        created_at: r.get(1)?,
        updated_at: r.get(2)?,
        title: r.get(3)?,
        body_md: r.get(4)?,
        source: NoteSource::parse(&r.get::<_, String>(5)?),
        meeting_id: r.get(6)?,
        tags: from_json(r.get(7)?),
        pinned: r.get(8)?,
    })
}

fn row_to_meeting(r: &Row<'_>) -> Result<Meeting> {
    Ok(Meeting {
        id: r.get(0)?,
        started_at: r.get(1)?,
        ended_at: r.get(2)?,
        title: r.get(3)?,
        calendar_event_id: r.get(4)?,
        participants: from_json(r.get(5)?),
        status: MeetingStatus::parse(&r.get::<_, String>(6)?),
        summary_md: r.get(7)?,
        action_items: from_json(r.get(8)?),
        raw_transcript_md: r.get(9)?,
        notes_md: r.get(10)?,
    })
}

fn row_to_segment(r: &Row<'_>) -> Result<Segment> {
    Ok(Segment {
        id: r.get(0)?,
        meeting_id: r.get(1)?,
        started_ms: r.get(2)?,
        ended_ms: r.get(3)?,
        speaker: r.get(4)?,
        raw: r.get(5)?,
        text: r.get(6)?,
    })
}

fn local_time(unix: i64) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::from_timestamp(unix, 0).map(|t| t.with_timezone(&chrono::Local))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quick(title: &str, body: &str) -> NoteDraft {
        NoteDraft { title: title.into(), body_md: body.into(), ..Default::default() }
    }

    fn meeting_with_segments(store: &NotesStore) -> Meeting {
        let m = store.start_meeting("Tamvo launch sync", Some("evt-1"), &["Priya".into(), "Sam".into()]).unwrap();
        store.append_segment(m.id, 0, 4_000, SPEAKER_ME, "um so the launch is friday", "So the launch is Friday").unwrap();
        store
            .append_segment(m.id, 754_000, 760_000, SPEAKER_OTHERS, "i'll draft the release notes", "I'll draft the release notes")
            .unwrap();
        m
    }

    #[test]
    fn a_calendar_event_found_late_fills_in_only_what_the_user_left() {
        let store = NotesStore::in_memory().unwrap();
        let ana = vec!["Ana".to_string()];
        let invite = vec!["Priya".to_string(), "Sam".to_string()];

        // Started with nothing: the event fills it all in.
        let m = store.start_meeting("Meeting Nov 30, 2026 at 9:58 AM", None, &[]).unwrap();
        let m = store.attach_calendar_event(m.id, "evt-9", "Weekly sync", &invite, Some("Meeting Nov 30, 2026 at 9:58 AM")).unwrap();
        assert_eq!(
            (m.calendar_event_id.as_deref(), m.title.as_str(), m.participants.clone()),
            (Some("evt-9"), "Weekly sync", invite.clone())
        );

        // A typed title and typed names stay.
        let m = store.start_meeting("Hiring chat", None, &ana).unwrap();
        let m = store.attach_calendar_event(m.id, "evt-10", "Interview loop", &invite, Some("Meeting Nov 30, 2026 at 9:58 AM")).unwrap();
        assert_eq!(
            (m.calendar_event_id.as_deref(), m.title.as_str(), m.participants.clone()),
            (Some("evt-10"), "Hiring chat", ana.clone())
        );

        // No placeholder means the title was typed; an event without
        // attendees or a title leaves those alone.
        let m = store.start_meeting("Meeting", None, &[]).unwrap();
        let m = store.attach_calendar_event(m.id, "evt-11", "Standup", &invite, None).unwrap();
        assert_eq!(m.title, "Meeting");
        let m = store.start_meeting("Meeting X", None, &[]).unwrap();
        let m = store.attach_calendar_event(m.id, "evt-12", "  ", &[], Some("Meeting X")).unwrap();
        assert_eq!((m.title.as_str(), m.participants.len()), ("Meeting X", 0));

        assert!(matches!(store.attach_calendar_event(9999, "evt", "T", &[], None), Err(rusqlite::Error::QueryReturnedNoRows)));
    }

    #[test]
    fn a_database_from_before_the_pad_gains_its_column() {
        let dir = std::env::temp_dir().join(format!("fnspeak-pad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.db");
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE meetings (
                     id INTEGER PRIMARY KEY, started_at INTEGER NOT NULL, ended_at INTEGER, title TEXT NOT NULL,
                     calendar_event_id TEXT, participants_json TEXT NOT NULL DEFAULT '[]',
                     status TEXT NOT NULL CHECK (status IN ('recording', 'processing', 'done')),
                     summary_md TEXT, action_items_json TEXT, raw_transcript_md TEXT);
                 INSERT INTO meetings (started_at, title, status) VALUES (1700000000, 'Old one', 'done');",
            )
            .unwrap();
        }
        let store = NotesStore::open(&path).unwrap();
        let (old, _) = store.meeting(1).unwrap().unwrap();
        assert_eq!((old.title.as_str(), old.notes_md), ("Old one", None));
        store.set_meeting_notes(1, "Remember the budget").unwrap();
        assert_eq!(store.meeting(1).unwrap().unwrap().0.notes_md.as_deref(), Some("Remember the budget"));
        assert!(store.export_meeting_markdown(1).unwrap().contains("## My notes\n\nRemember the budget\n"));
        // Opening it again doesn't try to add the column twice.
        drop(store);
        NotesStore::open(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn note_crud() {
        let store = NotesStore::in_memory().unwrap();
        let a = store.create_note(&quick("Groceries", "milk, eggs")).unwrap();
        let b = store.create_note(&NoteDraft { tags: vec!["work".into()], pinned: true, ..quick("Standup", "ship the build") }).unwrap();
        assert_eq!(b.tags, vec!["work".to_string()]);
        assert_eq!(store.notes(10).unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), vec![b.id, a.id]);

        let updated = store.update_note(a.id, &quick("Groceries", "milk, eggs, bread")).unwrap();
        assert_eq!(updated.body_md, "milk, eggs, bread");
        assert_eq!(updated.created_at, a.created_at);
        assert!(store.delete_note(a.id).unwrap());
        assert!(!store.delete_note(a.id).unwrap());
        assert!(store.update_note(a.id, &quick("x", "y")).is_err());
        assert_eq!(store.notes(10).unwrap().len(), 1);
    }

    #[test]
    fn search_tracks_note_edits() {
        let store = NotesStore::in_memory().unwrap();
        let n = store.create_note(&quick("Ideas", "try pgvector for search")).unwrap();
        assert_eq!(store.search("pgvector", 10).unwrap()[0].note_id, Some(n.id));
        // Prefix matching on the last word, stemming on the rest.
        assert_eq!(store.search("pgvec", 10).unwrap().len(), 1);
        assert_eq!(store.search("searching pgvector", 10).unwrap().len(), 1);

        store.update_note(n.id, &quick("Ideas", "try sqlite for search")).unwrap();
        assert!(store.search("pgvector", 10).unwrap().is_empty());
        assert_eq!(store.search("sqlite", 10).unwrap().len(), 1);
        store.delete_note(n.id).unwrap();
        assert!(store.search("sqlite", 10).unwrap().is_empty());
    }

    #[test]
    fn search_mixes_notes_meetings_and_segments() {
        let store = NotesStore::in_memory().unwrap();
        let m = meeting_with_segments(&store);
        store.create_note(&quick("Release notes", "remember the changelog")).unwrap();

        let hits = store.search("release notes", 10).unwrap();
        let kinds: Vec<HitKind> = hits.iter().map(|h| h.kind).collect();
        assert!(kinds.contains(&HitKind::Note) && kinds.contains(&HitKind::Segment));
        let seg = hits.iter().find(|h| h.kind == HitKind::Segment).unwrap();
        assert_eq!((seg.meeting_id, seg.started_ms, seg.title.as_str()), (Some(m.id), Some(754_000), "Tamvo launch sync"));
        assert!(seg.snippet.contains("**release**"));

        assert_eq!(store.search("tamvo", 10).unwrap()[0].kind, HitKind::Meeting);
        assert!(store.search("  \"*(", 10).unwrap().is_empty());
    }

    #[test]
    fn search_one_per_meeting_keeps_other_meetings_past_the_cap() {
        let store = NotesStore::in_memory().unwrap();
        // One meeting says the word far more often than the cap...
        let chatty = store.start_meeting("Pricing review", None, &[]).unwrap();
        for i in 0..60 {
            store.append_segment(chatty.id, i * 1000, i * 1000 + 900, "Me", "x", "pricing again").unwrap();
        }
        // ...and two others say it once.
        let quiet = store.start_meeting("Standup", None, &[]).unwrap();
        store.append_segment(quiet.id, 0, 900, "Me", "x", "a word on pricing").unwrap();
        let other = store.start_meeting("Design sync", None, &[]).unwrap();
        store.append_segment(other.id, 0, 900, "Me", "x", "pricing later").unwrap();
        store.create_note(&quick("Pricing ideas", "tiers")).unwrap();

        let hits = store.search_one_per_meeting("pricing", 10).unwrap();
        let mut meetings: Vec<i64> = hits.iter().filter(|h| h.kind != HitKind::Note).filter_map(|h| h.meeting_id).collect();
        let found = meetings.len();
        meetings.sort();
        meetings.dedup();
        assert_eq!(found, meetings.len(), "each meeting once");
        assert_eq!(meetings, vec![chatty.id, quiet.id, other.id]);
        assert_eq!(hits.iter().filter(|h| h.kind == HitKind::Note).count(), 1);
        // Best first, and the cap still holds.
        assert!(hits.windows(2).all(|w| w[0].rank <= w[1].rank));
        assert!(store.search_one_per_meeting("pricing", 2).unwrap().len() <= 2);
        // The plain search still lists every matching line.
        assert_eq!(store.search("pricing", 100).unwrap().iter().filter(|h| h.meeting_id == Some(chatty.id)).count(), 61);
    }

    /// The five items of the earlier "pricing" render: three meetings and
    /// two notes, all found.
    #[test]
    fn search_one_per_meeting_finds_every_meeting_and_note() {
        let store = NotesStore::in_memory().unwrap();
        let review = store.start_meeting("Pricing review", None, &[]).unwrap();
        store.append_segment(review.id, 1000, 5000, "Alex", "x", "Pricing for teams should start lower.").unwrap();
        store.append_segment(review.id, 6000, 9000, "Sam", "x", "If pricing drops we need a usage cap.").unwrap();
        let launch = store.start_meeting("Launch sync", None, &[]).unwrap();
        store.append_segment(launch.id, 1000, 5000, "Sam", "x", "Marketing wants pricing on the launch page.").unwrap();
        let crit = store.start_meeting("Design crit", None, &[]).unwrap();
        store.append_segment(crit.id, 1000, 5000, "Jordan", "x", "Keep pricing copy short on the paywall.").unwrap();
        store.create_note(&quick("Follow ups from pricing review", "Send the new pricing table to Sam by Friday.")).unwrap();
        store.create_note(&quick("Pricing ideas", "Starter plan at a lower price, with a usage cap.")).unwrap();
        store.create_note(&quick("Launch checklist", "Record the demo video")).unwrap();

        let hits = store.search_one_per_meeting("pricing", 50).unwrap();
        assert_eq!(hits.len(), 5, "{hits:?}");
        let meetings: std::collections::HashSet<_> = hits.iter().filter(|h| h.kind != HitKind::Note).filter_map(|h| h.meeting_id).collect();
        assert_eq!(meetings, [review.id, launch.id, crit.id].into_iter().collect());
        let mut notes: Vec<_> = hits.iter().filter(|h| h.kind == HitKind::Note).map(|h| h.title.as_str()).collect();
        notes.sort();
        assert_eq!(notes, ["Follow ups from pricing review", "Pricing ideas"]);
    }

    /// A hit that only matched its title shows something else under it.
    #[test]
    fn a_title_only_match_shows_the_opening_line() {
        let store = NotesStore::in_memory().unwrap();
        let review = store.start_meeting("Pricing review", None, &[]).unwrap();
        store.append_segment(review.id, 0, 900, "Alex", "x", "Morning, everyone.").unwrap();
        store.create_note(&quick("Pricing ideas", "# Pricing ideas\n\n- Starter plan at a lower price")).unwrap();
        let empty = store.start_meeting("Pricing chat", None, &[]).unwrap();

        let hits = store.search_one_per_meeting("pricing", 50).unwrap();
        let snippet = |pred: &dyn Fn(&SearchHit) -> bool| hits.iter().find(|h| pred(h)).unwrap().snippet.clone();
        assert_eq!(snippet(&|h| h.meeting_id == Some(review.id)), "Morning, everyone.");
        assert_eq!(snippet(&|h| h.kind == HitKind::Note), "- Starter plan at a lower **price**");
        // Nothing said and no summary: empty, and the app shows the date.
        assert_eq!(snippet(&|h| h.meeting_id == Some(empty.id)), "");
        // A snippet with more than the title is left alone.
        assert!(!is_just_title("**Pricing** review went long", "Pricing review"));
        assert!(is_just_title("**Pricing** review", "Pricing review"));
        assert_eq!(without_title("# **Pricing** review", "Pricing review"), "");
    }

    /// Only `#` marks and whitespace come off before comparing: a note
    /// titled `-5 °C` whose body says `5 °C` shows that line, not nothing.
    #[test]
    fn a_title_keeps_its_other_punctuation() {
        assert!(!is_just_title("5 °C", "-5 °C"));
        assert!(is_just_title("**-5** °C", "-5 °C"));
        assert_eq!(first_words("5 °C", "-5 °C", 120), "5 °C");

        let store = NotesStore::in_memory().unwrap();
        store.create_note(&quick("-5 °C", "5 °C")).unwrap();
        let hits = store.search_one_per_meeting("5", 50).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet.replace("**", ""), "5 °C");
    }

    /// The opening line is shown as written: only the comparison with the
    /// title drops `#` marks, so `-5 °C` and `- buy milk` keep their marks.
    #[test]
    fn the_opening_line_is_shown_as_written() {
        assert_eq!(first_words("-5 °C overnight", "Weather", 120), "-5 °C overnight");
        assert_eq!(first_words("#\n- buy milk", "Errands", 120), "- buy milk");
        assert_eq!(first_words("# Weather\n\n-5 °C overnight", "Weather", 120), "-5 °C overnight");

        let store = NotesStore::in_memory().unwrap();
        store.create_note(&quick("Weather", "-5 °C overnight")).unwrap();
        let hits = store.search_one_per_meeting("weather", 50).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "-5 °C overnight");
    }

    /// A title written as a tag (`#roadmap`) is the same title once the
    /// marks are off, on either side.
    #[test]
    fn a_tag_title_is_not_repeated_under_itself() {
        assert!(is_just_title("**#roadmap**", "#roadmap"));
        assert!(is_just_title("**roadmap**", "#roadmap"));
        assert!(is_just_title("# Roadmap", "#roadmap"));
        assert_eq!(first_words("#roadmap\n\nShip the importer first", "#roadmap", 120), "Ship the importer first");

        let store = NotesStore::in_memory().unwrap();
        store.create_note(&quick("#roadmap", "#roadmap\n\nShip the importer first")).unwrap();
        let hits = store.search_one_per_meeting("roadmap", 50).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "Ship the importer first");
    }

    #[test]
    fn search_one_per_meeting_on_a_large_transcript_set() {
        let store = NotesStore::in_memory().unwrap();
        // 300 made-up meetings, 40 matching lines each: 12,000 candidates.
        let mut meetings = Vec::new();
        for m in 0..300 {
            let id = store.start_meeting(&format!("Standup {m}"), None, &[]).unwrap().id;
            for k in 0..40 {
                let text = if m == 7 && k == 39 {
                    "pricing pricing pricing".to_string()
                } else {
                    format!("pricing note {k} for standup {m} with more words")
                };
                store.append_segment(id, k * 1000, k * 1000 + 900, "Me", "x", &text).unwrap();
            }
            meetings.push(id);
        }
        let started = std::time::Instant::now();
        let hits = store.search_one_per_meeting("pricing", 50).unwrap();
        let took = started.elapsed();
        assert_eq!(hits.len(), 50);
        let ids: std::collections::HashSet<_> = hits.iter().filter_map(|h| h.meeting_id).collect();
        assert_eq!(ids.len(), 50, "each meeting once");
        // The meeting with the strongest line comes first, at that line.
        assert_eq!(hits[0].meeting_id, Some(meetings[7]));
        assert_eq!(hits[0].started_ms, Some(39_000));
        assert!(hits.windows(2).all(|w| w[0].rank <= w[1].rank));
        assert!(took < std::time::Duration::from_secs(2), "took {took:?}");
    }

    #[test]
    fn meeting_lifecycle() {
        let store = NotesStore::in_memory().unwrap();
        let m = meeting_with_segments(&store);
        assert_eq!(m.status, MeetingStatus::Recording);
        assert_eq!(m.participants, vec!["Priya".to_string(), "Sam".to_string()]);

        let finished = store.finish_meeting(m.id).unwrap();
        assert_eq!(finished.status, MeetingStatus::Processing);
        assert!(finished.ended_at.is_some());
        assert_eq!(
            finished.raw_transcript_md.as_deref(),
            Some("[00:00:00] Me: So the launch is Friday\n[00:12:34] Others: I'll draft the release notes\n")
        );

        let items = vec![ActionItem { owner: Some("Others".into()), task: "Draft the release notes".into(), due: None, done: false }];
        let done = store.set_summary(m.id, "## Summary\n- Launch is Friday", &items).unwrap();
        assert_eq!((done.status, done.action_items.clone()), (MeetingStatus::Done, items));
        assert_eq!(store.search("launch", 10).unwrap().iter().filter(|h| h.kind == HitKind::Meeting).count(), 1);

        let (_, segments) = store.meeting(m.id).unwrap().unwrap();
        assert_eq!(segments.len(), 2);
        assert_eq!(store.recent_meetings(5).unwrap().len(), 1);
    }

    #[test]
    fn edits_meetings_after_recording() {
        let store = NotesStore::in_memory().unwrap();
        let m = meeting_with_segments(&store);
        store.finish_meeting(m.id).unwrap();
        let items = vec![
            ActionItem { owner: None, task: "Draft the release notes".into(), due: None, done: false },
            ActionItem { owner: None, task: "Book the room".into(), due: None, done: true },
        ];
        store.set_summary(m.id, "## Summary\n- Ship.", &items).unwrap();

        let renamed = store.rename_meeting(m.id, "Launch retro").unwrap();
        assert_eq!(renamed.title, "Launch retro");
        assert!(store.search("tamvo", 10).unwrap().iter().all(|h| h.kind != HitKind::Meeting));
        assert_eq!(store.search("retro", 10).unwrap()[0].meeting_id, Some(m.id));

        let m2 = store.set_participants(m.id, &["Priya".into()]).unwrap();
        assert_eq!(m2.participants, vec!["Priya".to_string()]);

        let ticked = store.set_action_item_done(m.id, 0, true).unwrap();
        assert!(ticked.action_items[0].done);
        let unticked = store.set_action_item_done(m.id, 1, false).unwrap();
        assert_eq!(unticked.action_items.iter().map(|a| a.done).collect::<Vec<_>>(), vec![true, false]);
        assert_eq!(store.meeting(m.id).unwrap().unwrap().0.action_items, unticked.action_items);

        assert!(store.set_action_item_done(m.id, 2, true).is_err());
        assert!(store.rename_meeting(m.id + 1, "x").is_err());
        assert!(store.set_participants(m.id + 1, &[]).is_err());
    }

    #[test]
    fn deleting_a_meeting_removes_its_transcript_but_keeps_notes() {
        let store = NotesStore::in_memory().unwrap();
        let m = meeting_with_segments(&store);
        let note = store
            .create_note(&NoteDraft { source: NoteSource::Meeting, meeting_id: Some(m.id), ..quick("Aside", "ask about budget") })
            .unwrap();

        assert!(store.delete_meeting(m.id).unwrap());
        assert!(store.meeting(m.id).unwrap().is_none());
        assert!(store.segments(m.id).unwrap().is_empty());
        assert!(store.search("release", 10).unwrap().is_empty());
        assert_eq!(store.note(note.id).unwrap().unwrap().meeting_id, None);
    }

    #[test]
    fn recovers_meetings_cut_off_mid_recording() {
        let store = NotesStore::in_memory().unwrap();
        let m = meeting_with_segments(&store);
        assert_eq!(store.recover_interrupted().unwrap(), vec![m.id]);
        let (m2, _) = store.meeting(m.id).unwrap().unwrap();
        assert_eq!(m2.status, MeetingStatus::Processing);
        assert_eq!(m2.ended_at, Some(m.started_at + 760));
        assert!(store.recover_interrupted().unwrap().is_empty());
    }

    #[test]
    fn exports_markdown() {
        let store = NotesStore::in_memory().unwrap();
        let m = meeting_with_segments(&store);
        store.finish_meeting(m.id).unwrap();
        let items = vec![
            ActionItem { owner: Some("Priya".into()), task: "Draft the release notes".into(), due: Some("Thursday".into()), done: false },
            ActionItem { owner: None, task: "Book the room".into(), due: None, done: true },
        ];
        store.set_summary(m.id, "## Summary\n- The launch is Friday.", &items).unwrap();

        let md = store.export_meeting_markdown(m.id).unwrap();
        assert!(md.starts_with("# Tamvo launch sync\n\n**Date:** "));
        assert!(md.contains("**Participants:** Priya, Sam  \n"));
        assert!(md.contains(
            "## Summary\n- The launch is Friday.\n\n## Action items\n- [ ] Priya: Draft the release notes (Thursday)\n- [x] Book the room\n"
        ));
        assert!(
            md.ends_with("## Transcript\n\n[00:00:00] Me: So the launch is Friday  \n[00:12:34] Others: I'll draft the release notes  \n")
        );

        // A summary that already lists its action items doesn't get a second
        // list, and ticking one off shows in the export.
        store
            .set_summary(
                m.id,
                "## Summary\n- Ship.\n\n## Action items\n- [ ] Priya: Draft the release notes (Thursday)\n\n## Open questions\n- Budget?",
                &items,
            )
            .unwrap();
        store.set_action_item_done(m.id, 0, true).unwrap();
        let md = store.export_meeting_markdown(m.id).unwrap();
        assert_eq!(md.matches("## Action items").count(), 1);
        assert!(md.contains("## Open questions\n- Budget?\n\n## Action items\n- [x] Priya: Draft the release notes (Thursday)\n"));
        assert!(store.export_meeting_markdown(m.id + 1).is_err());
    }

    #[test]
    fn persists_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let id = NotesStore::open(&path).unwrap().create_note(&quick("Keep", "this one")).unwrap().id;
        let store = NotesStore::open(&path).unwrap();
        assert_eq!(store.note(id).unwrap().unwrap().title, "Keep");
        assert_eq!(store.search("keep", 10).unwrap().len(), 1);
    }

    #[test]
    fn renaming_a_speaker_in_a_finished_meeting() {
        let store = NotesStore::in_memory().unwrap();
        let m = store.start_meeting("Review", None, &[]).unwrap();
        store.append_segment(m.id, 0, 1000, "Speaker 1", "hi", "Hi.").unwrap();
        store.append_segment(m.id, 1000, 2000, "Speaker 12", "yo", "Yo.").unwrap();
        store.append_segment(m.id, 2000, 3000, "Speaker 1", "bye", "Bye.").unwrap();
        store.finish_meeting(m.id).unwrap();
        let items = [ActionItem { task: "Ship it".into(), owner: Some("Speaker 1".into()), due: None, done: false }];
        store.set_summary(m.id, "Speaker 1 and Speaker 12 agreed.", &items).unwrap();

        assert_eq!(store.rename_speaker(m.id, "Speaker 1", "Ana").unwrap(), 2);
        let (m, segments) = store.meeting(m.id).unwrap().unwrap();
        let speakers: Vec<&str> = segments.iter().map(|s| s.speaker.as_str()).collect();
        assert_eq!(speakers, ["Ana", "Speaker 12", "Ana"]);
        assert_eq!(m.summary_md.as_deref(), Some("Ana and Speaker 12 agreed."));
        assert_eq!(m.action_items[0].owner.as_deref(), Some("Ana"));
        assert!(m.raw_transcript_md.unwrap().contains("Ana: Bye."));
        // Nothing is remembered for a meeting that's over.
        assert!(store.speaker_names(m.id).unwrap().is_empty());
        assert!(store.rename_speaker(m.id + 1, "Ana", "Sam").is_err());
    }

    #[test]
    fn renaming_a_speaker_while_recording_is_remembered() {
        let store = NotesStore::in_memory().unwrap();
        let m = store.start_meeting("Live", None, &[]).unwrap();
        store.append_segment(m.id, 0, 1000, "Speaker 2", "hi", "Hi.").unwrap();
        store.rename_speaker(m.id, "Speaker 2", "Ana").unwrap();
        // Changing their mind: the voice's label now leads to the new name.
        store.rename_speaker(m.id, "Ana", "Ana Lopez").unwrap();
        assert_eq!(store.speaker_names(m.id).unwrap().get("Speaker 2").map(String::as_str), Some("Ana Lopez"));
        assert_eq!(store.segments(m.id).unwrap()[0].speaker, "Ana Lopez");
    }

    #[test]
    fn replace_word_keeps_longer_words() {
        assert_eq!(replace_word("Speaker 1, Speaker 10 and Speaker 1.", "Speaker 1", "Ana"), "Ana, Speaker 10 and Ana.");
        assert_eq!(replace_word("Anaconda Ana", "Ana", "Sam"), "Anaconda Sam");
    }
}
