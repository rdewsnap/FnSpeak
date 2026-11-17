// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meetings, after apps/mac/Sources/FnSpeak/Meetings. The clocks, the
//! phases and the words they're shown with are plain Rust, tested on every
//! platform; capturing audio and running the meeting from the tray are
//! Windows-only like the rest of the app.

#[cfg(windows)]
pub mod capture;
pub mod clock;
#[cfg(windows)]
pub mod controller;
pub mod detect;
#[cfg(windows)]
pub mod detector;
#[cfg(windows)]
pub mod loopback;
pub mod phase;
pub mod saving;
pub mod text;
