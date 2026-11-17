// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The optional FnSpeak account, after apps/mac/Sources/FnSpeak/Sync:
//! signing in by emailed link or Google, teams, the team glossary and
//! snippets. Signed out, none of this does anything and nothing is sent
//! anywhere. The server's shapes and the plain rules are tested on every
//! platform; talking to the server is Windows-only like the rest of the app.

#[cfg(windows)]
pub mod client;
#[cfg(windows)]
pub mod session;
pub mod shapes;
pub mod text;
