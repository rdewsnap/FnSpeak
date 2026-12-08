// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Layout each writing style asks for, done by rule on the final text so it
//! holds with the cleanup model off.

use crate::context::{DictationContext, Style};
use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

mod lists;
mod unlist;

pub use unlist::unlist;

/// Spoken lists laid out as lists. On unless the user turns it off.
static AUTOMATIC_LISTS: AtomicBool = AtomicBool::new(true);

/// The "Automatic lists" setting, for the whole process.
pub fn set_automatic_lists(enabled: bool) {
    AUTOMATIC_LISTS.store(enabled, Ordering::Relaxed);
}

pub fn automatic_lists() -> bool {
    AUTOMATIC_LISTS.load(Ordering::Relaxed)
}

/// `text` laid out the way `style` writes.
pub fn apply(text: &str, style: Style, ctx: &DictationContext) -> String {
    apply_with(text, style, ctx, automatic_lists())
}

/// `apply`, with automatic lists on or off.
pub fn apply_with(text: &str, style: Style, ctx: &DictationContext, lists: bool) -> String {
    let with_lists = |text: &str| if lists { lists::apply(text, style, ctx) } else { text.to_string() };
    match style {
        // Lists first: the chat rule leaves a message with lines alone.
        Style::Casual => casual(&with_lists(text)),
        // After the greeting and sign-off have their own lines.
        Style::Email => with_lists(&email(text, ctx)),
        // Notes lays out lists before it drops the stop after short lines.
        Style::Notes => notes(text, lists.then_some(ctx)),
        Style::Professional | Style::Code => with_lists(text),
    }
}

/// A greeting with a name and a comma at the start: "Hi Sam, thanks for".
/// Names are capitalized words, titles like "Dr.", or a word for a group.
static GREETING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^((?i:hi|hello|hey|dear|good morning|good afternoon|good evening)(?: +(?:[A-Z][\w'’-]*\.?|all|team|everyone|folks|there)){1,4}),[ \t]+(\S)",
    )
    .unwrap()
});

/// A sign-off and a name ending the text, after a sentence (". Thanks,
/// Ryan.") or as the whole dictation ("Thanks, Ryan.").
static SIGN_OFF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|([.!?])[ \t]+)(Thanks|Thank you|Many thanks|Best regards|Kind regards|Warm regards|All the best|Best|Regards|Cheers|Sincerely|Talk soon),?[ \t]+([A-Z][\w'’-]*(?: [A-Z][\w'’-]*){0,2})\.?\s*$",
    )
    .unwrap()
});

/// Capitalized words after a sign-off that make it a sentence, not a name:
/// "Thanks Again", "Best Wishes".
const NOT_NAMES: &[&str] = &[
    "Again",
    "So",
    "Much",
    "Very",
    "All",
    "Everyone",
    "Team",
    "Wishes",
    "For",
    "In",
    "Advance",
    "Guys",
    "You",
    "Everybody",
    "Folks",
    "Lord",
    "Western",
    "Buy",
    "Practice",
    "Practices",
    "Friend",
    "Friends",
];

/// The greeting on a line of its own with a blank line under it, and the
/// sign-off after a blank line with the name under it. A greeting only
/// counts at the start of the field or a line.
fn email(text: &str, ctx: &DictationContext) -> String {
    let mut out = text.to_string();
    let at_line_start = ctx.text_before.trim_end_matches([' ', '\t']).is_empty() || ctx.text_before.ends_with('\n');
    if at_line_start {
        if let Some(c) = GREETING.captures(&out) {
            let first = c.get(2).unwrap();
            // "iOS" and "eBay" keep their own capitals.
            let word = out[first.start()..].split_whitespace().next().unwrap_or("");
            let lead = if word.chars().skip(1).any(char::is_uppercase) { first.as_str().to_string() } else { capitalize(first.as_str()) };
            out = format!("{},\n\n{}{}", &c[1], lead, &out[first.end()..]);
        }
    }
    if let Some(c) = SIGN_OFF.captures(&out) {
        let names_a_person = !c[3].split(' ').any(|w| NOT_NAMES.contains(&w));
        match c.get(1) {
            Some(stop) if names_a_person => {
                let start = c.get(0).unwrap().start();
                out = format!("{}{}\n\n{},\n{}", &out[..start], stop.as_str(), &c[2], &c[3]);
            }
            // The whole dictation is the sign-off, after a finished sentence
            // or on a new line.
            None if names_a_person && after_a_sentence(&ctx.text_before) => {
                let gap = if ctx.text_before.ends_with('\n') { "" } else { "\n\n" };
                out = format!("{gap}{},\n{}", &c[2], &c[3]);
            }
            _ => {}
        }
    }
    out
}

