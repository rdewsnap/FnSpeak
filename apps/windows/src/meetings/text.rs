// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Words and numbers meetings are shown with, after the helpers at the end
//! of MeetingController.swift and MeetingComponents.swift.

/// An error from the core as a sentence: its messages start in lower case.
pub fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "4:05" or "1:02:09".
pub fn timestamp(ms: i64) -> String {
    let total = (ms / 1000).max(0);
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// "Me", "Others", or the speaker as stored ("Speaker 2", a name).
pub fn speaker_name(speaker: &str) -> String {
    match speaker.to_lowercase().as_str() {
        "me" => "Me".into(),
        "others" => "Others".into(),
        _ => speaker.to_string(),
    }
}

/// How many colours far-side voices cycle through.
pub const VOICE_COLORS: usize = 8;

/// Which of the far-side colours a speaker gets, the same wherever the
/// meeting is shown: "Speaker 3" is always the third, "Others" the first,
/// a name always the same one. None for "me", who has the accent colour.
pub fn voice_index(speaker: &str) -> Option<usize> {
    let key = speaker.to_lowercase();
    if key == "me" {
        return None;
    }
    if key == "others" {
        return Some(0);
    }
    if let Some(n) = key.strip_prefix("speaker ").and_then(|n| n.parse::<usize>().ok()).filter(|n| *n > 0) {
        return Some((n - 1) % VOICE_COLORS);
    }
    // As the Mac sums the name, so a name keeps its colour on both.
    let sum = key.chars().fold(0i64, |acc, c| (acc.wrapping_mul(31).wrapping_add(c as i64)) % 1_000_003);
    Some(sum as usize % VOICE_COLORS)
}

/// A summary a model wrote, not the line stored when there was no model.
pub fn written_summary(summary: Option<&str>) -> Option<&str> {
    let md = summary?.trim();
    (!md.is_empty() && !md.starts_with("_Summaries need")).then_some(md)
}

/// The Markdown without the sections whose heading mentions `heading`
/// (action items, shown as checkboxes instead).
pub fn without_section(markdown: &str, heading: &str) -> String {
    let needle = heading.to_lowercase();
    let mut skipping = false;
    let mut out = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            skipping = trimmed.trim_start_matches('#').to_lowercase().contains(&needle);
        }
        if !skipping {
            out.push(line);
        }
    }
    out.join("\n")
}

/// How long a meeting ran, in whole minutes, never under one.
pub fn minutes(started_at: i64, ended_at: i64) -> i64 {
    ((ended_at - started_at + 30) / 60).max(1)
}

/// "1 minute", "12 minutes".
pub fn minutes_text(minutes: i64) -> String {
    if minutes == 1 {
        "1 minute".into()
    } else {
        format!("{minutes} minutes")
    }
}

/// "Ana", "Ana and 2 more".
pub fn people(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        [one] => Some(one.clone()),
        [first, rest @ ..] => Some(format!("{first} and {} more", rest.len())),
    }
}

/// One line of the plain-text transcript, for copying.
pub fn transcript_line(started_ms: i64, speaker: &str, text: &str) -> String {
    format!("[{}] {}: {}", timestamp(started_ms), speaker_name(speaker), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_errors_with_a_capital() {
        assert_eq!(sentence("a meeting is already being recorded"), "A meeting is already being recorded");
        assert_eq!(sentence("Still loading"), "Still loading");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn writes_times_like_the_mac() {
        assert_eq!(timestamp(0), "0:00");
        assert_eq!(timestamp(245_900), "4:05");
        assert_eq!(timestamp(3_729_000), "1:02:09");
        assert_eq!(timestamp(-5), "0:00");
    }

    #[test]
    fn names_and_colours_speakers() {
        assert_eq!(speaker_name("me"), "Me");
        assert_eq!(speaker_name("others"), "Others");
        assert_eq!(speaker_name("Speaker 2"), "Speaker 2");
        assert_eq!(voice_index("me"), None);
        assert_eq!(voice_index("others"), Some(0));
        assert_eq!(voice_index("Speaker 1"), Some(0));
        assert_eq!(voice_index("speaker 3"), Some(2));
        assert_eq!(voice_index("Speaker 9"), Some(0));
        // A name always lands on the same colour.
        assert_eq!(voice_index("Priya"), voice_index("priya"));
        assert!(voice_index("Priya").unwrap() < VOICE_COLORS);
    }

    #[test]
    fn tells_a_written_summary_from_the_placeholder() {
        assert_eq!(written_summary(Some("## Summary\n- yes")), Some("## Summary\n- yes"));
        assert_eq!(
            written_summary(Some("_Summaries need a cleanup model. Switch to Local or Cloud mode to summarize this meeting._")),
            None
        );
        assert_eq!(written_summary(Some("  ")), None);
        assert_eq!(written_summary(None), None);
    }

    #[test]
    fn leaves_out_the_action_items_section() {
        let md = "## Summary\n- a\n\n## Action items\n- [ ] Me: b\n\n## Open questions\n- c";
        assert_eq!(without_section(md, "action item"), "## Summary\n- a\n\n## Open questions\n- c");
        assert_eq!(without_section(md, "nothing"), md);
    }

    #[test]
    fn counts_minutes() {
        assert_eq!(minutes(1000, 1010), 1);
        assert_eq!(minutes(0, 12 * 60 + 29), 12);
        assert_eq!(minutes(0, 12 * 60 + 30), 13);
        assert_eq!(minutes_text(1), "1 minute");
        assert_eq!(minutes_text(4), "4 minutes");
    }

    #[test]
    fn names_who_was_there() {
        assert_eq!(people(&[]), None);
        assert_eq!(people(&["Ana".into()]), Some("Ana".into()));
        assert_eq!(people(&["Ana".into(), "Sam".into(), "Priya".into()]), Some("Ana and 2 more".into()));
    }

    #[test]
    fn copies_the_transcript_as_plain_lines() {
        assert_eq!(transcript_line(61_000, "me", "Hello."), "[1:01] Me: Hello.");
    }
}
