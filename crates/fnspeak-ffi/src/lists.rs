// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The "Automatic lists" setting.

/// Turn spoken lists ("Grocery list, apples, oranges, chicken") laid out as
/// lists on or off for every dictation. On until the shell says otherwise.
#[uniffi::export]
pub fn set_automatic_lists(enabled: bool) {
    fnspeak_core::style_rules::set_automatic_lists(enabled);
}
