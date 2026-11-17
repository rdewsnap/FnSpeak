// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! notes.db, opened straight from the core's notes store by whichever
//! process needs it: the window to list and edit, the tray to save from the
//! notes bar, the copy bar and links. SQLite lets both have it open. Every
//! change is mirrored to the Markdown export folder when one is set.
//!
//! Writing a title with the cleanup model is the one thing that needs the
//! engine, so that's left to the tray (engine.rs, `Job::Retitle`).

use super::{export, text};
use crate::paths;
use fnspeak_core::notes::{Meeting, Note, NoteDraft, NoteSource, NotesStore, SearchHit, Segment};
use std::path::Path;

pub struct Store {
    db: NotesStore,
}

impl Store {
    pub fn open() -> Option<Store> {
        let dir = paths::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        match NotesStore::open(dir.join("notes.db")) {
            Ok(db) => Some(Store { db }),
            Err(e) => {
                log::error!("Couldn't open notes: {e}");
                None
            }
        }
    }

    /// Save typed or dictated text as a new note, titled by its first line.
    pub fn create_text(&self, text: &str, source: NoteSource, export_folder: &str) -> Result<Note, String> {
        let made = text::input(text, false);
        self.create(
            &NoteDraft { title: made.title, body_md: made.body, source, meeting_id: None, tags: made.tags, pinned: false },
            export_folder,
        )
    }

    pub fn create(&self, draft: &NoteDraft, export_folder: &str) -> Result<Note, String> {
        let note = self.db.create_note(draft).map_err(|e| e.to_string())?;
        export_note(&note, export_folder);
        Ok(note)
    }

    pub fn update(&self, id: i64, draft: &NoteDraft, export_folder: &str) -> Result<Note, String> {
        let note = self.db.update_note(id, draft).map_err(|e| e.to_string())?;
        export_note(&note, export_folder);
        Ok(note)
    }

    pub fn delete(&self, id: i64, export_folder: &str) -> bool {
        let deleted = self.db.delete_note(id).unwrap_or(false);
        if deleted && !export_folder.is_empty() {
            export::remove(id, Path::new(export_folder));
        }
        deleted
    }

    pub fn note(&self, id: i64) -> Option<Note> {
        self.db.note(id).ok().flatten()
    }

    /// Pinned first, then most recently edited.
    pub fn notes(&self, limit: usize) -> Vec<Note> {
        self.db.notes(limit).unwrap_or_default()
    }

    /// Best matches first, across notes and meetings.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let query = query.trim();
        if query.is_empty() {
            return vec![];
        }
        self.db.search(query, limit).unwrap_or_default()
    }

    /// A meeting as Markdown, for copying and exporting.
    pub fn meeting_markdown(&self, id: i64) -> Option<String> {
        self.db.export_meeting_markdown(id).ok()
    }

    // ---- Meetings ----
    //
    // Recording and summarizing need the engine, so they're the tray's;
    // reading and editing a stored meeting is plain SQLite, done here by
    // whichever process wants it.

    /// Most recent first.
    pub fn meetings(&self, limit: usize) -> Vec<Meeting> {
        self.db.recent_meetings(limit).unwrap_or_default()
    }

    /// A meeting and its transcript in order.
    pub fn meeting(&self, id: i64) -> Option<(Meeting, Vec<Segment>)> {
        self.db.meeting(id).ok().flatten()
    }

    pub fn segments(&self, id: i64) -> Vec<Segment> {
        self.db.segments(id).unwrap_or_default()
    }

    pub fn rename_meeting(&self, id: i64, title: &str) -> Result<Meeting, String> {
        self.db.rename_meeting(id, title).map_err(|e| e.to_string())
    }

    /// Save the meeting's pad: it goes into the summary next time one is written.
    pub fn set_meeting_notes(&self, id: i64, notes: &str) -> Result<(), String> {
        self.db.set_meeting_notes(id, notes).map_err(|e| e.to_string())
    }

    pub fn set_action_item_done(&self, id: i64, index: usize, done: bool) -> Result<Meeting, String> {
        self.db.set_action_item_done(id, index, done).map_err(|e| e.to_string())
    }

    /// Blank names are dropped.
    pub fn set_participants(&self, id: i64, names: &[String]) -> Result<Meeting, String> {
        let names: Vec<String> = names.iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
        self.db.set_participants(id, &names).map_err(|e| e.to_string())
    }

    /// Delete a meeting and its transcript; notes taken in it are kept.
    /// Don't call it for the meeting being recorded.
    pub fn delete_meeting(&self, id: i64) -> bool {
        self.db.delete_meeting(id).unwrap_or(false)
    }

    // ---- Sync ----
    //
    // Notes and meetings that came from the server keep the times they're
    // given, so a pulled item looks the same on every device.

    /// Create (`id` None) or overwrite a note with a synced copy, and mirror
    /// it to the export folder.
    pub fn put_synced_note(
        &self,
        id: Option<i64>,
        draft: &NoteDraft,
        created_at: i64,
        updated_at: i64,
        export_folder: &str,
    ) -> Result<Note, String> {
        let note = self.db.put_synced_note(id, draft, created_at, updated_at).map_err(|e| e.to_string())?;
        export_note(&note, export_folder);
        Ok(note)
    }

    /// Create (`id` None) or replace a meeting and its transcript with a synced copy.
    pub fn put_synced_meeting(&self, id: Option<i64>, meeting: &fnspeak_core::notes::MeetingImport) -> Result<Meeting, String> {
        self.db.put_synced_meeting(id, meeting).map_err(|e| e.to_string())
    }

    /// Write every note to the export folder. How many were written.
    pub fn export_all(&self, folder: &str) -> Result<usize, String> {
        let all = self.db.notes(i64::MAX as usize).map_err(|e| e.to_string())?;
        for note in &all {
            write_export(note, folder).map_err(|e| e.to_string())?;
        }
        Ok(all.len())
    }
}

/// The same note as a draft, for edits that change one field.
pub fn draft(note: &Note) -> NoteDraft {
    NoteDraft {
        title: note.title.clone(),
        body_md: note.body_md.clone(),
        source: note.source,
        meeting_id: note.meeting_id,
        tags: note.tags.clone(),
        pinned: note.pinned,
    }
}

/// Mirror one note to the export folder, if there is one; a failure is
/// logged rather than getting in the way of saving.
pub fn export_note(note: &Note, folder: &str) {
    if folder.is_empty() {
        return;
    }
    if let Err(e) = write_export(note, folder) {
        log::error!("Couldn't export note {}: {e}", note.id);
    }
}

/// Write one note's file now and say where it is.
pub fn write_export(note: &Note, folder: &str) -> std::io::Result<std::path::PathBuf> {
    let file = export::Export {
        id: note.id,
        title: &note.title,
        body: &note.body_md,
        created_at: note.created_at,
        updated_at: note.updated_at,
        tags: &note.tags,
        source: note.source.as_str(),
        pinned: note.pinned,
    };
    export::write(&file, Path::new(folder), local_time)
}

/// A time as the exported front matter writes it, in local time.
pub fn local_time(seconds: i64) -> String {
    use chrono::{Local, Offset, TimeZone};
    let offset = Local.timestamp_opt(seconds, 0).single().map(|t| t.offset().fix().local_minus_utc()).unwrap_or(0);
    export::iso8601(seconds, offset)
}
