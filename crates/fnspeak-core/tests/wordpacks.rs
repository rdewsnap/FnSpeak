// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The shipped word packs in `wordpacks/packs`, checked for mistakes and run
//! against the shared cases in `wordpacks/tests/cases.json` (the iPhone
//! app's tests run the same cases).

use fnspeak_core::cleanup::CleanupMode;
use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::packs::{self, WordPack, WordPacks};
use fnspeak_core::vocab::{Source, UserVocab, VocabIndex};
use fnspeak_core::{DictationContext, Pipeline};
use serde::Deserialize;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../wordpacks")
}

fn shipped() -> Vec<WordPack> {
    let (packs, skipped) = WordPack::load_dir(&root().join("packs")).unwrap();
    assert!(skipped.is_empty(), "packs that didn't parse: {skipped:?}");
    assert!(!packs.is_empty());
    packs
}

#[derive(Deserialize)]
struct Cases {
    format: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    input: String,
    expected: String,
    #[serde(default)]
    packs: Option<Vec<String>>,
    #[serde(default)]
    user_terms: Vec<String>,
    #[serde(default)]
    note: String,
}

#[test]
fn every_shipped_pack_is_clean() {
    let packs = shipped();
    for pack in &packs {
        let file = root().join("packs").join(format!("{}.json", pack.id));
        assert!(file.exists(), "pack {} should live in {}.json", pack.id, pack.id);
        let problems = pack.problems();
        assert!(problems.is_empty(), "{}:\n{}", pack.id, problems.join("\n"));
    }
    let conflicts = packs::conflicts(&packs);
    assert!(conflicts.is_empty(), "{}", conflicts.join("\n"));
}

#[test]
fn shared_cases_pass() {
    let cases: Cases = serde_json::from_str(&std::fs::read_to_string(root().join("tests/cases.json")).unwrap()).unwrap();
    assert_eq!(cases.format, 1);
    let mut failures = Vec::new();
    for case in &cases.cases {
        let mut set = WordPacks::new(shipped());
        if let Some(ids) = &case.packs {
            for p in shipped() {
                set.set_enabled(&p.id, ids.contains(&p.id));
            }
        }
        let user = UserVocab::from_terms(&case.user_terms);
        let out = set.apply(&case.input, &user);
        if out != case.expected {
            failures.push(format!("{:?} → {:?}, expected {:?} ({})", case.input, out, case.expected, case.note));
        }
        // Running it again changes nothing, so the Mac fixing a phone
        // dictation and the phone fixing it again is harmless.
        let twice = set.apply(&out, &user);
        if twice != out {
            failures.push(format!("not idempotent: {out:?} → {twice:?}"));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases failed:\n{}", failures.len(), cases.cases.len(), failures.join("\n"));
}

#[test]
fn every_term_survives_a_second_pass() {
    let set = WordPacks::new(shipped());
    for pack in set.packs() {
        for e in &pack.entries {
            let text = format!("I opened {} today", e.term);
            assert_eq!(set.apply(&text, &UserVocab::default()), text, "{} is rewritten", e.term);
        }
    }
}

fn pipeline(transcript: &str) -> Pipeline {
    let vocab = VocabIndex::in_memory().unwrap();
    let mut p = Pipeline::new(Box::new(FixedTranscript(transcript.into())), vocab, CleanupMode::FilterOnly);
    p.word_packs = WordPacks::load_dir(&root().join("packs"), "macos").unwrap();
    p
}

/// Four seconds of a tone that dips between syllables: a steady tone counts
/// as the room, and a second of sound is too little for a long sentence.
fn speech() -> Vec<f32> {
    (0..64_000).map(|i| (i as f32 * 0.05).sin() * if i % 3_200 < 1_920 { 0.2 } else { 0.04 }).collect()
}

#[test]
fn pipeline_fixes_names_only_with_the_pack_on() {
    let ctx = DictationContext::default();
    let mut p = pipeline("um so the door dash order is late");
    assert_eq!(p.dictate(&speech(), &ctx).unwrap().text, "So the DoorDash order is late");

    p.word_packs.set_enabled("phone-apps", false);
    assert_eq!(p.dictate(&speech(), &ctx).unwrap().text, "So the door dash order is late");
}

#[test]
fn pipeline_leaves_ordinary_sentences_alone() {
    let ctx = DictationContext::default();
    for text in ["I took notes in the meeting", "the target for this quarter is set", "we should uber it home"] {
        let mut p = pipeline(text);
        assert_eq!(p.dictate(&speech(), &ctx).unwrap().text, text);
    }
}

#[test]
fn pipeline_prefers_the_users_vocabulary_and_skips_code() {
    let mut p = pipeline("order it on door dash");
    p.vocab.add_terms(Source::User, ["Doordash"]).unwrap();
    assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().text, "order it on Doordash");

    let mut p = pipeline("pip install youtube downloader");
    let terminal = DictationContext { app_id: "com.apple.terminal".into(), ..Default::default() };
    assert_eq!(p.dictate(&speech(), &terminal).unwrap().text, "pip install youtube downloader");
}

#[test]
fn meeting_transcripts_get_pack_fixes_too() {
    let mut p = pipeline("we talked about the you tube launch");
    assert_eq!(p.transcribe_verbatim(&speech(), "").unwrap().1, "we talked about the YouTube launch");
}
