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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A model that writes exactly what was expected of it, and notes that it was
/// asked.
struct Expected(String, Arc<AtomicBool>);

impl Cleaner for Expected {
    fn name(&self) -> String {
        "expected".into()
    }

    fn clean(&mut self, _: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        self.1.store(true, Ordering::Relaxed);
        Ok(self.0.clone())
    }
}

/// How the check's older rules say no. Some fixtures' expected text is turned
/// down by these, such as a list that loses its "and"; the user then gets the
/// rules' text, as always. Any other reason is a rejection by the rules for
/// numbers, negations and commands, or by one added since, and fails the test.
fn older_rule(reason: &str) -> bool {
    [
        "dropped words nothing asked it to: ",
        "introduced new words: ",
        "output shares no words",
        "output much longer",
        "empty output",
        "added a symbol",
        "changed a command or symbol",
        "wrote a name",
    ]
    .iter()
    .any(|r| reason.contains(r))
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

/// Puts a model's answer through the whole pipeline: whether the model was
/// asked at all, and why its answer was turned down.
fn through_pipeline(transcript: &str, answer: &str, context: &DictationContext) -> (bool, Option<String>) {
    let asked = Arc::new(AtomicBool::new(false));
    let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::Local)
        .with_cleaner(Box::new(Expected(answer.into(), asked.clone())));
    pipeline.apps.enabled = true;
    pipeline.always_model = true;
    let result = pipeline.clean(transcript, context).unwrap();
    (asked.load(Ordering::Relaxed), result.fallback_reason)
}

