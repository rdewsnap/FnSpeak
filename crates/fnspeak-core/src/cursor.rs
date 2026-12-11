// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Fitting a dictation to the text around the cursor: the space before
//! it, a first capital that only came from starting the dictation, the
//! stop and space after it, and carrying on the dictation typed just
//! before. Plain inputs only (the text before and after the cursor, what
//! FnSpeak typed last), so every shell (the Mac app, the iPhone keyboard)
//! fits text the same way.

use crate::context::{DictationContext, Style};
use crate::filter::{is_abbreviation, DANGLING, MODALS};

/// How long after typing a dictation the next one may still carry it on.
pub const CONTINUE_WITHIN_MS: u64 = 60_000;

/// A dictation ready for the cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fitted {
    /// What to type at the cursor.
    pub insert: String,
    /// Characters right before the cursor to delete first: 1 when the
    /// full stop that ended FnSpeak's last dictation becomes a comma (the
    /// comma is the first character of `insert`), otherwise 0.
    pub delete_before: usize,
}

/// Fit a cleaned dictation to the cursor. `breaks` are line breaks the
/// speaker asked for at the end ("new line"), typed after the text. `raw`
/// is the recognizer's own transcript, before cleanup, or "" if the shell
/// doesn't have it. `may_lowercase` is false when the text starts with a
/// snippet, which goes in as saved.
pub fn fit_dictation(text: &str, breaks: &str, raw: &str, ctx: &DictationContext, may_lowercase: bool) -> Fitted {
    if text.is_empty() {
        return Fitted { insert: breaks.to_string(), delete_before: 0 };
    }
    let style = ctx.style();
    // The speaker trailed off mid-clause: the sentence isn't over, and the
    // next dictation carries it on.
    let text = if trails_off(raw) { left_open(text) } else { text.to_string() };
    let continued = if continues_last(ctx, &text) { ctx.text_before.strip_suffix('.') } else { None };
    let mut fitted = if let Some(before) = continued {
        // The full stop FnSpeak typed last becomes a comma.
        Fitted { insert: format!(",{}", fit_start(&text, &format!("{before},"), style, may_lowercase)), delete_before: 1 }
    } else {
        Fitted { insert: fit_start(&text, &ctx.text_before, style, may_lowercase), delete_before: 0 }
    };
    if breaks.is_empty() {
        fitted.insert = fit_end(fitted.insert, &ctx.text_before, &ctx.text_after, style);
    } else {
        fitted.insert.push_str(breaks);
    }
    fitted
}

/// Words that only start with a capital because they started the
/// dictation. Not names, months or anything else that keeps its capital.
const LOWERCASE_MID_SENTENCE: &[&str] = &[
    "a",
    "an",
    "the",
    "and",
    "but",
    "or",
    "so",
    "then",
    "also",
    "because",
    "which",
    "that",
    "this",
    "these",
    "those",
    "it",
    "its",
    "we",
    "you",
    "they",
    "he",
    "she",
    "to",
    "for",
    "with",
    "in",
    "on",
    "at",
    "of",
    "if",
    "when",
    "while",
    "maybe",
    "just",
    "not",
    "is",
    "are",
    "was",
    "were",
    "can",
    "will",
    "should",
    "would",
    "could",
    "my",
    "our",
    "your",
    "their",
    "there",
    "here",
    "what",
    "how",
    "why",
    "where",
    "who",
    "do",
    "does",
    "did",
    "have",
    "has",
    "had",
    "his",
    "her",
    "them",
    "me",
    "all",
    "some",
    "every",
    "each",
    "both",
    "everything",
    "everyone",
    "nothing",
    "someone",
    "something",
    "now",
    "today",
    "yesterday",
    "tomorrow",
    "suddenly",
    "still",
    "even",
    "only",
    "actually",
    "after",
    "before",
    "since",
    "once",
    "until",
    "unless",
    "although",
    "though",
    "as",
    "let's",
    "no",
    "yes",
    "yeah",
    "well",
    "oh",
    "please",
];

