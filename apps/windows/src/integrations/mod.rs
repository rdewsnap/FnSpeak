// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where notes and meetings leave FnSpeak, after Integrations.swift: the
//! webhook for now (the Markdown export is in notes/store.rs and
//! meetings/controller.rs). The rest of the app reports what happened here
//! and doesn't need to know which integrations are on.
//!
//! The tray is the process that stays up, so the window hands its note
//! changes to the tray (`Request::NoteSaved`) and the tray posts them; a
//! note.updated waits there until typing stops.

pub mod webhook;

#[cfg(windows)]
mod deliver;
#[cfg(windows)]
pub use deliver::{meeting_finished, note_created, note_updated, send};
