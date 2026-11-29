// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! FnSpeak core: the platform-independent dictation pipeline.

pub mod apps;
pub mod cleanup;
pub mod commands;
pub mod context;
pub mod cursor;
pub mod echo;
pub mod filter;
pub mod history;
pub mod hosted;
pub mod meeting;
pub mod notes;
pub mod pipeline;
pub mod snippets;
pub mod speaker_names;
pub mod speakers;
pub mod stt;
pub mod style_rules;
pub mod summary;
pub mod tier;
pub mod vocab;

pub use cleanup::CleanupMode;
pub use context::DictationContext;
pub use pipeline::{DictationResult, Pipeline};
