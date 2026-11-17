//! notes.db, opened straight from the core's notes store by whichever
//! process needs it: the window to list and edit, the tray to save from the
//! notes bar, the copy bar and links. SQLite lets both have it open. Every
//! change is mirrored to the Markdown export folder when one is set.
//!
//! Writing a title with the cleanup model is the one thing that needs the
//! engine, so that's left to the tray (engine.rs, `Job::Retitle`).

use super::{export, text};
use crate::paths;
use fnspeak_core::notes::{Note, NoteDraft, NoteSource, NotesStore};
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
        self.create(&NoteDraft { title: made.title, body_md: made.body, source, meeting_id: None, tags: made.tags, pinned: false }, export_folder)
    }

    pub fn create(&self, draft: &NoteDraft, export_folder: &str) -> Result<Note, String> {
        let note = self.db.create_note(draft).map_err(|e| e.to_string())?;
        export_note(&note, export_folder);
        Ok(note)
    }

    pub fn note(&self, id: i64) -> Option<Note> {
        self.db.note(id).ok().flatten()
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

fn local_time(seconds: i64) -> String {
    use chrono::{Local, Offset, TimeZone};
    let offset = Local.timestamp_opt(seconds, 0).single().map(|t| t.offset().fix().local_minus_utc()).unwrap_or(0);
    export::iso8601(seconds, offset)
}
