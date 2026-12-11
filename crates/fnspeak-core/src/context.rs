// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What's on screen when the user dictates, and the writing style it implies.

use serde::{Deserialize, Serialize};

/// Live context captured by the app shell right before dictation starts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DictationContext {
    /// macOS bundle id (`com.tinyspeck.slackmacgap`) or Windows exe name (`slack.exe`).
    pub app_id: String,
    pub app_name: String,
    pub window_title: String,
    /// Browser URL, when the shell can read it.
    pub url: Option<String>,
    /// Text already in the focused field, up to the cursor.
    pub text_before: String,
    /// Text in the focused field after the cursor (after the selection, if
    /// there is one). Shells send a short stretch; only its start is used.
    pub text_after: String,
    /// What FnSpeak typed last, when the shell knows it went into this same
    /// app and field. None when it doesn't, or can't tell.
    pub last_insert: Option<LastInsert>,
    /// A style the user picked for this app in settings. Wins over the
    /// style guessed from the app and URL.
    pub style: Option<Style>,
    /// Said into a password field, or while an app held secure input. The
    /// text is still returned to be typed, but nothing of it is kept:
    /// no history, no vocabulary usage. Never sent to FnSpeak Cloud,
    /// unless `secure_may_use_host`.
    pub secure: bool,
    /// Only for a `secure` dictation the shell isn't sure of (the app didn't
    /// say whether it's a password field) and that nothing on this computer
    /// can transcribe: the host may take it, marked private.
    pub secure_may_use_host: bool,
}

/// A dictation FnSpeak typed, as remembered by the shell for the next one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastInsert {
    /// Exactly what was typed, leading space included.
    pub text: String,
    /// How long ago it was typed.
    pub age_ms: u64,
}

/// How much of the on-screen text to show the cleanup model.
const CONTEXT_CHARS: usize = 600;

impl DictationContext {
    pub fn style(&self) -> Style {
        self.style.unwrap_or_else(|| Style::for_app(&self.app_id, self.url.as_deref()))
    }

    /// The tail of the field text, trimmed to a sane size on a char boundary.
    pub fn recent_text(&self) -> &str {
        let text = self.text_before.as_str();
        if text.len() <= CONTEXT_CHARS {
            return text;
        }
        let mut start = text.len() - CONTEXT_CHARS;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        &text[start..]
    }

    /// Everything the vocabulary index should scan for known terms.
    pub fn searchable(&self) -> String {
        format!("{}\n{}\n{}", self.window_title, self.url.as_deref().unwrap_or(""), self.recent_text())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Chat apps: relaxed punctuation, no stop at the end of a message.
    Casual,
    /// Work documents: full sentences and paragraphs. Was called "prose".
    #[serde(alias = "prose")]
    Professional,
    /// Mail: full sentences, with the greeting and sign-off on lines of
    /// their own.
    Email,
    /// Editors, terminals and coding agents: keep identifiers, paths and
    /// symbols exactly; no sentence-ifying of commands.
    Code,
    /// Notes: terse lines and "- " bullets.
    Notes,
}

impl Style {
    pub const ALL: [Style; 5] = [Style::Casual, Style::Professional, Style::Email, Style::Code, Style::Notes];

    /// The style for an app, from the built-in app families. Professional
    /// for anything they don't list.
    pub fn for_app(app_id: &str, url: Option<&str>) -> Style {
        crate::apps::builtin_style(app_id, url).unwrap_or(Style::Professional)
    }

