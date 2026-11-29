// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Text Whisper writes that nobody said, and what gets typed instead, run
//! through the real pipeline with the cleanup model off. Each fix starts
//! from a dictation in the history; the "kept" cases are speech that looks
//! a bit like it and has to come through as it went in.

use fnspeak_core::context::Style;
use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, Pipeline};

fn pipeline(mode: CleanupMode) -> Pipeline {
    let mut p = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), mode);
    // App knowledge on, as in the app; the styles here are picked, not guessed.
    p.apps.enabled = true;
    p
}

fn typed_in(style: Style, heard: &str) -> String {
    let ctx = DictationContext { app_id: "com.example.app".into(), style: Some(style), ..Default::default() };
    pipeline(CleanupMode::FilterOnly).clean(heard, &ctx).unwrap().text
}

fn typed(heard: &str) -> String {
    typed_in(Style::Professional, heard)
}

#[test]
fn starred_made_up_text_is_not_typed() {
    let heard = "Wait, so do I need the Obsidian app on my desktop on my Mac or no? And is this the Karpathi thing from the- *I'm sorry, I'm sorry, I'm sorry, I'm sorry* Xpost, the actual setup that he recommended.";
    let text = typed(heard);
    assert!(text.contains("thing from the Xpost, the actual setup"), "{text}");
    assert!(!text.contains('*') && !text.contains("sorry"), "{text}");
}

#[test]
fn starred_text_stays_in_code_and_raw() {
    let heard = "rename it to *args, *I'm sorry, I'm sorry* and go";
    assert!(typed_in(Style::Code, heard).contains("*I'm sorry, I'm sorry*"));
    let ctx = DictationContext { style: Some(Style::Professional), ..Default::default() };
    assert_eq!(pipeline(CleanupMode::Raw).clean(heard, &ctx).unwrap().text, heard);
    // History keeps what Whisper wrote.
    assert_eq!(pipeline(CleanupMode::FilterOnly).clean(heard, &ctx).unwrap().raw, heard);
}

#[test]
fn a_false_start_before_a_pause_is_not_typed() {
    assert_eq!(
        typed("Do I have to... how am I supposed to use an obsidian vault? Am I supposed to... Do I need to pull every single time I update it?"),
        "How am I supposed to use an obsidian vault? Do I need to pull every single time I update it?"
    );
    assert_eq!(typed("I think we should... let's ship it on Friday."), "Let's ship it on Friday.");
}

#[test]
fn a_pause_that_carries_on_is_typed_as_one_sentence() {
    assert_eq!(typed("I talked to... Sarah about it."), "I talked to Sarah about it.");
    assert_eq!(typed("We need to update the... billing page before launch."), "We need to update the billing page before launch.");
    assert_eq!(typed("so... then we left"), "so then we left");
}

#[test]
fn false_starts_stay_in_code() {
    let heard = "I think we should... let's ship it on Friday.";
    assert!(typed_in(Style::Code, heard).contains("should"), "{}", typed_in(Style::Code, heard));
}