/// A one-line chat message without its full stop. A "?", "!" or "..." stays.
fn casual(text: &str) -> String {
    let body = text.trim_end();
    if text.contains('\n') || !ends_in_one_stop(body) {
        return text.to_string();
    }
    format!("{}{}", &body[..body.len() - 1], &text[body.len()..])
}

fn after_a_sentence(before: &str) -> bool {
    before.trim_end_matches([' ', '\t']).ends_with(['.', '!', '?', '\n'])
}

/// Short forms that keep their dot at the end of a line.
pub(crate) const ABBREVIATIONS: &[&str] =
    &["etc", "inc", "ltd", "llc", "co", "corp", "jr", "sr", "dr", "mr", "mrs", "ms", "st", "vs", "approx", "dept", "est", "no"];

/// Ends in a full stop that a style may drop: not "...", and not the dot
/// of a short form such as "p.m.", "etc." or "Inc.".
fn ends_in_one_stop(text: &str) -> bool {
    if !text.ends_with('.') || text.ends_with("..") {
        return false;
    }
    let last = text.rsplit(char::is_whitespace).next().unwrap_or("").trim_end_matches('.');
    !last.contains('.') && !ABBREVIATIONS.contains(&last.to_lowercase().as_str())
}

/// "bullet point" said at the start or after a sentence or clause.
static SPOKEN_BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(^|[.!?,;:]?\s+)bullet point[,:]?\s+").unwrap());
/// Bullets the model writes that aren't the plain "- ".
static OTHER_BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^([ \t]*)[•*][ \t]+").unwrap());
/// A list marker at the start of a line.
static LIST_MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:-|\d+[.)])\s+").unwrap());
/// A sentence ending inside a line.
static INNER_STOP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?]\s+\S").unwrap());
/// One sentence and the space after it.
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^.!?]+[.!?]*\s*").unwrap());
/// Lines up to this many words are short enough to go without a stop.
const SHORT_LINE_WORDS: usize = 12;

/// Spoken bullets as "- " lines, every bullet as "- ", and no full stop
/// after a line that's a single short sentence. With `lists`, spoken lists
/// are laid out too.
fn notes(text: &str, lists: Option<&DictationContext>) -> String {
    let text = if lists.is_some() { spoken_ordinals(text) } else { text.to_string() };
    let text = spoken_bullets(&text);
    let text = OTHER_BULLET.replace_all(&text, "${1}- ");
    let text = match lists {
        Some(ctx) => lists::apply(&text, Style::Notes, ctx),
        None => text.into_owned(),
    };
    text.split('\n').map(drop_lone_stop).collect::<Vec<_>>().join("\n")
}

fn spoken_bullets(text: &str) -> String {
    let marks: Vec<_> = SPOKEN_BULLET
        .captures_iter(text)
        .filter(|c| c[1].is_empty() || c[1].contains('\n') || c[1].starts_with(|ch: char| ".!?,;:".contains(ch)))
        .map(|c| (c.get(1).unwrap().start(), c.get(0).unwrap().end()))
        .collect();
    if marks.is_empty() {
        return text.to_string();
    }
    let mut lines = Vec::new();
    let intro = text[..marks[0].0].trim();
    if !intro.is_empty() {
        lines.push(intro.to_string());
    }
    for (i, &(_, start)) in marks.iter().enumerate() {
        let end = marks.get(i + 1).map_or(text.len(), |m| m.0);
        let item = text[start..end].trim().trim_end_matches(['.', ',', ';']);
        if !item.is_empty() {
            lines.push(format!("- {}", capitalize(item)));
        }
    }
    lines.join("\n")
}