/// The start of the fit, all that raw mode gets: a separating space after
/// existing text, and no capital on a continuation mid-sentence.
pub(crate) fn fit_start(text: &str, before: &str, style: Style, may_lowercase: bool) -> String {
    let Some(last) = before.chars().next_back() else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len() + 1);
    // Text that opens with a mention, a tag or a flag needs the space too.
    let opens_a_word = |c: char| c.is_alphanumeric() || matches!(c, '@' | '#' | '~' | '`') || text.starts_with("--");
    let needs_space = !last.is_whitespace() && text.chars().next().is_some_and(opens_a_word);
    if needs_space {
        out.push(' ');
    }

    let mid_sentence =
        before.trim_end().chars().next_back().is_some_and(|c| !matches!(c, '.' | '!' | '?' | ':' | '\n')) && !opens_a_list_item(before);
    // Chat and notes drop the stop after a line, so a new sentence after
    // one is the next sentence, not the rest of it.
    if mid_sentence && ends_a_styled_sentence(before, style) && text.starts_with(|c: char| c.is_uppercase()) {
        return format!(". {text}");
    }
    let first_word: String = text.chars().take_while(|c| c.is_alphabetic() || *c == '\'' || *c == '’').collect();
    let first_word = first_word.trim_end_matches(['\'', '’']);
    // "What's" is "what" for the list; "OK" or "NASA" keep their capitals.
    let stem = first_word.split(['\'', '’']).next().unwrap_or("");
    let listed = LOWERCASE_MID_SENTENCE.contains(&first_word.to_lowercase().as_str())
        || LOWERCASE_MID_SENTENCE.contains(&stem.to_lowercase().as_str());
    let capitals = first_word.chars().filter(|c| c.is_uppercase()).count();
    if may_lowercase && mid_sentence && listed && capitals == 1 && !text.contains('\n') {
        let mut chars = text.chars();
        if let Some(c) = chars.next() {
            out.extend(c.to_lowercase());
            out.push_str(chars.as_str());
            return out;
        }
    }
    out.push_str(text);
    out
}

/// The line before the cursor is a finished sentence that Casual or Notes
/// wrote without its stop: a few words, starting with a capital, not ending
/// in a mention or tag, or in a word a sentence can't end on.
fn ends_a_styled_sentence(before: &str, style: Style) -> bool {
    if !matches!(style, Style::Casual | Style::Notes) {
        return false;
    }
    let line = before.rsplit('\n').next().unwrap_or("").trim();
    let words: Vec<&str> = line.split_whitespace().collect();
    let last = words.last().copied().unwrap_or("");
    words.len() >= 3
        && line.starts_with(|c: char| c.is_uppercase())
        && last.chars().next_back().is_some_and(char::is_alphanumeric)
        && !last.starts_with(['@', '#'])
        && !dangles(last)
}

/// Characters that close what's before them, so a dictation typed right
/// before one needs no space or full stop of its own.
const CLOSING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '…', '”', '’'];

/// The end of the fit, from the text after the cursor: no full stop
/// before a sentence that carries on in lower case or before punctuation,
/// and a space before a word. In code only a sentence put inside another
/// loses its stop: a single token keeps it ("self." typed before "name").
fn fit_end(mut insert: String, before: &str, after: &str, style: Style) -> String {
    let next = after.chars().next();
    let next_visible = after.trim_start_matches([' ', '\t', '\u{a0}']).chars().next();
    if style != Style::Code || (inside_sentence(before) && insert.trim().contains(char::is_whitespace)) {
        // A word in lower case carries the sentence on. So does any word
        // right after text that stops mid-sentence: it wasn't starting a
        // sentence before the dictation went in, so its capital is its
        // own ("I", a name, "API").
        let carries_on =
            next_visible.is_some_and(char::is_lowercase) || (inside_sentence(before) && next_visible.is_some_and(char::is_alphanumeric));
        let closed = next.is_some_and(|c| CLOSING.contains(&c));
        if carries_on || closed {
            insert = without_stop(&insert);
        }
    }
    let ends_a_word = insert.chars().next_back().is_some_and(|c| c.is_alphanumeric() || CLOSING.contains(&c) || matches!(c, '"' | '\''));
    if next.is_some_and(char::is_alphanumeric) && ends_a_word {
        insert.push(' ');
    }
    insert
}

/// Text that stops partway through a sentence: not empty, and not ended
/// by a full stop, question or exclamation mark, or a line break.
fn inside_sentence(before: &str) -> bool {
    let last = before.trim_end_matches([' ', '\t', '\u{a0}']).chars().next_back();
    // A list marker's own full stop ("1.") ends no sentence.
    last.is_some_and(|c| !matches!(c, '.' | '!' | '?' | '\n' | '\r')) || opens_a_list_item(before)
}

