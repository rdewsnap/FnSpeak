// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notes, after apps/mac/Sources/FnSpeak/Notes. The text rules and the
//! Markdown export are plain Rust, tested on every platform; the store is
//! Windows-only like the rest of the app.

#[cfg(windows)]
pub mod bar;
pub mod export;
pub mod markdown;
#[cfg(windows)]
pub mod store;
pub mod text;