const ORDINALS: &[&str] = &["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];

/// "Three things. First A. Second B." → "Three things:\n1. A\n2. B". Only
/// on one line, and only when the sentences from "first" on run in order.
fn spoken_ordinals(text: &str) -> String {
    if text.contains('\n') {
        return text.to_string();
    }
    let sentences: Vec<&str> = SENTENCE.find_iter(text).map(|m| m.as_str().trim()).filter(|s| !s.is_empty()).collect();
    let ordinal = |s: &str| {
        let word = s.split(|c: char| !c.is_alphabetic()).next().unwrap_or("").to_lowercase();
        ORDINALS.iter().position(|o| *o == word)
    };
    let Some(start) = sentences.iter().position(|s| ordinal(s) == Some(0)) else { return text.to_string() };
    let items = &sentences[start..];
    if items.len() < 2 || items.iter().enumerate().any(|(i, s)| ordinal(s) != Some(i)) {
        return text.to_string();
    }
    let mut lines = Vec::new();
    let intro = sentences[..start].join(" ");
    if !intro.is_empty() {
        lines.push(format!("{}:", intro.trim_end_matches(['.', ':', ','])));
    }
    for (i, item) in items.iter().enumerate() {
        let body = item[ORDINALS[i].len()..].trim_start_matches([',', ':', ' ']).trim_end_matches(['.', ';', ',']);
        lines.push(format!("{}. {}", i + 1, capitalize(body)));
    }
    lines.join("\n")
}

fn drop_lone_stop(line: &str) -> String {
    let marker = LIST_MARKER.find(line).map_or(0, |m| m.end());
    let body = line[marker..].trim_end();
    if ends_in_one_stop(body) && !INNER_STOP.is_match(body) && body.split_whitespace().count() <= SHORT_LINE_WORDS {
        return format!("{}{}", &line[..marker], &body[..body.len() - 1]);
    }
    line.to_string()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(before: &str) -> DictationContext {
        DictationContext { app_id: "com.apple.mail".into(), text_before: before.into(), ..Default::default() }
    }

    fn email(text: &str, before: &str) -> String {
        apply(text, Style::Email, &mail(before))
    }

    #[test]
    fn email_puts_greeting_and_sign_off_on_their_own_lines() {
        assert_eq!(
            email("Hi Sam, thanks for the contract. I'll review it tonight. Thanks, Ryan.", ""),
            "Hi Sam,\n\nThanks for the contract. I'll review it tonight.\n\nThanks,\nRyan"
        );
        assert_eq!(
            email("Dear Dr. Patel, I'm writing to confirm. Kind regards, Alex Morgan.", ""),
            "Dear Dr. Patel,\n\nI'm writing to confirm.\n\nKind regards,\nAlex Morgan"
        );
        assert_eq!(email("Hi all, the office is closed. Cheers, Jo.", ""), "Hi all,\n\nThe office is closed.\n\nCheers,\nJo");
    }

    #[test]
    fn email_sign_off_alone_later_in_the_message() {
        assert_eq!(email("Let me know. Thank you, Alex.", "Hi Sam,\n\nPricing attached.\n\n"), "Let me know.\n\nThank you,\nAlex");
    }

    #[test]
    fn email_leaves_ordinary_sentences_alone() {
        for text in [
            "Thanks for your help with this.",
            "Thanks again.",
            "Hey, did you see this?",
            "Thanks so much, I owe you one.",
            "It went well. Thanks Again.",
            "See you then. Best Wishes.",
            "We're at the airport hotel. Best Western.",
            "We won. Cheers Everybody.",
        ] {
            assert_eq!(email(text, ""), text);
        }
        // A greeting only counts at the start of a line.
        assert_eq!(email("Hi Sam, good to hear from you.", "Great to see you. "), "Hi Sam, good to hear from you.");
    }

    #[test]
    fn email_sign_off_dictated_on_its_own() {
        let before = "Hi Sam,\n\nThe deck is attached.\n\n";
        assert_eq!(email("Thanks, Ryan.", before), "Thanks,\nRyan");
        assert_eq!(email("Best regards, Alex Morgan", before), "Best regards,\nAlex Morgan");
        // Mid-sentence, it's just words.
        assert_eq!(email("Thanks, Ryan.", "I already told "), "Thanks, Ryan.");
    }

    #[test]
    fn email_greeting_keeps_mixed_case_words() {
        assert_eq!(email("Hi Sam, iOS 19 broke the login.", ""), "Hi Sam,\n\niOS 19 broke the login.");
    }

    #[test]
    fn email_layout_is_idempotent() {
        let laid_out = "Hi Sam,\n\nThanks for the contract.\n\nThanks,\nRyan";
        assert_eq!(email(laid_out, ""), laid_out);
    }

    #[test]
    fn other_styles_are_untouched_by_email_rules() {
        let text = "Hi Sam, thanks for the contract. Thanks, Ryan.";
        assert_eq!(apply(text, Style::Professional, &mail("")), text);
        assert_eq!(apply(text, Style::Code, &mail("")), text);
    }

    fn chat() -> DictationContext {
        DictationContext { app_id: "com.tinyspeck.slackmacgap".into(), ..Default::default() }
    }

    #[test]
    fn casual_drops_the_last_full_stop() {
        assert_eq!(apply("See you tonight.", Style::Casual, &chat()), "See you tonight");
        assert_eq!(apply("Haha. Nice work.", Style::Casual, &chat()), "Haha. Nice work");
    }

    #[test]
    fn casual_keeps_other_endings() {
        for text in ["Is it stuck?", "Thanks!", "wait for it...", "Line one.\nLine two.", "No stop here"] {
            assert_eq!(apply(text, Style::Casual, &chat()), text);
        }
    }

    fn notes() -> DictationContext {
        DictationContext { app_id: "com.apple.Notes".into(), ..Default::default() }
    }

    #[test]
    fn notes_turns_spoken_bullets_into_a_list() {
        assert_eq!(
            apply("Bullet point call the landlord. Bullet point renew passport.", Style::Notes, &notes()),
            "- Call the landlord\n- Renew passport"
        );
        assert_eq!(apply("Groceries. Bullet point milk, bullet point eggs.", Style::Notes, &notes()), "Groceries\n- Milk\n- Eggs");
    }

    #[test]
    fn abbreviations_keep_their_dot() {
        for text in ["Meet me at 3 p.m.", "Bring tape, scissors, etc.", "It's from Acme Inc.", "Sammy Davis Jr."] {
            assert_eq!(apply(text, Style::Casual, &chat()), text);
            assert_eq!(apply(text, Style::Notes, &notes()), text);
        }
    }

    #[test]
    fn notes_numbers_spoken_ordinals() {
        assert_eq!(
            apply(
                "Three things from the call. First pricing is too high. Second they want SSO. Third the pilot starts in May.",
                Style::Notes,
                &notes()
            ),
            "Three things from the call:\n1. Pricing is too high\n2. They want SSO\n3. The pilot starts in May"
        );
        assert_eq!(apply("First, book the room. Second, send the invite.", Style::Notes, &notes()), "1. Book the room\n2. Send the invite");
        // One ordinal, or ordinals out of order, is just a sentence.
        for text in ["First we need a plan. Then we ship it.", "Second, they want SSO. First, pricing."] {
            assert_eq!(apply(text, Style::Notes, &notes()), text);
        }
    }

    #[test]
    fn notes_writes_every_bullet_as_a_dash() {
        assert_eq!(apply("• Milk\n• Eggs", Style::Notes, &notes()), "- Milk\n- Eggs");
        assert_eq!(apply("* Milk\n* Eggs", Style::Notes, &notes()), "- Milk\n- Eggs");
    }

    #[test]
    fn notes_drops_the_stop_after_a_lone_short_line() {
        assert_eq!(apply("Dentist on Tuesday at four.", Style::Notes, &notes()), "Dentist on Tuesday at four");
        assert_eq!(apply("- Milk.\n- Eggs.", Style::Notes, &notes()), "- Milk\n- Eggs");
    }

    #[test]
    fn notes_keeps_sentences_and_numbered_lists() {
        for text in [
            "The pilot starts in May. Pricing is still open.",
            "1. A\n2. B",
            "Ask Dr. Patel about it.",
            "wait for it...",
            "We talked about pricing for a long time and nobody wanted to commit to anything yet.",
        ] {
            assert_eq!(apply(text, Style::Notes, &notes()), text);
        }
        // "bullet point" mid-sentence is just words.
        assert_eq!(
            apply("Talk about the bullet point formatting in the deck.", Style::Notes, &notes()),
            "Talk about the bullet point formatting in the deck"
        );
    }

    #[test]
    fn professional_and_code_are_left_as_they_are() {
        for style in [Style::Professional, Style::Code] {
            for text in ["See you tonight.", "Bullet point milk.", "• Milk"] {
                assert_eq!(apply(text, style, &notes()), text);
            }
        }
    }
}
