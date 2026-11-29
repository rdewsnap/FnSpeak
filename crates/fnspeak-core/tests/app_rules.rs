// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The app-knowledge table: what was said, where, and what should be typed.
//!
//! The rows live in `cases/app_rules.json`, not here. The iPhone app's tests
//! load the same file, so if the two platforms ever disagree about a row, one
//! of them fails. Add or change rows in the JSON only.
//!
//! Every case runs through the real pipeline with the cleanup model off, so
//! it shows what the rule stage does on its own. The "converts" group is
//! speech that should be rewritten for the app it lands in. The "unchanged"
//! group is ordinary speech that has to come out exactly as it went in, which
//! in the file means `typed` is the same string as `heard`.

use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, Pipeline};
use serde::Deserialize;

const CASES_JSON: &str = include_str!("cases/app_rules.json");

/// How many cases each group must hold, in the order the groups appear.
/// Change these on purpose when rows are added or removed, so a row can't
/// quietly go missing.
const EXPECTED_COUNTS: &[(&str, usize)] = &[("converts", 117), ("unchanged", 70)];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseFile {
    version: u32,
    #[allow(dead_code)]
    about: String,
    cases: Vec<Case>,
}

/// One row: where the dictation lands, what the speech model wrote, and what
/// gets typed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    group: String,
    /// The heading the row sits under. For people reading the file.
    #[allow(dead_code)]
    note: String,
    /// Bundle id of the app in front.
    app: String,
    title: String,
    /// Empty means there is no page URL.
    url: String,
    /// Text already in the field, before the cursor.
    before: String,
    heard: String,
    typed: String,
}

fn load() -> CaseFile {
    let file: CaseFile = serde_json::from_str(CASES_JSON).expect("cases/app_rules.json should parse");
    assert_eq!(file.version, 1, "this test reads version 1 of cases/app_rules.json");
    file
}

fn typed(case: &Case) -> String {
    let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::FilterOnly);
    let ctx = DictationContext {
        app_id: case.app.clone(),
        window_title: case.title.clone(),
        url: (!case.url.is_empty()).then(|| case.url.clone()),
        text_before: case.before.clone(),
        ..Default::default()
    };
    pipeline.clean(&case.heard, &ctx).unwrap().text
}

#[test]
fn every_group_has_the_expected_number_of_cases() {
    let file = load();
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for case in &file.cases {
        match counts.iter_mut().find(|(group, _)| *group == case.group) {
            Some((_, n)) => *n += 1,
            None => counts.push((&case.group, 1)),
        }
    }
    assert_eq!(counts, EXPECTED_COUNTS, "cases per group in cases/app_rules.json");

    for (index, case) in file.cases.iter().enumerate() {
        if case.group == "unchanged" {
            assert_eq!(case.typed, case.heard, "case {index} is in \"unchanged\" but its typed differs from its heard");
        }
    }
}

#[test]
fn every_case_types_what_it_should() {
    let file = load();
    let wrong: Vec<String> = file
        .cases
        .iter()
        .enumerate()
        .filter_map(|(index, case)| {
            let got = typed(case);
            (got != case.typed).then(|| {
                format!(
                    "  case {index} [{}] app {:?} title {:?} url {:?} before {:?}\n      heard    {:?}\n      expected {:?}\n      got      {:?}",
                    case.group, case.app, case.title, case.url, case.before, case.heard, case.typed, got
                )
            })
        })
        .collect();
    assert!(wrong.is_empty(), "{} of {} cases wrong:\n{}", wrong.len(), file.cases.len(), wrong.join("\n"));
}

/// Not a data row: this one flips a setting. With app knowledge switched off,
/// every "converts" case has to come out exactly as it was heard. The context
/// here carries only the app and the window title, as it always has.
#[test]
fn switching_app_knowledge_off_changes_nothing() {
    let file = load();
    let wrong: Vec<String> = file
        .cases
        .iter()
        .enumerate()
        .filter(|(_, case)| case.group == "converts")
        .filter_map(|(index, case)| {
            let mut pipeline =
                Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::FilterOnly);
            pipeline.apps.enabled = false;
            let ctx = DictationContext { app_id: case.app.clone(), window_title: case.title.clone(), ..Default::default() };
            let got = pipeline.clean(&case.heard, &ctx).unwrap().text;
            (got != case.heard).then(|| {
                format!(
                    "  case {index} [{}] app {:?} title {:?}\n      heard    {:?}\n      expected {:?}\n      got      {:?}",
                    case.group, case.app, case.title, case.heard, case.heard, got
                )
            })
        })
        .collect();
    assert!(wrong.is_empty(), "{} cases changed with app knowledge off:\n{}", wrong.len(), wrong.join("\n"));
}
