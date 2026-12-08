// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The "Automatic lists" setting.

/// Turn spoken lists ("Grocery list, apples, oranges, chicken") laid out as
/// lists on or off for every dictation. On until the shell says otherwise.
#[uniffi::export]
pub fn set_automatic_lists(enabled: bool) {
    fnspeak_core::style_rules::set_automatic_lists(enabled);
}

/// With automatic lists off: `text` with any list in it written as running
/// text, the way it was said in `raw` ("" if the shell doesn't have it). For
/// text a server or model cleaned without going through `clean_text`.
#[uniffi::export]
pub fn unlist(text: String, raw: String) -> String {
    use fnspeak_core::filter::{drop_dashes, drop_pause_ellipses, filter};
    fnspeak_core::style_rules::unlist(&text, &filter(&drop_dashes(&drop_pause_ellipses(&raw))))
}
