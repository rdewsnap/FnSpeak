// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Lists said out loud, laid out as lists: "Grocery list, apples, oranges,
//! chicken." becomes a heading and one item per line. Only when a lead-in
//! names the list (or gives a count) and three or more short items follow,
//! so commas in a sentence stay a sentence.

use crate::apps::AppKnowledge;
use crate::context::{DictationContext, Style};
use regex::Regex;
use std::sync::LazyLock;

/// Fewest items that make a list.
const MIN_ITEMS: usize = 3;
/// Most words in one item; longer ones are clauses, not items.
const MAX_ITEM_WORDS: usize = 6;

/// Words that come before "list" in a name for one ("grocery", "the launch").
const LIST_NAME: &str = r"(?:[\w'’-]+\s+){0,3}?(?:check)?list";
/// Lead-ins that are a list by their name.
const NAMED: &str = r"things\s+to\s+(?:do|buy|pack|get|bring)|to-?dos|to\s+dos|ingredients|steps";
/// What's being counted in "here are three things".
const COUNTED: &str = r"things|items|steps|points|reasons|ideas|tasks|questions|changes|issues|updates|risks|bugs|problems|options|goals|priorities|takeaways|fixes|features|notes";
const COUNTS: &[&str] = &["three", "four", "five", "six", "seven", "eight", "nine", "ten"];

/// "Grocery list", "Here's the packing list", "Things to do today",
/// "Ingredients for the cake".
static NAMED_LEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:here(?:'s|’s|\s+is|\s+are)\s+)?(?:(?:my|the|a|our|your|this|next|today's|today’s)\s+)?(?:{LIST_NAME}|{NAMED})\b(?:\s+(?:for|from|to|today|tonight|tomorrow|this|next)\b(?:\s+[\w'’-]+){{0,4}})?"
    ))
    .unwrap()
});

/// "Here are three things", "Can you do three things", "Three risks to
/// watch", with the number in group 1.
static COUNT_LEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:(?:here(?:'s|’s|\s+is|\s+are)|there\s+are)\s+(?:the\s+)?|(?:can\s+you|could\s+you|please|let's|let’s|we\s+need\s+to|i\s+need\s+you\s+to|you\s+need\s+to)\s+(?:do|fix|handle|change|check|try)\s+|the\s+)?({}|[3-9]|10)\s+(?:more\s+)?(?:{COUNTED})\b(?:\s+[\w'’-]+){{0,5}}",
        COUNTS.join("|")
    ))
    .unwrap()
});

/// Notes only: "I need to buy milk, eggs and bread".
static NEED_LEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:i|we)\s+(?:need|have)\s+to\s+(?:buy|pack)").unwrap());

/// Words before the list's noun that make "... list" a sentence about a
/// list, not its name: "I made a list", "it was on the list".
const NOT_A_NAME: &[&str] = &[
    "i", "we", "you", "he", "she", "they", "it", "made", "make", "have", "had", "wrote", "write", "keep", "kept", "need", "got", "is",
    "was", "on", "in", "of", "off", "that", "which",
];

/// Words an item doesn't start with: "My list, honestly, is too long".
const NOT_AN_ITEM: &[&str] = &[
    "is",
    "are",
    "was",
    "were",
    "has",
    "have",
    "had",
    "will",
    "would",
    "can",
    "could",
    "should",
    "might",
    "must",
    "honestly",
    "frankly",
    "basically",
    "really",
    "which",
    "that",
    "who",
    "but",
    "so",
    "because",
    "though",
    "although",
    "i",
    "we",
    "you",
    "they",
    "he",
    "she",
];

/// The noun that names the list, to find the words said before it.
static LIST_NOUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:(?:check)?list|things\s+to|to-?dos|to\s+dos|ingredients|steps)\b").unwrap());
/// Words that don't say what kind of list it is.
const DETERMINERS: &[&str] = &["the", "a", "my", "our", "your", "this", "here's", "here’s", "here", "is", "are"];

/// A lead-in that names a list without the word "list": outside notes it
/// needs a colon, since "The steps, frankly, were confusing" is a sentence.
static BARE_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)^(?:\S+\s+){{0,2}}(?:{NAMED})\b")).unwrap());

/// Kinds of list that get checkboxes in notes.
static TICKABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:to-?dos?|to\s+dos?|things\s+to|grocery|groceries|shopping|packing|checklist|buy|pack|get|pick\s+up)\b").unwrap()
});
static STEPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bsteps\b").unwrap());

