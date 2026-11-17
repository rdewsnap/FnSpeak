// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Keeping notes and meetings, the team glossary, team snippets and word
//! pack choices in step with a FnSpeak server, after SyncEngine.swift. The rules (items.rs) and
//! what's remembered between runs (state.rs) are plain Rust, tested on
//! every platform; the runner in the tray is Windows-only.

pub mod items;
#[cfg(windows)]
pub mod runner;
pub mod state;
#[cfg(windows)]
pub mod word_packs;