/// The line before the cursor is only a list marker ("- ", "2.", "b)"):
/// what comes next starts the item, so it starts a sentence.
fn opens_a_list_item(before: &str) -> bool {
    let line = before.rsplit(['\n', '\r', '\u{2028}', '\u{2029}']).next().unwrap_or("").trim();
    if matches!(line, "-" | "*" | "+" | "•") {
        return true;
    }
    let Some(label) = line.strip_suffix(['.', ')']) else { return false };
    !label.is_empty()
        && (label.chars().all(|c| c.is_ascii_digit()) && label.len() <= 3
            || label.chars().count() == 1 && label.chars().all(|c| c.is_ascii_lowercase()))
}

/// `text` without the one full stop it ends with. An ellipsis or an
/// abbreviation ("etc.", "Mr.") keeps it.
fn without_stop(text: &str) -> String {
    let trimmed = text.trim_end();
    match trimmed.strip_suffix('.') {
        Some(body) if !body.ends_with('.') && !body.is_empty() && !is_abbreviation(body) => {
            format!("{body}{}", &text[trimmed.len()..])
        }
        _ => text.to_string(),
    }
}

/// `text` without the full stop the cleanup put after a word the speaker
/// trailed off on, even one that looks like an initial ("a").
fn left_open(text: &str) -> String {
    let trimmed = text.trim_end();
    match trimmed.strip_suffix('.') {
        Some(body) if !body.ends_with('.') && body.rsplit(char::is_whitespace).next().is_some_and(dangles) => {
            format!("{body}{}", &text[trimmed.len()..])
        }
        _ => without_stop(text),
    }
}

/// A word no sentence ends on: "into", "the", "should".
fn dangles(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase();
    DANGLING.contains(&word.as_str()) || MODALS.contains(&word.as_str())
}

/// The recognizer's transcript ends on a pause mark ("...", "…", a dash or
/// a spaced hyphen) right after a word a sentence can't end on: the speaker
/// trailed off mid-clause.
pub fn trails_off(raw: &str) -> bool {
    let raw = raw.trim_end();
    let dashes = ['—', '–', '‒', '―'];
    let dash = raw.strip_suffix(dashes).or_else(|| raw.strip_suffix(" -")).map(|b| b.trim_end_matches(dashes).trim_end());
    let Some(body) = raw.strip_suffix('…').or_else(|| raw.strip_suffix("...").map(|b| b.trim_end_matches('.'))).or(dash) else {
        return false;
    };
    let word = body.rsplit(char::is_whitespace).next().unwrap_or("");
    word.chars().next_back().is_some_and(char::is_alphanumeric) && dangles(word)
}

/// Words that open a clause that can't stand alone. Matched at the start
/// of the clause, with a space after.
const SUBORDINATORS: &[&str] = &[
    "while",
    "when",
    "whenever",
    "if",
    "because",
    "although",
    "though",
    "even though",
    "even if",
    "after",
    "before",
    "since",
    "once",
    "as soon as",
    "as long as",
    "until",
    "unless",
];

/// Words that start a sentence of their own after a clause, not the rest
/// of it: ", and I saw a cow" reads wrong.
const NOT_A_MAIN_CLAUSE: &[&str] = &["and", "but", "or", "so", "also", "because"];

/// The next dictation carries on the last one: what's before the cursor
/// still ends with exactly what FnSpeak typed a moment ago, and that was a
/// single unfinished clause ("While I was taking a walk the other day.")
/// that only got its full stop by ending a dictation. Not in code.
pub fn continues_last(ctx: &DictationContext, text: &str) -> bool {
    let Some(last) = &ctx.last_insert else { return false };
    // Only ever the full stop it ends with is replaced, nothing after it.
    if ctx.style() == Style::Code || last.age_ms > CONTINUE_WITHIN_MS || !last.text.ends_with('.') || !ctx.text_before.ends_with(&last.text)
    {
        return false;
    }
    if !unfinished_clause(&last.text) || text.contains('\n') {
        return false;
    }
    // The new text is the main clause: a statement that starts with a word.
    let first_sentence = text.split_inclusive(['.', '?', '!']).next().unwrap_or("");
    let first_word: String = text.chars().take_while(|c| c.is_alphabetic()).collect::<String>().to_lowercase();
    text.starts_with(char::is_alphanumeric)
        && !first_sentence.trim_end().ends_with('?')
        && !NOT_A_MAIN_CLAUSE.contains(&first_word.as_str())
}