/// Something only code has: a path, a call, a flag, an identifier.
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[_/\\(){}\[\]=<>`#$@*|~]|--|\w\.\w|\.\.").unwrap());
/// A list marker at the start of a line.
static MARKED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:[-*•+]\s|\d+[.)]\s|#)").unwrap());
/// A sentence's end: stops, then a space or the end of the line. "Node.js"
/// and "3.5" go on.
static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?]+(?:\s+|$)").unwrap());

const ORDINALS: &[&str] = &["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];

/// Which lead-ins a style takes.
#[derive(Clone, Copy, PartialEq)]
enum Cue {
    /// Notes: named lists, counts, "I need to buy", and "... are X, Y, Z".
    Loose,
    /// Chat, documents and mail: a named list or a count, then the items.
    Named,
    /// Coding agents: a spoken count only.
    Count,
}

#[derive(Clone, Copy, PartialEq)]
enum Marker {
    Bullet,
    Checkbox,
    Number,
}

struct List {
    heading: String,
    items: Vec<String>,
    marker: Marker,
}

/// Coding agents, in their own app or a terminal running one.
fn in_coding_agent(ctx: &DictationContext) -> bool {
    thread_local! {
        static KNOWLEDGE: AppKnowledge = AppKnowledge::builtin();
    }
    // Terminals take in the agents family for its commands; only a direct
    // match puts it first.
    KNOWLEDGE.with(|k| k.resolve(ctx).ids.first().is_some_and(|id| id == "agents"))
}

/// Each line of `text` that is a spoken list, laid out as one, and a list
/// the model already wrote given the marker its kind takes.
pub(super) fn apply(text: &str, style: Style, ctx: &DictationContext) -> String {
    let cue = match style {
        Style::Notes => Cue::Loose,
        Style::Casual | Style::Professional | Style::Email => Cue::Named,
        Style::Code if in_coding_agent(ctx) => Cue::Count,
        Style::Code => return text.to_string(),
    };
    let checkboxes = style == Style::Notes;
    // Documents and mail set a list apart as its own paragraph.
    let gap = if matches!(style, Style::Professional | Style::Email) { "\n\n" } else { "\n" };
    let lines: Vec<String> = text.split('\n').map(|line| lay_out_line(line, cue, checkboxes, gap)).collect();
    let text = lines.join("\n");
    if cue == Cue::Count {
        text
    } else {
        relabel(&text, cue, checkboxes)
    }
}

fn lay_out_line(line: &str, cue: Cue, checkboxes: bool, gap: &str) -> String {
    if line.trim().is_empty() || MARKED.is_match(line) {
        return line.to_string();
    }
    let sentences = sentences(line);
    for i in 0..sentences.len() {
        let found = parse(sentences[i], cue).map(|l| (l, i + 1)).or_else(|| {
            // The lead-in said as a sentence of its own: "Grocery list. Apples, ..."
            let lead = sentences[i].trim().trim_end_matches(['.', ':']);
            let next = sentences.get(i + 1)?;
            lead_in(lead, cue).filter(|(_, rest)| rest.is_empty())?;
            if needs_colon(lead, cue) || next.trim_end().ends_with('?') {
                return None;
            }
            parse_items_after(lead, next, cue).map(|l| (l, i + 2))
        });
        let Some((list, end)) = found else { continue };
        let mut block = vec![format!("{}:", capitalize(&list.heading))];
        for (n, item) in list.items.iter().enumerate() {
            let marker = match list.marker {
                Marker::Number => format!("{}. ", n + 1),
                Marker::Checkbox if checkboxes => "- [ ] ".to_string(),
                Marker::Checkbox | Marker::Bullet => "- ".to_string(),
            };
            block.push(format!("{marker}{}", capitalize(item)));
        }
        let mut out = String::new();
        let before = sentences[..i].concat();
        if !before.trim().is_empty() {
            out.push_str(before.trim_end());
            out.push_str(gap);
        }
        out.push_str(&block.join("\n"));
        let after = sentences[end..].concat();
        if !after.trim().is_empty() {
            out.push_str(gap);
            out.push_str(&lay_out_line(after.trim(), cue, checkboxes, gap));
        }
        return out;
    }
    line.to_string()
}

/// Each sentence of `line` with the space after it. "Dr. Patel" and "J. R."
/// don't end one.
fn sentences(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for m in SENTENCE_END.find_iter(line) {
        let word = line[start..m.start()].rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or("");
        let short_form = m.as_str().trim_end() == "."
            && m.end() < line.len()
            && (word.chars().count() == 1 || super::ABBREVIATIONS.contains(&word.to_lowercase().as_str()));
        if short_form {
            continue;
        }
        out.push(&line[start..m.end()]);
        start = m.end();
    }
    if start < line.len() {
        out.push(&line[start..]);
    }
    out
}

/// One sentence that's a lead-in followed by its items.
fn parse(sentence: &str, cue: Cue) -> Option<List> {
    let body = sentence.trim();
    if body.ends_with('?') {
        return None;
    }
    let body = body.trim_end_matches(['.', '!', ';']);
    let (lead, rest) = lead_in(body, cue)?;
    if rest.is_empty() {
        return None;
    }
    parse_items_after(lead, rest, cue)
}

/// The lead-in at the start of `body`, and what follows its separator.
fn lead_in(body: &str, cue: Cue) -> Option<(&str, &str)> {
    let named = || NAMED_LEAD.find(body).filter(|m| names_a_list(m.as_str()));
    let need = || NEED_LEAD.find(body);
    let candidates: Vec<(regex::Match, bool)> = match cue {
        Cue::Count => COUNT_LEAD.find(body).map(|m| (m, false)).into_iter().collect(),
        Cue::Named => [COUNT_LEAD.find(body), named()].into_iter().flatten().map(|m| (m, false)).collect(),
        Cue::Loose => [COUNT_LEAD.find(body).map(|m| (m, true)), named().map(|m| (m, true)), need().map(|m| (m, true))]
            .into_iter()
            .flatten()
            .collect(),
    };
    for (m, loose) in candidates {
        let lead = m.as_str();
        let after = &body[m.end()..];
        if after.trim().is_empty() {
            return Some((lead, ""));
        }
        if needs_colon(lead, cue) && !after.trim_start().starts_with(':') {
            continue;
        }
        if let Some(rest) = separator(after, loose && names_a_kind(lead), NEED_LEAD.is_match(lead)) {
            return Some((lead, rest));
        }
    }
    None
}

/// Outside notes, "Steps" or "Ingredients" on its own needs a colon after it.
fn needs_colon(lead: &str, cue: Cue) -> bool {
    cue == Cue::Named && !COUNT_LEAD.is_match(lead) && BARE_NAME.is_match(lead) && !lead.to_lowercase().ends_with("list")
}

/// Says what kind of list, not just "the list": "the grocery list", "next
/// steps". Only those take "is"/"are" before the items.
fn names_a_kind(lead: &str) -> bool {
    lead.split_whitespace().filter(|w| !DETERMINERS.contains(&w.to_lowercase().as_str())).count() >= 2
}

/// The items after a lead-in's ":" or ",". Notes also takes "is"/"are"
/// ("Next steps are ..."), and "I need to buy" needs nothing.
fn separator(after: &str, loose: bool, needs_nothing: bool) -> Option<&str> {
    static SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:[:,]|\s[-–—])\s*").unwrap());
    static COPULA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s+(?:is|are)\s*:?\s+").unwrap());
    if let Some(m) = SEP.find(after) {
        return Some(&after[m.end()..]);
    }
    if loose {
        if let Some(m) = COPULA.find(after) {
            return Some(&after[m.end()..]);
        }
        if needs_nothing && after.starts_with(char::is_whitespace) {
            return Some(after.trim_start());
        }
    }
    None
}

fn names_a_list(lead: &str) -> bool {
    let before = LIST_NOUN.find(lead).map_or(lead, |m| &lead[..m.start()]);
    let before = before.trim_start_matches(|c: char| !c.is_alphabetic());
    let mut words = before.split_whitespace().map(str::to_lowercase).peekable();
    // "Here is the packing list": the "is" there is part of "here is".
    if words.peek().is_some_and(|w| w == "here") {
        words.next();
        words.next_if(|w| w == "is" || w == "are");
    }
    !words.any(|w| NOT_A_NAME.contains(&w.as_str()))
}

fn parse_items_after(lead: &str, rest: &str, cue: Cue) -> Option<List> {
    let rest = rest.trim().trim_end_matches(['.', '!', ';']);
    let (mut items, split_and) = split_items(rest)?;
    let count = COUNT_LEAD.captures(lead).map(|c| count_of(&c[1]));
    // "three things, milk, eggs, mac and cheese": the count says the "and"
    // belongs to the last item.
    if count == Some(items.len() - 1) && split_and {
        let last = items.pop().unwrap_or_default();
        if let Some(prev) = items.last_mut() {
            *prev = format!("{prev} and {last}");
        }
    }
    if let Some(n) = count {
        if items.len() != n {
            return None;
        }
    }
    let ordinals = items.len() >= MIN_ITEMS
        && items.iter().enumerate().all(|(i, item)| first_word(item).eq_ignore_ascii_case(ORDINALS.get(i).copied().unwrap_or("")));
    if ordinals {
        for (i, item) in items.iter_mut().enumerate() {
            *item = item[ORDINALS[i].len()..].trim_start_matches([',', ':', ' ']).to_string();
        }
    }
    if items.iter().any(|i| NOT_AN_ITEM.contains(&first_word(i).to_lowercase().as_str())) {
        return None;
    }
    if items.iter().any(|i| i.is_empty() || i.split_whitespace().count() > MAX_ITEM_WORDS || (cue == Cue::Count && CODE.is_match(i))) {
        return None;
    }
    if cue == Cue::Count && count.is_none() {
        return None;
    }
    let marker = if count.is_some() || ordinals || STEPS.is_match(lead) {
        Marker::Number
    } else if TICKABLE.is_match(lead) {
        Marker::Checkbox
    } else {
        Marker::Bullet
    };
    Some(List { heading: lead.trim().to_string(), items, marker })
}

/// "A, B, C", "A, B and C", "A, B, and C": three or more, or nothing. Also
/// says whether the last two came from splitting at "and".
fn split_items(text: &str) -> Option<(Vec<String>, bool)> {
    let mut parts: Vec<String> = text.split(',').map(|p| p.trim().to_string()).collect();
    let last = parts.pop()?;
    let mut split_and = false;
    if let Some(tail) = strip_word(&last, "and").or_else(|| strip_word(&last, "or")) {
        parts.push(tail.to_string());
    } else if let Some(at) = last.rfind(" and ") {
        parts.push(last[..at].trim().to_string());
        parts.push(last[at + 5..].trim().to_string());
        split_and = true;
    } else {
        parts.push(last);
    }
    (parts.len() >= MIN_ITEMS).then_some((parts, split_and))
}

fn strip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let (first, rest) = text.split_once(char::is_whitespace)?;
    first.eq_ignore_ascii_case(word).then(|| rest.trim())
}

fn first_word(text: &str) -> &str {
    text.split(|c: char| !c.is_alphabetic()).next().unwrap_or("")
}

fn count_of(word: &str) -> usize {
    word.parse().unwrap_or_else(|_| COUNTS.iter().position(|c| c.eq_ignore_ascii_case(word)).map_or(0, |i| i + 3))
}

/// A heading the rules would have made ("Grocery list:") over "- " lines
/// the model wrote: the lines get the marker the list's kind takes.
fn relabel(text: &str, cue: Cue, checkboxes: bool) -> String {
    let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
    let mut i = 0;
    while i < lines.len() {
        let heading = lines[i].trim().to_string();
        let Some(lead) = heading.strip_suffix(':') else {
            i += 1;
            continue;
        };
        let items: Vec<usize> = (i + 1..lines.len()).take_while(|&j| lines[j].starts_with("- ") && !lines[j].starts_with("- [")).collect();
        let named = matches!(lead_in(lead, cue), Some((_, "")));
        if !named || items.len() < MIN_ITEMS - 1 {
            i += 1;
            continue;
        }
        let count = COUNT_LEAD.captures(lead).map(|c| count_of(&c[1]));
        let numbered = count.is_some() || STEPS.is_match(lead);
        let tick = checkboxes && !numbered && TICKABLE.is_match(lead);
        if count.is_none_or(|n| n == items.len()) {
            for (n, &j) in items.iter().enumerate() {
                let body = lines[j][2..].to_string();
                if numbered {
                    lines[j] = format!("{}. {body}", n + 1);
                } else if tick {
                    lines[j] = format!("- [ ] {body}");
                }
            }
        }
        i += items.len() + 1;
    }
    lines.join("\n")
}

/// The first letter capitalized, unless the word has capitals of its own
/// ("iPhone", "eBay").
fn capitalize(text: &str) -> String {
    let word = text.split_whitespace().next().unwrap_or("");
    if word.chars().skip(1).any(char::is_uppercase) {
        return text.to_string();
    }
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use crate::context::{DictationContext, Style};
    use crate::style_rules::apply_with;

    fn ctx(app: &str, title: &str, before: &str) -> DictationContext {
        DictationContext { app_id: app.into(), window_title: title.into(), text_before: before.into(), ..Default::default() }
    }
    fn notes(text: &str) -> String {
        apply_with(text, Style::Notes, &ctx("com.apple.Notes", "", ""), true)
    }
    fn casual(text: &str) -> String {
        apply_with(text, Style::Casual, &ctx("com.tinyspeck.slackmacgap", "", ""), true)
    }
    fn professional(text: &str) -> String {
        apply_with(text, Style::Professional, &ctx("com.microsoft.Word", "", ""), true)
    }
    fn email(text: &str, before: &str) -> String {
        apply_with(text, Style::Email, &ctx("com.apple.mail", "", before), true)
    }
    fn agent(text: &str) -> String {
        apply_with(text, Style::Code, &ctx("com.mitchellh.ghostty", "✳ Claude Code", ""), true)
    }
    fn editor(text: &str) -> String {
        apply_with(text, Style::Code, &ctx("com.microsoft.VSCode", "", ""), true)
    }

    // Keep-as-is cases first.

    #[test]
    fn comma_lists_inside_prose_stay_sentences() {
        for text in [
            "I talked to Sam, Priya and Jo about it.",
            "Grabbing milk, eggs and bread on the way home.",
            "We met with Acme, Globex and Initech last week to discuss pricing.",
        ] {
            assert!(!notes(text).contains('\n'), "{text}");
            assert_eq!(casual(text), text.trim_end_matches('.'));
            assert_eq!(professional(text), text);
            assert_eq!(email(text, "Hi Jo,\n\n"), text);
        }
    }

    #[test]
    fn talking_about_a_list_is_not_a_list() {
        for text in [
            "The list of things we discussed was long.",
            "The list of open questions is long, so we'll cover it next week.",
            "My to-do list is getting out of hand.",
        ] {
            assert!(!notes(text).contains('\n'), "{text}");
            assert_eq!(professional(text), text);
        }
    }

    #[test]
    fn addresses_and_dates_keep_their_commas() {
        for text in [
            "Send it to 42 Elm Street, Portland, Oregon.",
            "Lunch with Sam on Monday, March third, 2027.",
            "Our address is 10 Downing Street, London, SW1A 2AA.",
        ] {
            assert!(!notes(text).contains('\n'), "{text}");
            assert_eq!(professional(text), text);
            assert_eq!(email(text, "Hi Jo,\n\n"), text);
        }
    }

    #[test]
    fn two_items_are_not_a_list() {
        assert_eq!(notes("Grocery list, apples and oranges."), "Grocery list, apples and oranges");
        assert_eq!(professional("Here are two things, the demo and the budget."), "Here are two things, the demo and the budget.");
    }

    #[test]
    fn long_clauses_are_not_list_items() {
        let text = "To do list, call the landlord about the leak under the kitchen sink, finish the quarterly report before the board meeting, book flights.";
        assert_eq!(notes(text), text);
    }

    #[test]
    fn names_in_email_prose_stay_prose() {
        assert_eq!(
            email("Hi Jo, I spoke with Sam, Priya and Alex about the launch. Thanks, Ryan.", ""),
            "Hi Jo,\n\nI spoke with Sam, Priya and Alex about the launch.\n\nThanks,\nRyan"
        );
        let guests = "The guest list is Sam, Priya, Jo and Alex.";
        assert_eq!(email(guests, "Hi Jo,\n\n"), guests);
        assert_eq!(professional(guests), guests);
    }

    #[test]
    fn code_without_a_count_is_never_a_list() {
        for text in [
            "Look at the parser, the lexer and the tests.",
            "To do list, fix the parser, update the lexer, run the tests.",
            "Shopping list, milk, eggs, bread.",
        ] {
            assert_eq!(agent(text), text);
            assert_eq!(editor(text), text);
        }
    }

    #[test]
    fn asides_between_commas_are_not_items() {
        for text in ["My list, honestly, is too long, messy, and old.", "The steps, frankly, were confusing, long, and badly written."] {
            assert!(!notes(text).contains('\n'), "{text}");
            assert_eq!(professional(text), text);
        }
    }

    #[test]
    fn outside_notes_a_bare_name_needs_a_colon() {
        assert_eq!(professional("Steps, preheat the oven, mix the batter, bake it."), "Steps, preheat the oven, mix the batter, bake it.");
        assert_eq!(
            professional("Steps: preheat the oven, mix the batter, bake it."),
            "Steps:\n1. Preheat the oven\n2. Mix the batter\n3. Bake it"
        );
        assert_eq!(casual("Things to do today, laundry, gym, groceries."), "Things to do today, laundry, gym, groceries");
        assert_eq!(casual("Things to do today: laundry, gym, groceries."), "Things to do today:\n- Laundry\n- Gym\n- Groceries");
    }

    #[test]
    fn a_lead_in_alone_needs_items_after_it() {
        for text in ["Next steps. We talked to Sam, Jo and Priya.", "Ingredients. Do we have eggs, flour, or sugar?"] {
            assert!(!notes(text).contains('\n'), "{text}");
            assert_eq!(casual(text), text.trim_end_matches('.'));
            assert_eq!(professional(text), text);
        }
        let steps = "Steps. Preheat the oven, mix the batter, bake it.";
        assert_eq!(professional(steps), steps);
        assert_eq!(professional("Packing list. Tent, stove, sleeping bags."), "Packing list:\n- Tent\n- Stove\n- Sleeping bags");
    }

    #[test]
    fn people_are_not_a_shopping_list() {
        for text in ["I need to get Sam, Jo and Priya to sign off.", "I need to pick up Sam, Jo and Priya from school."] {
            assert!(!notes(text).contains('\n'), "{text}");
        }
    }

    #[test]
    fn describing_a_list_is_not_one() {
        for text in ["The list is long, messy and outdated.", "The steps are slow, confusing and badly documented."] {
            assert!(!notes(text).contains('\n'), "{text}");
        }
        assert_eq!(notes("The grocery list is milk, eggs, bread."), "The grocery list:\n- [ ] Milk\n- [ ] Eggs\n- [ ] Bread");
    }

    #[test]
    fn a_count_keeps_and_inside_the_last_item() {
        assert_eq!(
            notes("Here are three things to buy, milk, eggs, mac and cheese."),
            "Here are three things to buy:\n1. Milk\n2. Eggs\n3. Mac and cheese"
        );
    }

    #[test]
    fn abbreviations_stay_inside_an_item() {
        assert_eq!(
            notes("To do list, gym, pick up meds, call Dr. Patel."),
            "To do list:\n- [ ] Gym\n- [ ] Pick up meds\n- [ ] Call Dr. Patel"
        );
    }

    #[test]
    fn here_is_and_qualifiers_still_name_a_list() {
        assert_eq!(
            professional("Here is the packing list, tent, stove, sleeping bags."),
            "Here is the packing list:\n- Tent\n- Stove\n- Sleeping bags"
        );
        assert_eq!(
            notes("Things to do for the party on Saturday, balloons, cake, music."),
            "Things to do for the party on Saturday:\n- [ ] Balloons\n- [ ] Cake\n- [ ] Music"
        );
    }

    #[test]
    fn a_count_needs_the_items_to_match_it() {
        let text = "Here are three things, the demo, the budget, the hiring plan, and the offsite.";
        assert_eq!(professional(text), text);
    }

    #[test]
    fn the_setting_turns_lists_off() {
        let off = |text: &str, style, c: &DictationContext| apply_with(text, style, c, false);
        assert_eq!(
            off("Grocery list, apples, oranges, chicken.", Style::Notes, &ctx("com.apple.Notes", "", "")),
            "Grocery list, apples, oranges, chicken"
        );
        let text = "Here are three things, fix the login bug, update the readme, and bump the version.";
        assert_eq!(off(text, Style::Code, &ctx("com.mitchellh.ghostty", "✳ Claude Code", "")), text);
        // Spoken bullets are a command, not a guess: they stay on.
        assert_eq!(off("Bullet point milk. Bullet point eggs.", Style::Notes, &ctx("com.apple.Notes", "", "")), "- Milk\n- Eggs");
    }

    // Lists.

    #[test]
    fn notes_lays_out_a_named_list() {
        assert_eq!(notes("Grocery list, apples, oranges, chicken."), "Grocery list:\n- [ ] Apples\n- [ ] Oranges\n- [ ] Chicken");
        assert_eq!(notes("Reading list, Dune, Piranesi, The Overstory."), "Reading list:\n- Dune\n- Piranesi\n- The Overstory");
        assert_eq!(
            notes("Ingredients: two eggs, a cup of flour, and a pinch of salt."),
            "Ingredients:\n- Two eggs\n- A cup of flour\n- A pinch of salt"
        );
    }

    #[test]
    fn checkboxes_for_things_to_do_and_buy() {
        assert_eq!(
            notes("Packing list, passport, charger, sunscreen and a hat."),
            "Packing list:\n- [ ] Passport\n- [ ] Charger\n- [ ] Sunscreen\n- [ ] A hat"
        );
        assert_eq!(
            notes("To do list, call the dentist, renew the car insurance, email Dana."),
            "To do list:\n- [ ] Call the dentist\n- [ ] Renew the car insurance\n- [ ] Email Dana"
        );
        assert_eq!(notes("Things to do today, laundry, gym, groceries."), "Things to do today:\n- [ ] Laundry\n- [ ] Gym\n- [ ] Groceries");
        assert_eq!(notes("To-dos: laundry, gym, groceries."), "To-dos:\n- [ ] Laundry\n- [ ] Gym\n- [ ] Groceries");
        assert_eq!(notes("Shopping list: milk, eggs, bread."), "Shopping list:\n- [ ] Milk\n- [ ] Eggs\n- [ ] Bread");
        assert_eq!(notes("Launch checklist, docs, changelog, tweet."), "Launch checklist:\n- [ ] Docs\n- [ ] Changelog\n- [ ] Tweet");
        assert_eq!(
            notes("I need to buy milk, eggs, bread and coffee."),
            "I need to buy:\n- [ ] Milk\n- [ ] Eggs\n- [ ] Bread\n- [ ] Coffee"
        );
    }

    #[test]
    fn numbers_for_counts_steps_and_ordinals() {
        assert_eq!(
            notes("Here are four things to fix, the login bug, the slow search, the broken export, and the dark mode colors."),
            "Here are four things to fix:\n1. The login bug\n2. The slow search\n3. The broken export\n4. The dark mode colors"
        );
        assert_eq!(
            notes("Steps, preheat the oven, mix the batter, bake for twenty minutes."),
            "Steps:\n1. Preheat the oven\n2. Mix the batter\n3. Bake for twenty minutes"
        );
        assert_eq!(
            notes("Morning routine list, first stretch, second shower, third coffee."),
            "Morning routine list:\n1. Stretch\n2. Shower\n3. Coffee"
        );
        assert_eq!(notes("Three things to remember: keys, wallet, phone."), "Three things to remember:\n1. Keys\n2. Wallet\n3. Phone");
    }

    #[test]
    fn text_around_a_list_keeps_its_own_lines() {
        assert_eq!(
            notes("Saturday plans. Grocery list, apples, oranges, chicken. Call mom after."),
            "Saturday plans\nGrocery list:\n- [ ] Apples\n- [ ] Oranges\n- [ ] Chicken\nCall mom after"
        );
        assert_eq!(notes("Grocery list. Apples, oranges, chicken."), "Grocery list:\n- [ ] Apples\n- [ ] Oranges\n- [ ] Chicken");
    }

    #[test]
    fn prose_items_may_have_dots() {
        assert_eq!(notes("Stack list, Node.js, React, Postgres."), "Stack list:\n- Node.js\n- React\n- Postgres");
    }

    #[test]
    fn items_keep_their_own_capitals() {
        assert_eq!(
            notes("Shopping list, iPhone case, eBay order, AA batteries."),
            "Shopping list:\n- [ ] iPhone case\n- [ ] eBay order\n- [ ] AA batteries"
        );
    }

    #[test]
    fn a_list_the_model_already_made_gets_the_right_marker() {
        assert_eq!(notes("Grocery list:\n- Apples\n- Oranges\n- Chicken"), "Grocery list:\n- [ ] Apples\n- [ ] Oranges\n- [ ] Chicken");
        assert_eq!(
            notes("Steps:\n- Preheat the oven\n- Mix the batter\n- Bake it"),
            "Steps:\n1. Preheat the oven\n2. Mix the batter\n3. Bake it"
        );
        // Ticked items and other lists are left alone.
        assert_eq!(notes("Grocery list:\n- [x] Apples\n- [ ] Oranges"), "Grocery list:\n- [x] Apples\n- [ ] Oranges");
        assert_eq!(notes("Ideas:\n- Demo\n- FAQ"), "Ideas:\n- Demo\n- FAQ");
    }

    #[test]
    fn laying_out_is_idempotent() {
        for laid_out in
            ["Grocery list:\n- [ ] Apples\n- [ ] Oranges\n- [ ] Chicken", "Steps:\n1. Preheat the oven\n2. Mix the batter\n3. Bake it"]
        {
            assert_eq!(notes(laid_out), laid_out);
        }
    }

    #[test]
    fn casual_needs_a_named_list_or_a_count() {
        assert_eq!(casual("Shopping list, milk, eggs, bread."), "Shopping list:\n- Milk\n- Eggs\n- Bread");
        assert_eq!(
            casual("Here are three things for tomorrow, the demo, the budget, and the hiring plan."),
            "Here are three things for tomorrow:\n1. The demo\n2. The budget\n3. The hiring plan"
        );
        // Notes-only lead-ins are a sentence in chat.
        assert_eq!(casual("I need to buy milk, eggs, bread and coffee."), "I need to buy milk, eggs, bread and coffee");
    }

    #[test]
    fn professional_lists_and_paragraphs() {
        assert_eq!(
            professional("Here are the three risks, vendor delays, budget overruns, and staff turnover."),
            "Here are the three risks:\n1. Vendor delays\n2. Budget overruns\n3. Staff turnover"
        );
        assert_eq!(
            professional("The launch checklist, update the docs, notify support, publish the changelog."),
            "The launch checklist:\n- Update the docs\n- Notify support\n- Publish the changelog"
        );
        assert_eq!(
            professional("We are close. Here are the three risks: vendor delays, budget overruns, and staff turnover. More next week."),
            "We are close.\n\nHere are the three risks:\n1. Vendor delays\n2. Budget overruns\n3. Staff turnover\n\nMore next week."
        );
        // "Next steps are ..." is a sentence outside notes.
        let steps = "Next steps are to finish the migration, write the runbook, and schedule the review.";
        assert_eq!(professional(steps), steps);
    }

    #[test]
    fn email_list_sits_between_greeting_and_sign_off() {
        assert_eq!(
            email("Hi Sam, here's the packing list, tent, stove, sleeping bags. Thanks, Ryan.", ""),
            "Hi Sam,\n\nHere's the packing list:\n- Tent\n- Stove\n- Sleeping bags\n\nThanks,\nRyan"
        );
        assert_eq!(
            email("Hi team, here are three updates, the beta is live, pricing is final, and the docs ship Friday. Best, Lee.", ""),
            "Hi team,\n\nHere are three updates:\n1. The beta is live\n2. Pricing is final\n3. The docs ship Friday\n\nBest,\nLee"
        );
    }

    #[test]
    fn coding_agents_number_a_spoken_count() {
        assert_eq!(
            agent("Here are three things, fix the login bug, update the readme, and bump the version."),
            "Here are three things:\n1. Fix the login bug\n2. Update the readme\n3. Bump the version"
        );
        assert_eq!(
            apply_with(
                "Can you do three things, add tests for the parser, run cargo test, and open a PR.",
                Style::Code,
                &ctx("com.anthropic.claudefordesktop", "", ""),
                true
            ),
            "Can you do three things:\n1. Add tests for the parser\n2. Run cargo test\n3. Open a PR"
        );
    }

    #[test]
    fn code_style_never_lists_in_editors_or_around_code() {
        let text = "Here are three things, fix the login bug, update the readme, and bump the version.";
        assert_eq!(editor(text), text);
        assert_eq!(apply_with(text, Style::Code, &ctx("com.apple.Terminal", "zsh", ""), true), text);
        let commands = "Here are three things, cd ../api, run npm test, and git push --force.";
        assert_eq!(agent(commands), commands);
        let names = "Here are three things, rename user_id, fix parseConfig(), and update app.tsx.";
        assert_eq!(agent(names), names);
    }
}
