// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The check on a cleanup model's answer must not turn down a good one.
//! Every bench fixture's expected text is put through it as if a model had
//! written it, as it stands and through the whole pipeline.

use fnspeak_core::cleanup::{guardrail, Cleaner, CleanupError, CleanupRequest};
use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, Pipeline};
use std::path::Path;

/// A model that writes exactly what was expected of it.
struct Expected(String);

impl Cleaner for Expected {
    fn name(&self) -> String {
        "expected".into()
    }

    fn clean(&mut self, _: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        Ok(self.0.clone())
    }
}

/// Turned down over a number, a negation or a command. The check's other
/// rules say no to some fixtures too, such as a list that loses its "and";
/// those fall back to the rules' text, as they always have.
fn strict(reason: &str) -> bool {
    ["a number:", "a negation", "asked it to: not", "the middle of a sentence"].iter().any(|r| reason.contains(r))
}

/// Fixtures, and any more files named in `FNSPEAK_PAIRS`, colon-separated:
/// (id, transcript, expected, terms, context).
fn fixtures() -> Vec<(String, String, String, Vec<String>, DictationContext)> {
    let bench = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench");
    let mut files: Vec<_> = std::fs::read_dir(bench).unwrap().map(|f| f.unwrap().path()).collect();
    files.retain(|f| f.file_name().unwrap().to_string_lossy().starts_with("manifest."));
    files.extend(std::env::var("FNSPEAK_PAIRS").iter().flat_map(|p| std::env::split_paths(p).collect::<Vec<_>>()));
    let mut out = Vec::new();
    for file in files {
        for (n, line) in std::fs::read_to_string(&file).unwrap().lines().enumerate().filter(|(_, l)| l.starts_with('{')) {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let text = |key: &str| row[key].as_str().unwrap_or_default().to_string();
            let expected = if row["reference"].is_string() { text("reference") } else { text("output") };
            let list =
                |key: &str| row[key].as_array().into_iter().flatten().filter_map(|t| Some(t.as_str()?.to_string())).collect::<Vec<_>>();
            let terms = [list("terms"), list("vocabulary")].concat();
            let context = serde_json::from_value(row["context"].clone()).unwrap_or_default();
            let id = format!("{}:{}", file.file_name().unwrap().to_string_lossy(), n + 1);
            out.push((id, text("transcript"), expected, terms, context));
        }
    }
    out
}

#[test]
fn no_expected_answer_is_turned_down_by_the_strict_rules() {
    let (mut wrong, mut asked, mut other) = (Vec::new(), 0, 0);
    let all = fixtures();
    for (id, transcript, expected, terms, context) in &all {
        let filtered = fnspeak_core::filter::filter(transcript);
        let direct = guardrail(&filtered, expected, terms).err().map(|e| e.to_string());

        let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::Local)
            .with_cleaner(Box::new(Expected(expected.clone())));
        pipeline.apps.enabled = true;
        pipeline.always_model = true;
        let result = pipeline.clean(transcript, context).unwrap();
        asked += usize::from(!result.skipped_cleanup);
        for reason in [direct, result.fallback_reason].into_iter().flatten() {
            if strict(&reason) {
                wrong.push(format!("{id}: {reason}\n  said: {filtered}\n  want: {expected}"));
            } else {
                other += 1;
            }
        }
    }
    println!("{} fixtures, {asked} reached the model; {} turned down by the strict rules, {other} by others", all.len(), wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