/// One sentence, opened with a capitalised subordinator, with no comma
/// in it, ending in a single full stop.
fn unfinished_clause(typed: &str) -> bool {
    let clause = typed.trim();
    let Some(body) = clause.strip_suffix('.') else { return false };
    if !body.starts_with(char::is_uppercase) || body.contains([',', ';', ':', '.', '?', '!', '\n', '"', '…']) {
        return false;
    }
    let lower = body.to_lowercase();
    let words = lower.split_whitespace().count();
    SUBORDINATORS.iter().any(|s| lower.strip_prefix(s).is_some_and(|rest| rest.starts_with(' ')) && words > s.split(' ').count())
}

/// How the field ends before the cursor and starts after it, as kinds of
/// character only, never the text: `before: ends ".", after: starts lower`.
/// For the log.
pub fn describe(before: &str, after: &str) -> String {
    let kind = |c: Option<char>| match c {
        None => "empty".to_string(),
        Some('\n' | '\r') => "newline".into(),
        Some(c) if c.is_whitespace() => "space".into(),
        Some(c) if c.is_lowercase() => "lower".into(),
        Some(c) if c.is_uppercase() => "upper".into(),
        Some(c) if c.is_numeric() => "digit".into(),
        Some(c) if c.is_ascii_punctuation() || matches!(c, '…' | '“' | '”' | '‘' | '’') => format!("\"{c}\""),
        Some(c) if c.is_alphabetic() => "letter".into(),
        Some(_) => "symbol".into(),
    };
    let ends = match before.chars().next_back() {
        None => "empty".to_string(),
        last => format!("ends {}", kind(last)),
    };
    let starts = match after.chars().next() {
        None => "empty".to_string(),
        first => format!("starts {}", kind(first)),
    };
    format!("before: {ends}, after: {starts}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::LastInsert;

    fn ctx(before: &str, after: &str) -> DictationContext {
        DictationContext { text_before: before.into(), text_after: after.into(), ..Default::default() }
    }

    fn styled(style: Style, before: &str, after: &str) -> DictationContext {
        DictationContext { style: Some(style), ..ctx(before, after) }
    }

    fn after_typing(typed: &str, age_ms: u64, before: &str) -> DictationContext {
        DictationContext { last_insert: Some(LastInsert { text: typed.into(), age_ms }), ..ctx(before, "") }
    }

    fn fit(text: &str, raw: &str, ctx: &DictationContext) -> Fitted {
        fit_dictation(text, "", raw, ctx, true)
    }

    /// The field once `fitted` is typed at the end of `before`.
    fn typed_into(before: &str, fitted: &Fitted) -> String {
        let mut field = before.to_string();
        for _ in 0..fitted.delete_before {
            field.pop();
        }
        field + &fitted.insert
    }

    fn plain(insert: &str) -> Fitted {
        Fitted { insert: insert.into(), delete_before: 0 }
    }

    // Real example: "…do I have into." then "What's in the input box?"
    // with a capital.
    #[test]
    fn trailing_off_leaves_the_sentence_open_in_every_style() {
        let raw = "Also, how much awareness do I have into...";
        for style in Style::ALL {
            let first = fit("Also, how much awareness do I have into.", raw, &styled(style, "", ""));
            assert_eq!(first, plain("Also, how much awareness do I have into"), "{style:?}");
        }
        // Casual's tidy already took the stop off; nothing more to do.
        assert_eq!(
            fit("Also, how much awareness do I have into", raw, &styled(Style::Casual, "", "")).insert,
            "Also, how much awareness do I have into"
        );
        // "a" trails off like any other word, though it looks like an initial.
        assert_eq!(fit("I need a.", "I need a...", &ctx("", "")).insert, "I need a");
        // "…" and a modal count too.
        assert_eq!(fit("I think we should.", "I think we should…", &ctx("", "")).insert, "I think we should");
    }

    #[test]
    fn the_next_dictation_carries_on_after_trailing_off() {
        let before = "Also, how much awareness do I have into";
        for style in [Style::Professional, Style::Casual, Style::Email, Style::Notes] {
            let next = fit("What's in the input box?", "What's in the input box?", &styled(style, before, ""));
            assert_eq!(typed_into(before, &next), "Also, how much awareness do I have into what's in the input box?", "{style:?}");
        }
    }

    #[test]
    fn a_pause_after_a_word_that_can_end_a_sentence_keeps_the_stop() {
        assert!(!trails_off("We shipped it..."));
        assert!(!trails_off("I went to the..."[..13].trim()));
        assert!(trails_off("I went to the..."));
        assert!(trails_off("send it to... "));
        assert!(trails_off("I went to the—"));
        assert!(trails_off("I think we should – "));
        assert!(trails_off("send it to the -"));
        assert!(!trails_off("We shipped it—"));
        assert!(!trails_off("into"));
        assert!(!trails_off("Wait, what...?"));
        assert_eq!(fit("We shipped it.", "We shipped it...", &ctx("", "")).insert, "We shipped it.");
    }

    // Real example: "While I was taking a walk the other day." then "I saw a cow."
    #[test]
    fn carries_on_an_unfinished_clause_typed_just_before() {
        let before = "While I was taking a walk the other day.";
        let next = fit("I saw a cow.", "I saw a cow.", &after_typing(before, 5_000, before));
        assert_eq!(next, Fitted { insert: ", I saw a cow.".into(), delete_before: 1 });
        assert_eq!(typed_into(before, &next), "While I was taking a walk the other day, I saw a cow.");
        // Further into the field, typed with a leading space; the next
        // word loses the capital it only had for starting the dictation.
        let before = "Notes. When the build finishes.";
        let next = fit("The tests run again.", "", &after_typing(" When the build finishes.", 59_000, before));
        assert_eq!(typed_into(before, &next), "Notes. When the build finishes, the tests run again.");
        // A word off the list keeps its capital: it may be a name.
        let before = "As soon as it lands.";
        assert_eq!(typed_into(before, &fit("Tell Sam.", "", &after_typing(before, 1_000, before))), "As soon as it lands, Tell Sam.");
    }

    #[test]
    fn leaves_the_last_dictation_alone_otherwise() {
        let clause = "While I was taking a walk the other day.";
        let new = " I saw a cow.";
        // A finished sentence, not a clause.
        assert_eq!(fit("I saw a cow.", "", &after_typing("I went for a walk.", 1_000, "I went for a walk.")), plain(new));
        // Too long ago.
        assert_eq!(fit("I saw a cow.", "", &after_typing(clause, 61_000, clause)), plain(new));
        // The user changed it, or typed after it.
        let edited = "While I was taking a walk the other day!";
        assert_eq!(fit("I saw a cow.", "", &after_typing(clause, 1_000, edited)).delete_before, 0);
        assert_eq!(fit("I saw a cow.", "", &after_typing(clause, 1_000, &format!("{clause} Hm."))).delete_before, 0);
        // A different app or field: the shell sends no last insert.
        assert_eq!(fit("I saw a cow.", "", &ctx(clause, "")), plain(new));
        // Already has a comma, or is more than one sentence.
        let two = "I left. While I was out.";
        assert_eq!(fit("I saw a cow.", "", &after_typing(two, 1_000, two)).delete_before, 0);
        let comma = "While I was out, it rained.";
        assert_eq!(fit("I saw a cow.", "", &after_typing(comma, 1_000, comma)).delete_before, 0);
        // Lower case: it was itself the rest of a sentence.
        let lower = "I left early while I was out.";
        assert_eq!(fit("I saw a cow.", "", &after_typing(" while I was out.", 1_000, lower)).delete_before, 0);
        // The next dictation is a question, or starts a sentence of its own.
        assert_eq!(fit("What time is it?", "", &after_typing(clause, 1_000, clause)).delete_before, 0);
        assert_eq!(fit("And I saw a cow.", "", &after_typing(clause, 1_000, clause)).delete_before, 0);
        // Only ever the full stop goes: not a space or line break typed after it.
        for typed in ["While I was out. ", "While I was out.\n", "While I was out.\u{a0}", "While I was out.\u{2028}"] {
            assert_eq!(fit("I saw a cow.", "", &after_typing(typed, 1_000, typed)).delete_before, 0, "{typed:?}");
        }
        // The subordinator alone isn't a clause.
        assert_eq!(fit("I saw a cow.", "", &after_typing("Because.", 1_000, "Because.")).delete_before, 0);
        // Not in code.
        let code = DictationContext { style: Some(Style::Code), ..after_typing(clause, 1_000, clause) };
        assert_eq!(fit("I saw a cow.", "", &code).delete_before, 0);
    }

    // Real example: dictating in the middle of existing text put a full
    // stop after the dictation and no space before what follows.
    #[test]
    fn fits_the_end_to_the_text_after_the_cursor() {
        let next = fit("For the third quarter.", "", &ctx("The report ", "is due Friday."));
        assert_eq!(next.insert, "for the third quarter ");
        assert_eq!(typed_into("The report ", &next) + "is due Friday.", "The report for the third quarter is due Friday.");
        // A new sentence after: the stop stays and a space goes in.
        assert_eq!(fit("Quick note.", "", &ctx("", "The meeting moved.")).insert, "Quick note. ");
        // Already a space after: just the stop goes.
        assert_eq!(fit("We should ship.", "", &ctx("I think ", " today and not later")).insert, "we should ship");
        // Punctuation after: neither.
        assert_eq!(fit("When you can.", "", &ctx("Call me ", ", please.")).insert, "when you can");
        assert_eq!(fit("Done.", "", &ctx("", ".")).insert, "Done");
        // A line break after is the end of the line.
        assert_eq!(fit("Done.", "", &ctx("", "\nnext line")).insert, "Done.");
        // Nothing after: unchanged.
        assert_eq!(fit("Done.", "", &ctx("", "")).insert, "Done.");
        // A question keeps its mark.
        assert_eq!(fit("Is it done?", "", &ctx("", "and more")).insert, "Is it done? ");
        // An abbreviation keeps its stop.
        assert_eq!(fit("Apples, pears etc.", "", &ctx("", "and so on")).insert, "Apples, pears etc. ");
    }

    #[test]
    fn code_only_gets_the_space() {
        assert_eq!(fit("Run it.", "", &styled(Style::Code, "", "and more")).insert, "Run it. ");
        assert_eq!(fit("user_id", "", &styled(Style::Code, "", "x")).insert, "user_id ");
        // Nothing that would split a path.
        assert_eq!(fit("src/", "", &styled(Style::Code, "", "main.rs")).insert, "src/");
        assert_eq!(fit("foo", "", &styled(Style::Code, "", ".bar")).insert, "foo");
    }

    #[test]
    fn line_breaks_go_after_and_skip_the_end_rules() {
        let next = fit_dictation("Done.", "\n", "", &ctx("", "next"), true);
        assert_eq!(next.insert, "Done.\n");
    }

    #[test]
    fn keeps_the_start_rules() {
        assert_eq!(fit("We should ship.", "", &ctx("", "")).insert, "We should ship.");
        assert_eq!(fit("We should ship.", "", &ctx("Done.", "")).insert, " We should ship.");
        assert_eq!(fit("We should ship", "", &ctx("I think ", "")).insert, "we should ship");
        assert_eq!(fit("Priya agreed", "", &ctx("and then ", "")).insert, "Priya agreed");
        // Text before ending mid-word: a space, nothing else.
        assert_eq!(fit("Hello there.", "", &ctx("Hel", "")).insert, " Hello there.");
        // Acronyms keep their capitals.
        assert_eq!(fit("OK then", "", &ctx("I said ", "")).insert, "OK then");
        // A snippet at the start goes in as saved.
        assert_eq!(fit_dictation("The link", "", "", &ctx("see ", ""), false).insert, "The link");
    }

    // Real case: dictating line by line into a numbered list in a chat
    // box, with more of the list below the cursor.
    #[test]
    fn a_line_in_a_list_keeps_its_sentence_form() {
        let say = "This should not ship.";
        for style in Style::ALL {
            // At the end of an item, with the next item below.
            let c = styled(style, "1. First point.\n2. ", "\n3. Third point.");
            assert_eq!(fit(say, say, &c).insert, say, "{style:?}");
            // At the start of a new item.
            for marker in ["2. ", "2.", "- ", "* ", "• ", "b) ", "  - "] {
                let before = format!("1. First point.\n{marker}");
                let inserted = fit(say, say, &styled(style, &before, "")).insert;
                assert_eq!(inserted.trim_start(), say, "{style:?} after {marker:?}");
            }
        }
        // After a finished line, before the next one.
        assert_eq!(fit(say, say, &ctx("1. First point.\n", "\n3. Third point.")).insert, say);
        // Put in front of an item's text, it joins that text's sentence.
        for marker in ["- ", "1. ", "2) ", "* "] {
            let c = ctx(&format!("Intro.\n{marker}"), "API endpoints must authenticate.");
            assert_eq!(fit("All new.", "All new.", &c).insert, "All new ", "after {marker:?}");
        }
        // After a line, before the next line's text (an unsure caret in a
        // Chrome box past a blank line): a space, never glued on.
        assert_eq!(fit("The new.", "The new.", &ctx("First.\n", "API endpoints.")).insert, "The new. ");
        assert_eq!(fit("The new.", "The new.", &ctx("First.", "API endpoints.")).insert, " The new. ");
        // Before the next item, the stop stays.
        assert_eq!(fit("All new.", "All new.", &ctx("1. ", "\n2. Next.")).insert, "All new.");
        // A word after a dash inside a sentence still carries it on.
        assert_eq!(fit("The other one.", "", &ctx("I want this - ", "")).insert, "the other one.");
    }

    #[test]
    fn casual_still_ends_a_finished_line_without_a_stop() {
        let chat = |before: &str| styled(Style::Casual, before, "");
        assert_eq!(fit("The deploy is out", "", &chat("Shipped the new build")).insert, ". The deploy is out");
        // But not after a word a sentence can't end on.
        assert_eq!(fit("The deploy", "", &chat("I was talking about")).insert, " the deploy");
    }

    #[test]
    fn describes_the_cursor_without_the_text() {
        assert_eq!(describe("Hello there.", "and more"), "before: ends \".\", after: starts lower");
        assert_eq!(describe("", ""), "before: empty, after: empty");
        assert_eq!(describe("a b ", "\nX"), "before: ends space, after: starts newline");
        assert_eq!(describe("Into", "Z"), "before: ends lower, after: starts upper");
        assert_eq!(describe("12", "😀"), "before: ends digit, after: starts symbol");
        let line = describe("secret words here", "more secret words");
        assert!(!line.contains("secret") && !line.contains("here"));
    }

    #[test]
    fn a_clause_put_inside_a_sentence_loses_its_stop() {
        let c = ctx("Watch this if I start a sentence one way ", "and want to finish it another way.");
        let f = fit("But don't know what I'm gonna say.", "But don't know what I'm gonna say.", &c);
        assert_eq!(f.insert, "but don't know what I'm gonna say ");
    }

    #[test]
    fn a_word_after_a_sentence_cut_open_carries_it_on() {
        let say = "But don't know what I'm gonna say.";
        for after in ["I want to finish it another way.", "Ryan wants it finished.", "API calls finish it.", "2 more ways."] {
            let c = ctx("Watch this. If I start a sentence one way, ", after);
            assert_eq!(fit(say, say, &c).insert, "but don't know what I'm gonna say ", "before {after:?}");
        }
        // After a finished sentence the next word starts a new one: the stop stays.
        for before in ["That went well. ", "Did it work? ", "Done!\n"] {
            let c = ctx(before, "I think so too.");
            assert_eq!(fit("We should ship it.", "We should ship it.", &c).insert.trim_end(), "We should ship it.", "after {before:?}");
        }
        // At the very start of the field there is no sentence to carry on.
        assert_eq!(fit("Hello there.", "Hello there.", &ctx("", "Ryan here.")).insert, "Hello there. ");
    }

    #[test]
    fn a_sentence_put_inside_one_loses_its_stop_in_code_apps_too() {
        let say = "But don't know what I'm gonna say.";
        let c = styled(Style::Code, "If I start a sentence one way ", "and want to finish it another way.");
        assert_eq!(fit(say, say, &c).insert, "but don't know what I'm gonna say ");
        // A single token is code: its dot stays.
        let c = styled(Style::Code, "x = ", "name");
        assert_eq!(fit("self.", "self.", &c).insert, "self. ");
    }
}
