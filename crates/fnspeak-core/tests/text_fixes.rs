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
fn a_starred_word_inside_a_sentence_is_typed_without_stars() {
    assert_eq!(typed("I *really* mean it."), "I really mean it.");
    assert_eq!(typed("We watched it *laughs* again."), "We watched it again.");
    assert_eq!(typed("That was the plan. *Bang*"), "That was the plan.");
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

#[test]
fn a_phrase_said_again_to_fix_it_is_typed_once() {
    assert_eq!(
        typed("There's been cases where many cases where there's no input box and this card doesn't show up."),
        "There's been many cases where there's no input box and this card doesn't show up."
    );
    assert_eq!(typed("We need to send the, we need to email the report."), "We need to email the report.");
    // After a pause mark, which goes first.
    assert_eq!(typed("We need to send the... we need to email the report."), "We need to email the report.");
}

#[test]
fn deliberate_repetition_is_typed_as_said() {
    for said in [
        "It's not what you know, it's who you know.",
        "I said what I said.",
        "The more you practise, the more you improve.",
        "We took it step by step.",
        "It went on and on.",
        "Apples, pears, apples, plums.",
        "I need to talk to you and I need to talk to her today.",
    ] {
        assert_eq!(typed(said), said);
    }
}

#[test]
fn restarts_stay_in_code() {
    let heard = "We need to send the, we need to email the report.";
    assert!(typed_in(Style::Code, heard).contains("send the"), "{}", typed_in(Style::Code, heard));
}

#[test]
fn a_time_heard_as_dollars_is_typed_as_a_time() {
    assert_eq!(typed("Meet at $345 on the 12th."), "Meet at 3:45 on the 12th.");
    assert_eq!(typed_in(Style::Code, "Meet at $345 on the 12th."), "Meet at 3:45 on the 12th.");
    // A price stays a price.
    assert_eq!(typed("It costs $345. Budget is $1500."), "It costs $345. Budget is $1500.");
}

#[test]
fn a_pause_inside_a_sentence_leaves_no_stray_capital() {
    // The speech model capitalizes the word after a hesitation; joined back
    // into the sentence, a small word goes lowercase again.
    assert_eq!(typed("We're mixing it with... Our own on the server."), "We're mixing it with our own on the server.");
    assert_eq!(typed("I gave it to... The team yesterday."), "I gave it to the team yesterday.");
    assert_eq!(typed("It's for... Their launch."), "It's for their launch.");
}

#[test]
fn a_pause_inside_a_sentence_keeps_real_capitals() {
    assert_eq!(typed("Send it to... Sarah tomorrow."), "Send it to Sarah tomorrow.");
    assert_eq!(typed("We built it with... I think Rust."), "We built it with I think Rust.");
    assert_eq!(typed("We're mixing it with our own."), "We're mixing it with our own.");
    assert_eq!(typed("We're mixing it with, our own."), "We're mixing it with, our own.");
}
