// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::CleanupRequest;
use crate::vocab::HINT_SCORE;
use std::fmt::Write;

/// The same instructions for every cleanup backend.
pub const SYSTEM_PROMPT: &str = include_str!("../../../../prompts/cleanup_system.md");

const MAX_VOCAB_IN_PROMPT: usize = 40;
const MAX_HINTS: usize = 4;
const MAX_SOUND_ALIKES: usize = 4;

pub fn build_user_message(req: &CleanupRequest<'_>) -> String {
    let mut msg = String::new();
    let ctx = req.context;

    if !ctx.app_name.is_empty() || !ctx.window_title.is_empty() || !ctx.text_before.is_empty() {
        msg.push_str("<context>\n");
        if !ctx.app_name.is_empty() {
            let _ = writeln!(msg, "App: {}", ctx.app_name);
        }
        if !ctx.window_title.is_empty() {
            let _ = writeln!(msg, "Window: {}", ctx.window_title);
        }
        let recent = ctx.recent_text().trim();
        if !recent.is_empty() {
            let _ = writeln!(msg, "Text before cursor: {recent}");
        }
        msg.push_str("</context>\n");
    }

    // App conventions ride in the style line: it's the one part of the
    // prompt every cleanup model, fine-tuned ones included, is told to match.
    let mut style = ctx.style().instructions().to_string();
    for hint in req.hints.iter().take(MAX_HINTS) {
        style.push_str("; ");
        style.push_str(hint.trim_end_matches('.'));
    }
    let _ = writeln!(msg, "<style>{style}</style>");

    if !req.vocabulary.is_empty() {
        let terms: Vec<&str> = req.vocabulary.iter().take(MAX_VOCAB_IN_PROMPT).map(String::as_str).collect();
        let _ = writeln!(msg, "<vocabulary>{}</vocabulary>", terms.join(", "));
    }

    let fixes: Vec<String> =
        req.suggestions.iter().filter(|s| s.score >= HINT_SCORE).map(|s| format!("\"{}\" → {}", s.heard, s.term)).collect();
    if !fixes.is_empty() {
        let _ = writeln!(msg, "<likely_fixes>\n{}\n</likely_fixes>", fixes.join("\n"));
    }

    // Not in the system prompt, which stays as it is:
    // the block says what it is for.
    if !req.sound_alikes.is_empty() {
        msg.push_str("<sound_alikes>\nThese sound the same. Write whichever this sentence means.\n");
        for (heard, meant) in req.sound_alikes.iter().take(MAX_SOUND_ALIKES) {
            let _ = writeln!(msg, "\"{heard}\" or \"{meant}\"");
        }
        msg.push_str("</sound_alikes>\n");
    }

    let _ = write!(msg, "<transcript>{}</transcript>", req.transcript);
    msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::DictationContext;
    use crate::vocab::Suggestion;

    #[test]
    fn message_includes_context_vocab_and_fixes() {
        let ctx = DictationContext {
            app_id: "com.tinyspeck.slackmacgap".into(),
            app_name: "Slack".into(),
            window_title: "#eng".into(),
            text_before: "did the deploy go out?".into(),
            ..Default::default()
        };
        let vocab = vec!["Corvane".to_string()];
        let suggestions = vec![Suggestion { start: 4, end: 10, heard: "kin ju".into(), term: "Corvane".into(), score: 0.97 }];
        let req = CleanupRequest {
            transcript: "yep kin ju is live",
            context: &ctx,
            vocabulary: &vocab,
            suggestions: &suggestions,
            hints: &[],
            sound_alikes: &[],
        };
        let msg = build_user_message(&req);
        assert!(msg.contains("App: Slack"));
        assert!(msg.contains("casual chat"));
        assert!(msg.contains("<vocabulary>Corvane</vocabulary>"));
        assert!(msg.contains("\"kin ju\" → Corvane"));
        assert!(msg.ends_with("<transcript>yep kin ju is live</transcript>"));
    }

    #[test]
    fn style_override_reaches_the_prompt() {
        use crate::context::Style;
        let ctx = DictationContext { app_id: "com.tinyspeck.slackmacgap".into(), style: Some(Style::Code), ..Default::default() };
        let req = CleanupRequest {
            transcript: "run cargo test",
            context: &ctx,
            vocabulary: &[],
            suggestions: &[],
            hints: &[],
            sound_alikes: &[],
        };
        let msg = build_user_message(&req);
        assert!(msg.contains(Style::Code.instructions()));
        assert!(!msg.contains("casual chat"));
    }

    #[test]
    fn app_hints_ride_in_the_style_line() {
        let ctx = DictationContext { app_id: "com.tinyspeck.slackmacgap".into(), ..Default::default() };
        let hints = vec!["Addressing someone by name with 'at' is written @name.".to_string()];
        let req = CleanupRequest {
            transcript: "ping at priya",
            context: &ctx,
            vocabulary: &[],
            suggestions: &[],
            hints: &hints,
            sound_alikes: &[],
        };
        let msg = build_user_message(&req);
        assert!(msg.contains("no trailing period; Addressing someone by name with 'at' is written @name</style>"), "{msg}");
    }

    #[test]
    fn system_prompt_is_loaded() {
        assert!(SYSTEM_PROMPT.contains("Resolve self-corrections"));
    }

    #[test]
    fn sound_alikes_are_listed_with_what_they_are_for() {
        let ctx = DictationContext::default();
        let pairs = vec![("mike".to_string(), "mic".to_string())];
        let req = CleanupRequest {
            transcript: "plug in the mike",
            context: &ctx,
            vocabulary: &[],
            suggestions: &[],
            hints: &[],
            sound_alikes: &pairs,
        };
        let msg = build_user_message(&req);
        assert!(msg.contains("<sound_alikes>\nThese sound the same."));
        assert!(msg.contains("\"mike\" or \"mic\"\n</sound_alikes>\n<transcript>"));
    }
}