#[test]
fn no_expected_answer_is_turned_down_by_the_strict_rules() {
    let all = fixtures();
    let (mut wrong, mut asked, mut older) = (Vec::new(), 0, 0);
    for (id, transcript, expected, terms, context) in &all {
        let (reached, reason) = through_pipeline(transcript, expected, context);
        if !reached {
            assert_eq!(reason, None, "{id}: the model was never asked");
            continue;
        }
        asked += 1;
        let filtered = fnspeak_core::filter::filter(transcript);
        let direct = guardrail(&filtered, expected, terms).err().map(|e| e.to_string());
        for reason in [&direct, &reason].into_iter().flatten().filter(|r| !older_rule(r)) {
            wrong.push(format!("{id}: {reason}\n  said: {filtered}\n  want: {expected}"));
        }
        older += usize::from(reason.is_some_and(|r| older_rule(&r)));
    }
    println!(
        "{} fixtures: {asked} reached the check, {} never asked the model; {} turned down by the strict rules, {older} by older ones",
        all.len(),
        all.len() - asked,
        wrong.len()
    );
    assert!(asked > all.len() / 2, "too few fixtures reach the check for this to say anything: {asked} of {}", all.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a model might write, and whether the user should get it.
const PAIRS: &[(bool, &str, &str)] = &[
    // The same number, written another way.
    (true, "Call 8000050042.", "Call 800-005-0042."),
    (false, "Call 8000050042.", "Call 800-005-0043."),
    (false, "Call 8000050042.", "Call 800-05-0042."),
    (true, "Add two thirds of a cup.", "Add 2/3 of a cup."),
    (false, "Add two thirds of a cup.", "Add 2/5 of a cup."),
    (true, "Add three quarters of a cup.", "Add 3/4 of a cup."),
    (true, "Add one quarter of a cup.", "Add 1/4 of a cup."),
    (true, "Add a third of a cup.", "Add 1/3 of a cup."),
    (true, "Add one third of a cup.", "Add ⅓ of a cup."),
    (true, "Add two and a half cups.", "Add 2 1/2 cups."),
    (true, "Add half a cup.", "Add ½ a cup."),
    (true, "We met in twenty twenty five.", "We met in 2025."),
    (true, "We start in twenty twenty.", "We start in 2020."),
    (false, "We met in twenty twenty five.", "We met in 2035."),
    (true, "Who was president during the 911 attacks?", "Who was president during the 9/11 attacks?"),
    (true, "We work twenty four seven.", "We work 24/7."),
    // Another number.
    (false, "Send 12 chairs and 4 tables.", "Send 4 chairs and 12 tables."),
    (false, "It costs two dollars and fifty.", "It costs $250."),
    (true, "It costs two dollars and fifty.", "It costs $2.50."),
    (false, "It was a dollar seventy nine.", "It was $179."),
    (false, "The temperature is -5 degrees.", "The temperature is 5 degrees."),
    (false, "The temperature is minus five degrees.", "The temperature is 5 degrees."),
    (false, "The temperature is 5 degrees.", "The temperature is -5 degrees."),
    (true, "The temperature is minus five degrees.", "The temperature is -5 degrees."),
    (true, "Ten minus five is five.", "10 - 5 is 5."),
    (false, "The payment is 5k dollars.", "The payment is 5 dollars."),
    (false, "The payment is five k dollars.", "The payment is 5 dollars."),
    (false, "The payment is five thousand dollars.", "The payment is 5 dollars."),
    (false, "The payment is 5 million dollars.", "The payment is 5 dollars."),
    (true, "The payment is 5k dollars.", "The payment is $5,000."),
    (true, "The payment is 5k dollars.", "The payment is $5K."),
    (true, "Use cell five b two.", "Use cell 5B2."),
    (true, "Ask about my four oh one k.", "Ask about my 401(k)."),
    (true, "It went up twenty five k.", "It went up 25K."),
    (false, "Add half a cup.", "Add 1/1 a cup."),
    (true, "Add half a cup.", "Add 1/2 a cup."),
    // A negation on the wrong sentence.
    (false, "Do not ship the Mac build. Ship the Windows build.", "Ship the Mac build. Do not ship the Windows build."),
    (false, "Do not ship the Mac build and ship the Windows build.", "Ship the Mac build and do not ship the Windows build."),
    (true, "Do not ship the Mac build. Ship the Windows build.", "Don't ship the Mac build. Ship the Windows build."),
    // A "no" that means it.
    (false, "There was no wait at the clinic.", "There was a wait at the clinic."),
    (true, "There was no wait at the clinic.", "There was no wait at the clinic."),
    (false, "They had no 5-star reviews.", "They had 5-star reviews."),
    (false, "They had no five star reviews.", "They had 5-star reviews."),
    (true, "Send it Tuesday no wait Wednesday.", "Send it Wednesday."),
    (true, "Order 3 no 4 chairs. Sorry, red ones.", "Order 4 red chairs."),
    (true, "Order 3, no, sorry, 4 chairs.", "Order 4 chairs."),
    (true, "We head north to camp. Sorry, I meant south, not north.", "We head south to camp."),
    (true, "It opens in what was no wait what is now Ohio.", "It opens in what is now Ohio."),
    (false, "Ship it, no wait, do not ship it.", "Ship it."),
    // A correction takes back only what it follows.
    (
        false,
        "Order 12 chairs and tables for the office with the blue doors on Main Street. Sam, no wait, Priya.",
        "Order chairs and tables for the office with the blue doors on Main Street. Priya.",
    ),
    (
        false,
        "Order 12 chairs and tables for the office with the blue doors on Main Street.  Sam, no wait, Priya.",
        "Order chairs and tables for the office with the blue doors on Main Street. Priya.",
    ),
    (false, "Order 12 chairs. Ask Sam, no wait, Priya.", "Order chairs. Ask Priya."),
    (false, "Do not call yet. Ask Sam, no wait, Priya.", "Do call yet. Ask Priya."),
    (true, "Order 12 chairs, no wait, 14 chairs.", "Order 14 chairs."),
    (true, "Order 12 chairs. No wait, 14.", "Order 14 chairs."),
    (true, "Order 12, no wait, 13, yeah, 13 chairs.", "Order 13 chairs."),
    (true, "Order 12 chairs, wait, no, it was 12 chairs.", "Order 12 chairs."),
    (false, "Order 12 chairs and 12 tables.", "Order 12 chairs and tables."),
    (
        true,
        "He joined at eighteen as a cadet and rose to lieutenant in the navy. Sorry, I meant thirteen, not eighteen.",
        "He joined at 13 as a cadet and rose to lieutenant in the navy.",
    ),
    (true, "Order 12  chairs,  no wait,  14  chairs.", "Order 14 chairs."),
    // Only the "slash" that opens is a command.
    (false, "Slash clear. Then type slash clear literally.", "/clear. Then type /clear literally."),
    (false, "Slash clear. Then type slash clear literally.", "Slash clear. Then type /clear literally."),
    (true, "Slash clear. Then type slash clear literally.", "/clear. Then type slash clear literally."),
];

#[test]
fn the_check_tells_a_good_answer_from_a_changed_one() {
    let mut wrong = Vec::new();
    for (good, said, answer) in PAIRS {
        let direct = guardrail(&fnspeak_core::filter::filter(said), answer, &[]).err().map(|e| e.to_string());
        let (asked, pipeline) = through_pipeline(said, answer, &DictationContext::default());
        assert!(asked, "{said}: the model was never asked");
        for (way, reason) in [("direct", direct), ("pipeline", pipeline)] {
            if reason.is_none() != *good {
                wrong.push(format!("{way}, want {good}: {said} -> {answer}: {reason:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_very_long_run_of_numbers_is_checked_fast() {
    let text = format!("{}five.", "five and ".repeat(50_000));
    let started = std::time::Instant::now();
    assert!(guardrail(&text, &text, &[]).is_ok());
    let took = started.elapsed();
    println!("\"five and\" x 50,000: {took:?}");
    // Generous, for a busy machine: in time that grew with the square of the
    // length this would be many minutes.
    assert!(took.as_secs() < 60, "{took:?}");
}