    /// The style line in the cleanup prompt.
    pub fn instructions(self) -> &'static str {
        match self {
            // The cleanup model was trained on this line; keep it as is.
            Style::Casual => "casual chat message: relaxed and conversational; short messages need no trailing period",
            Style::Professional => "written prose for a work document: complete, clearly punctuated sentences and paragraphs",
            Style::Email => "an email: complete sentences; a greeting such as \"Hi Sam,\" goes on its own line followed by a blank line; a sign-off such as \"Thanks,\" goes on its own line after a blank line, with the name on the line under it",
            Style::Code => "coding tool or terminal: keep file names, identifiers, commands and symbols exactly as spoken terms suggest (e.g. snake_case, camelCase, dotted paths); plain sentences for instructions to a coding agent; spoken naming styles are applied (\"camel case user id\" → userId, \"snake case\" → user_id, \"pascal case\" → UserId); spoken symbols become symbols (dot → ., slash → /, dash dash → --); no trailing period after a command",
            Style::Notes => "notes: terse; keep fragments as fragments, one idea per line; lists as \"- \" bullets; no period after a lone short line",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_style_by_app_and_url() {
        assert_eq!(Style::for_app("com.tinyspeck.slackmacgap", None), Style::Casual);
        assert_eq!(Style::for_app("com.jetbrains.intellij", None), Style::Code);
        assert_eq!(Style::for_app("com.apple.mail", None), Style::Email);
        assert_eq!(Style::for_app("com.google.Chrome", Some("https://github.com/x/y/pull/1")), Style::Code);
        assert_eq!(Style::for_app("com.google.Chrome", Some("https://mail.google.com/")), Style::Email);
        assert_eq!(Style::for_app("Slack.exe", None), Style::Casual);
        // Windows: the foreground window's exe name.
        assert_eq!(Style::for_app("ms-teams.exe", None), Style::Casual);
        assert_eq!(Style::for_app("WindowsTerminal.exe", None), Style::Code);
        assert_eq!(Style::for_app("powershell.exe", None), Style::Code);
        assert_eq!(Style::for_app("pycharm64.exe", None), Style::Code);
        assert_eq!(Style::for_app("notepad.exe", None), Style::Professional);
        assert_eq!(Style::for_app("com.apple.Notes", None), Style::Notes);
        assert_eq!(Style::for_app("com.fnspeak.FnSpeak", None), Style::Notes);
        assert_eq!(Style::for_app("notion.id", None), Style::Professional);
        assert_eq!(Style::for_app("com.example.unknown", None), Style::Professional);
    }

    #[test]
    fn stored_prose_reads_as_professional() {
        assert_eq!(serde_json::from_str::<Style>("\"prose\"").unwrap(), Style::Professional);
        assert_eq!(serde_json::to_string(&Style::Professional).unwrap(), "\"professional\"");
        for style in Style::ALL {
            let name = serde_json::to_string(&style).unwrap();
            assert_eq!(serde_json::from_str::<Style>(&name).unwrap(), style);
        }
    }

    #[test]
    fn every_style_has_its_own_instructions() {
        let lines: std::collections::HashSet<&str> = Style::ALL.iter().map(|s| s.instructions()).collect();
        assert_eq!(lines.len(), Style::ALL.len());
        assert!(lines.iter().all(|l| !l.is_empty()));
        // The cleanup model was trained on this exact line.
        assert_eq!(Style::Casual.instructions(), "casual chat message: relaxed and conversational; short messages need no trailing period");
        assert!(!Style::Professional.instructions().contains("email"));
    }

    #[test]
    fn chosen_style_wins_over_the_app() {
        let slack = DictationContext { app_id: "com.tinyspeck.slackmacgap".into(), ..Default::default() };
        assert_eq!(slack.style(), Style::Casual);
        assert_eq!(DictationContext { style: Some(Style::Professional), ..slack.clone() }.style(), Style::Professional);
        let browser = DictationContext {
            app_id: "com.google.Chrome".into(),
            url: Some("https://github.com/".into()),
            style: Some(Style::Casual),
            ..Default::default()
        };
        assert_eq!(browser.style(), Style::Casual);
    }

    #[test]
    fn recent_text_respects_char_boundaries() {
        let ctx = DictationContext { text_before: "é".repeat(400), ..Default::default() };
        let tail = ctx.recent_text();
        assert!(tail.len() <= CONTEXT_CHARS);
        assert!(tail.chars().all(|c| c == 'é'));
    }
}
