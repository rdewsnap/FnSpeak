// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Dictations joining up with the text around the cursor, end to end
//! through `Pipeline::clean`, on real examples from dictating.

use fnspeak_core::context::{LastInsert, Style};
use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, DictationResult, Pipeline};

fn pipeline(mode: CleanupMode) -> Pipeline {
    Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), mode)
}

fn clean(raw: &str, ctx: &DictationContext) -> DictationResult {
    pipeline(CleanupMode::FilterOnly).clean(raw, ctx).unwrap()
}

fn field(before: &str, style: Style) -> DictationContext {
    DictationContext { text_before: before.into(), style: Some(style), ..Default::default() }
}

/// The field after typing `r` at the end of `before`.
fn typed_into(before: &str, r: &DictationResult) -> String {
    let mut text = before.to_string();
    for _ in 0..r.delete_before {
        text.pop();
    }
    text + &r.insert
}

#[test]
fn trailing_off_then_carrying_on() {
    for style in [Style::Professional, Style::Casual, Style::Email, Style::Notes] {
        let first = clean("Also, how much awareness do I have into...", &field("", style));
        assert_eq!(first.insert, "Also, how much awareness do I have into", "{style:?}");
        let before = first.insert.clone();
        let second = clean("What's in the input box?", &field(&before, style));
        assert_eq!(typed_into(&before, &second), "Also, how much awareness do I have into what's in the input box?", "{style:?}");
    }
}

#[test]
fn a_clause_then_the_rest_of_the_sentence() {
    let first = clean("While I was taking a walk the other day.", &field("", Style::Professional));
    assert_eq!(first.insert, "While I was taking a walk the other day.");
    let before = first.insert.clone();
    let ctx = DictationContext {
        last_insert: Some(LastInsert { text: first.insert.clone(), age_ms: 4_000 }),
        ..field(&before, Style::Professional)
    };
    let second = clean("I saw a cow.", &ctx);
    assert_eq!(second.delete_before, 1);
    assert_eq!(typed_into(&before, &second), "While I was taking a walk the other day, I saw a cow.");
}

#[test]
fn dictating_in_the_middle_of_text() {
    let ctx = DictationContext { text_after: "is due Friday.".into(), ..field("The report ", Style::Professional) };
    let r = clean("For the third quarter.", &ctx);
    assert_eq!(typed_into("The report ", &r) + "is due Friday.", "The report for the third quarter is due Friday.");
}

#[test]
fn raw_mode_types_the_transcript_as_heard() {
    let ctx = DictationContext { text_after: "next".into(), ..field("", Style::Professional) };
    let r = pipeline(CleanupMode::Raw).clean("Also, how much awareness do I have into...", &ctx).unwrap();
    assert_eq!((r.insert.as_str(), r.delete_before), ("Also, how much awareness do I have into...", 0));
    let clause = "While I was out.";
    let ctx = DictationContext { last_insert: Some(LastInsert { text: clause.into(), age_ms: 1 }), ..field(clause, Style::Professional) };
    let r = pipeline(CleanupMode::Raw).clean("I saw a cow.", &ctx).unwrap();
    assert_eq!((r.insert.as_str(), r.delete_before), (" I saw a cow.", 0));
}

#[test]
fn a_spoken_line_break_goes_last() {
    let ctx = DictationContext { text_after: "next".into(), ..field("", Style::Professional) };
    let r = clean("We shipped it. New line.", &ctx);
    assert!(r.insert.ends_with('\n'), "{:?}", r.insert);
    assert!(!r.insert.contains(" \n"), "{:?}", r.insert);
}
