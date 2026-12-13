// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Paths said a part at a time in a coding app: "slash tmp slash logs" is
//! typed `/tmp/logs`. Not in the shared app_rules.json table, since the
//! iPhone app keeps a counted copy of it.

use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, Pipeline};

fn typed(app: &str, before: &str, heard: &str) -> String {
    let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::FilterOnly);
    let ctx = DictationContext { app_id: app.into(), text_before: before.into(), ..Default::default() };
    pipeline.clean(heard, &ctx).unwrap().text
}

const T3: &str = "com.t3tools.t3code";
const TERMINAL: &str = "com.apple.Terminal";

#[test]
fn a_spoken_path_is_typed_as_one() {
    for (heard, want) in [
        ("slash tmp slash logs", "/tmp/logs"),
        ("Slash tmp slash logs.", "/tmp/logs"),
        ("forward slash var slash log slash system.log", "/var/log/system.log"),
        // The speech model wrote the first slash itself.
        ("/tmp slash logs", "/tmp/logs"),
        // The first slash went unheard before a folder only found at the root.
        ("tmp slash logs", "/tmp/logs"),
    ] {
        assert_eq!(typed(T3, "", heard), want, "{heard:?}");
    }
    // Inside a sentence, with the sentence kept.
    assert_eq!(typed(T3, "", "Check the files in slash tmp slash logs."), "Check the files in /tmp/logs.");
    assert_eq!(typed(TERMINAL, "", "look in slash etc slash hosts"), "look in /etc/hosts");
    // Mid-field too, where a command couldn't start.
    assert_eq!(typed(T3, "Look in ", "slash tmp slash logs"), "/tmp/logs");
}

#[test]
fn prose_and_commands_stay_as_they_were() {
    for heard in ["Acme slash Widget", "Grok build slash cursor", "we went the slash and burn route", "Slash the timeout in half."] {
        assert_eq!(typed(T3, "", heard), heard, "{heard:?}");
    }
    // A relative pair is left for the cleanup model: it may be prose.
    assert_eq!(typed(T3, "", "src slash main"), "src slash main");
    // One part after "slash" is still a command.
    assert_eq!(typed(T3, "", "Slash deploy staging"), "/deploy staging");
    assert_eq!(typed(T3, "", "Slash goal clear."), "/goal clear");
    // Mail is prose.
    assert_eq!(typed("com.apple.mail", "", "slash tmp slash logs"), "slash tmp slash logs");
}

// Review cases.
#[test]
fn a_known_command_comes_before_a_path() {
    assert_eq!(typed(T3, "", "Slash review slash tmp slash logs."), "/review /tmp/logs");
    assert_eq!(typed(T3, "", "/review slash tmp slash logs"), "/review /tmp/logs");
}

#[test]
fn prose_numbers_and_links_are_not_paths() {
    for heard in [
        "Compare var slash let declarations.",
        "12 slash 11 slash 2026",
        "It's due 12 slash 11 slash 2026.",
        "Call https://example.com slash api slash v1 next.",
        "See example.com slash api slash v1",
        "Use tmp slash Logs",
    ] {
        assert_eq!(typed(T3, "", heard), heard, "{heard:?}");
    }
}

#[test]
fn a_written_part_keeps_its_case() {
    assert_eq!(typed(T3, "", "/Users slash Shared"), "/Users/Shared");
    assert_eq!(typed(T3, "", "Look in slash Users slash Shared slash Notes."), "Look in /Users/Shared/Notes.");
    // Whisper's sentence capital on a top folder goes.
    assert_eq!(typed(T3, "", "Tmp slash logs"), "/tmp/logs");
}

// Second review.
#[test]
fn a_spoken_first_slash_makes_a_path_with_numbers_in_it() {
    assert_eq!(typed(T3, "", "slash tmp slash 2026"), "/tmp/2026");
    assert_eq!(typed(T3, "", "Look in slash var slash log slash 2026 now."), "Look in /var/log/2026 now.");
    // Without one, numbers stay a date.
    assert_eq!(typed(T3, "", "It's due 12 slash 11 slash 2026."), "It's due 12 slash 11 slash 2026.");
}

#[test]
fn a_written_path_keeps_its_case() {
    assert_eq!(typed(T3, "", "/Users/Sam/Projects"), "/Users/Sam/Projects");
    assert_eq!(typed(T3, "", "/Users/Sam slash Projects"), "/Users/Sam/Projects");
    // A written command still comes out as the command.
    assert_eq!(typed(T3, "", "/Goal clear."), "/goal clear");
}

// Final review.
#[test]
fn a_written_top_folder_keeps_its_case() {
    for written in ["/Applications", "/Users", "/Library", "/MyApp"] {
        assert_eq!(typed(T3, "", written), written, "{written:?}");
    }
    assert_eq!(typed(T3, "", "/Goal clear"), "/goal clear");
    assert_eq!(typed(T3, "", "/Deploy staging"), "/deploy staging");
}
