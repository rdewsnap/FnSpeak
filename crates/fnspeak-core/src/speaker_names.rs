// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Putting names to the far-side voices of a meeting.
//!
//! Voices come out of [`crate::speakers`] as "Speaker 1", "Speaker 2". This
//! turns them into the names of the people in the meeting, from what was
//! said, never from how anyone sounds:
//!
//! - The only names it will ever use are the meeting's participants (the
//!   calendar invite, or names the user typed). Never the contact list,
//!   never a name it heard that isn't on that list.
//! - With one other participant and one far-side voice, that voice is them.
//! - Otherwise each voice collects votes. Someone addressed by name ("Ana,
//!   what do you think?", "hi Ana", "over to you, Ana") and then answered
//!   by a different far-side voice gives that voice a vote for the name.
//!   "Thanks, Ana" points back: the voice that spoke just before gets the
//!   vote. Introducing yourself ("hi, it's Sam", "this is Sam", "I'm Sam")
//!   counts double for the voice that said it.
//! - A voice gets a name only when the votes agree; see [`MIN_VOTES`] and
//!   [`MIN_SHARE`]. Two voices never get the same name, and a voice that
//!   addressed someone by name is never given that name. Unsure means it
//!   stays "Speaker N".
//!
//! Nothing here touches audio or voice fingerprints. It reads transcript
//! text, speaker labels and times, so it can run again on any stored
//! meeting.

use crate::notes::{SPEAKER_ME, SPEAKER_OTHERS};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A voice needs at least this many votes for one name. An introduction is
/// worth two on its own; one person being addressed and answered isn't
/// enough, because the next voice is often someone else jumping in.
pub const MIN_VOTES: u32 = 2;

/// And that name needs at least this share of all the voice's votes, so a
/// voice whose votes are split between names keeps its number.
pub const MIN_SHARE: f32 = 2.0 / 3.0;

/// Votes from an introduction ("this is Sam") count this many times.
pub const INTRO_WEIGHT: u32 = 2;

/// An answer has to start within this long of the question ending (and a
/// "thanks, Ana" within this long of Ana stopping) to count.
pub const ANSWER_WINDOW_MS: i64 = 10_000;

/// One stretch of the transcript, in the order it was said.
#[derive(Clone, Debug, PartialEq)]
pub struct Line<'a> {
    pub speaker: &'a str,
    pub text: &'a str,
    pub started_ms: i64,
    pub ended_ms: i64,
}

/// Whether a stored speaker is a numbered far-side voice ("Speaker 3"),
/// the kind that gets named.
pub fn is_voice_label(speaker: &str) -> bool {
    speaker.strip_prefix("Speaker ").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A participant as a name to show and the words that mean them.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// What goes in the transcript: the first name, or the full name when
    /// two participants share a first name.
    pub name: String,
    /// Lowercase word sequences that refer to them: the full name, and the
    /// first name when nobody else has it.
    keys: Vec<Vec<String>>,
}

/// The participants as candidates, in order, skipping blanks and repeats.
/// An invite that only has an email address gives the first part of it
/// ("ana.lopez@…" is Ana).
pub fn candidates(participants: &[String]) -> Vec<Candidate> {
    let mut full: Vec<Vec<String>> = Vec::new();
    for p in participants {
        let words = participant_words(p);
        if !words.is_empty() && !full.contains(&words) {
            full.push(words);
        }
    }
    let mut first_count: HashMap<&str, usize> = HashMap::new();
    for words in &full {
        *first_count.entry(words[0].as_str()).or_default() += 1;
    }
    full.iter()
        .map(|words| {
            let unique_first = first_count[words[0].as_str()] == 1;
            let shown: Vec<String> = if unique_first { vec![words[0].clone()] } else { words.clone() };
            let name = shown.iter().map(|w| capitalise(w)).collect::<Vec<_>>().join(" ");
            let mut keys = vec![words.clone()];
            if unique_first && words.len() > 1 {
                keys.push(vec![words[0].clone()]);
            }
            Candidate { name, keys }
        })
        .collect()
}

/// Lowercase name words of one participant entry.
fn participant_words(p: &str) -> Vec<String> {
    let p = p.trim();
    let base = match p.split_once('@') {
        // Only the first word of an address is safely a name.
        Some((local, _)) => local.split(['.', '_', '-', '+']).next().unwrap_or("").to_string(),
        None => p.to_string(),
    };
    base.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .filter(|w| w.chars().any(char::is_alphabetic))
        .map(str::to_lowercase)
        .collect()
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word { orig: String, lower: String },
    Punct(char),
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<Token>| {
        let w = word.trim_matches(|c| c == '\'' || c == '’').to_string();
        if !w.is_empty() {
            out.push(Token::Word { lower: w.to_lowercase().replace('’', "'"), orig: w });
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() || c == '\'' || c == '’' || (c == '-' && !word.is_empty()) {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            if matches!(c, ',' | '.' | '?' | '!' | ';' | ':') {
                out.push(Token::Punct(c));
            }
        }
    }
    flush(&mut word, &mut out);
    out
}

fn is_boundary(t: &Token) -> bool {
    matches!(t, Token::Punct('.' | '?' | '!'))
}

/// Words that can come before an introduction without making it something
/// else: "um, hi everyone, I'm Sam".
const LEAD_IN: &[&str] = &[
    "um",
    "uh",
    "er",
    "erm",
    "so",
    "yeah",
    "yes",
    "oh",
    "okay",
    "ok",
    "well",
    "hi",
    "hey",
    "hello",
    "and",
    "sorry",
    "morning",
    "afternoon",
    "evening",
    "good",
    "everyone",
    "everybody",
    "all",
    "guys",
    "folks",
    "there",
    "again",
];
const INTROS: &[&[&str]] =
    &[&["i'm"], &["i", "am"], &["it's"], &["it", "is"], &["this", "is"], &["my", "name", "is"], &["my", "name's"], &["name's"]];
const GREETINGS: &[&str] = &["hi", "hey", "hello", "morning", "welcome"];
const HAND_OVERS: &[&[&str]] = &[&["over", "to", "you"], &["go", "ahead"], &["go", "on"], &["your", "turn"], &["floor", "is", "yours"]];
const QUESTION_OPENERS: &[&str] =
    &["what", "how", "do", "did", "can", "could", "would", "will", "are", "have", "any", "where", "when", "why", "shall"];
const THANKS: &[&[&str]] = &[&["thanks"], &["thank", "you"], &["cheers"], &["thanks", "so", "much"], &["thank", "you", "so", "much"]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mention {
    /// The speaker said it's them.
    Intro,
    /// Said to whoever speaks next.
    Forward,
    /// Said to whoever spoke last.
    Back,
}

/// Each participant (by index) the text names in a way that says who's
/// who, and how.
fn mentions(text: &str, candidates: &[Candidate]) -> Vec<(usize, Mention)> {
    let toks = tokens(text);
    // In all-caps text capitals say nothing; otherwise a name has one.
    let shouting = !text.chars().any(char::is_lowercase);
    let mut found = Vec::new();
    for i in 0..toks.len() {
        for (c, cand) in candidates.iter().enumerate() {
            // Longest key first, so "Ana Lopez" isn't also counted as "Ana".
            let Some(len) = cand.keys.iter().filter(|k| matches_at(&toks, i, k, shouting)).map(Vec::len).max() else { continue };
            if let Some(kind) = classify(&toks, i, i + len) {
                found.push((c, kind));
            }
        }
    }
    found
}

fn matches_at(toks: &[Token], at: usize, key: &[String], shouting: bool) -> bool {
    key.iter().enumerate().all(|(n, k)| match toks.get(at + n) {
        Some(Token::Word { orig, lower }) => lower == k && (shouting || orig.chars().next().is_some_and(char::is_uppercase)),
        _ => false,
    })
}

/// How a name at `toks[start..end]` is being used, if in a way that tells
/// us who someone is. A name that's just talked about ("Ana said…") isn't.
fn classify(toks: &[Token], start: usize, end: usize) -> Option<Mention> {
    let sentence_start = toks[..start].iter().rposition(is_boundary).map_or(0, |p| p + 1);
    let sentence_end = toks[end..].iter().position(is_boundary).map_or(toks.len(), |p| end + p);
    let before: Vec<&str> = words(&toks[sentence_start..start]);
    let next = toks.get(end);
    let prev = start.checked_sub(1).map(|p| &toks[p]);
    let question = matches!(toks.get(sentence_end), Some(Token::Punct('?')));

    // "I'm Sam", "um, hi all, this is Sam", "Sam here".
    for intro in INTROS {
        if before.len() >= intro.len()
            && before.ends_with(intro)
            && before[..before.len() - intro.len()].iter().all(|w| LEAD_IN.contains(w))
        {
            return Some(Mention::Intro);
        }
    }
    if before.iter().all(|w| LEAD_IN.contains(w))
        && matches!(next, Some(Token::Word { lower, .. }) if lower == "here")
        && !matches!(toks.get(end + 1), Some(Token::Word { .. }))
    {
        return Some(Mention::Intro);
    }
    if THANKS.iter().any(|t| before.ends_with(t)) {
        return Some(Mention::Back);
    }
    if before.last().is_some_and(|w| GREETINGS.contains(w)) || HAND_OVERS.iter().any(|h| before.ends_with(h)) {
        return Some(Mention::Forward);
    }
    // "Ana, what do you think?", "What do you think, Ana?", "Ana?"
    let set_off_after = matches!(next, None | Some(Token::Punct(',' | '?')));
    let set_off_before = before.is_empty() || matches!(prev, Some(Token::Punct(',')));
    if question && (set_off_after || set_off_before) {
        return Some(Mention::Forward);
    }
    // "Ana, can you take that one" without a question mark, or with no
    // punctuation at all: "Ana what do you think".
    let asks_them = words(&toks[end..sentence_end]).iter().any(|w| matches!(*w, "you" | "your" | "you're" | "you've"));
    let opens_question = matches!(next, Some(Token::Word { lower, .. }) if QUESTION_OPENERS.contains(&lower.as_str()));
    if before.is_empty() && (matches!(next, Some(Token::Punct(','))) || opens_question) && asks_them {
        return Some(Mention::Forward);
    }
    None
}

fn words(toks: &[Token]) -> Vec<&str> {
    toks.iter()
        .filter_map(|t| match t {
            Token::Word { lower, .. } => Some(lower.as_str()),
            Token::Punct(_) => None,
        })
        .collect()
}

/// Names for the meeting's far-side voices, as stored label → name.
///
/// `lines` is the transcript in any order. `fixed` holds names already
/// given (by the user): those labels are left alone and their names aren't
/// given to anyone else. Only numbered voices get names, plus plain
/// "others" in a one-on-one call recorded without telling voices apart.
pub fn name_speakers(lines: &[Line], participants: &[String], fixed: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let all = candidates(participants);
    let taken: BTreeSet<String> = fixed.values().map(|n| n.to_lowercase()).collect();
    let mut lines: Vec<&Line> = lines.iter().filter(|l| !l.text.trim().is_empty()).collect();
    lines.sort_by_key(|l| (l.started_ms, l.ended_ms));

    let voices: BTreeSet<&str> = lines.iter().map(|l| l.speaker).filter(|s| is_voice_label(s)).collect();
    let nameable = |s: &str| !fixed.contains_key(s) && (is_voice_label(s) || (voices.is_empty() && s == SPEAKER_OTHERS));

    // votes[speaker][candidate]
    let mut votes: BTreeMap<&str, BTreeMap<usize, u32>> = BTreeMap::new();
    // Names a voice used for someone else, and names that turned out to be
    // the user's own (they answered to it).
    let mut said_to_others: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    let mut answered_by_me: BTreeMap<usize, u32> = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        for (cand, kind) in mentions(line.text, &all) {
            let target = match kind {
                Mention::Intro => Some(line.speaker),
                Mention::Forward => {
                    said_to_others.entry(line.speaker).or_default().insert(cand);
                    lines[i + 1..]
                        .iter()
                        .find(|l| l.speaker != line.speaker)
                        .filter(|l| l.started_ms - line.ended_ms <= ANSWER_WINDOW_MS)
                        .map(|l| l.speaker)
                }
                Mention::Back => {
                    said_to_others.entry(line.speaker).or_default().insert(cand);
                    lines[..i]
                        .iter()
                        .rev()
                        .find(|l| l.speaker != line.speaker)
                        .filter(|l| line.started_ms - l.ended_ms <= ANSWER_WINDOW_MS)
                        .map(|l| l.speaker)
                }
            };
            let weight = if kind == Mention::Intro { INTRO_WEIGHT } else { 1 };
            match target {
                Some(SPEAKER_ME) => *answered_by_me.entry(cand).or_default() += weight,
                Some(s) if nameable(s) => *votes.entry(s).or_default().entry(cand).or_default() += weight,
                _ => {}
            }
        }
    }

    let open = |c: usize| !taken.contains(&all[c].name.to_lowercase()) && answered_by_me.get(&c).copied().unwrap_or(0) < MIN_VOTES;
    let mut names = BTreeMap::new();

    // One other person on the call and one voice from it: that's them. The
    // user isn't another person, if they typed themselves in.
    let others: Vec<usize> = (0..all.len()).filter(|c| answered_by_me.get(c).copied().unwrap_or(0) < MIN_VOTES).collect();
    let far: BTreeSet<&str> = lines.iter().map(|l| l.speaker).filter(|s| is_voice_label(s) || *s == SPEAKER_OTHERS).collect();
    if let ([only_person], [only_voice]) = (others.as_slice(), far.iter().copied().collect::<Vec<_>>().as_slice()) {
        if open(*only_person) && nameable(only_voice) && !said_to_others.get(only_voice).is_some_and(|s| s.contains(only_person)) {
            names.insert(only_voice.to_string(), all[*only_person].name.clone());
            return names;
        }
    }

    // Each voice's clear favourite, if it has one.
    let mut picks: BTreeMap<usize, Vec<(&str, u32)>> = BTreeMap::new();
    for (speaker, tally) in &votes {
        let total: u32 = tally.values().sum();
        let Some((&cand, &n)) = tally.iter().max_by_key(|(c, n)| (**n, std::cmp::Reverse(**c))) else { continue };
        let clear = n >= MIN_VOTES && n as f32 >= MIN_SHARE * total as f32;
        let refused = said_to_others.get(speaker).is_some_and(|s| s.contains(&cand));
        if clear && !refused && open(cand) {
            picks.entry(cand).or_default().push((speaker, n));
        }
    }
    // A name two voices both earned goes to the one with more votes; on a
    // tie, neither.
    for (cand, mut claims) in picks {
        claims.sort_by_key(|c| std::cmp::Reverse(c.1));
        if claims.len() == 1 || claims[0].1 > claims[1].1 {
            names.insert(claims[0].0.to_string(), all[cand].name.clone());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(speaker: &'static str, at_s: i64, text: &'static str) -> Line<'static> {
        Line { speaker, text, started_ms: at_s * 1000, ended_ms: at_s * 1000 + 2000 }
    }

    fn people(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn named(lines: &[Line], participants: &[&str]) -> Vec<(String, String)> {
        name_speakers(lines, &people(participants), &BTreeMap::new()).into_iter().collect()
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn candidates_use_first_names_unless_shared() {
        let c = candidates(&people(&["Ana Lopez", "sam.ortiz@example.com", "Sam Lee", "  ", "Ana Lopez", "Priya"]));
        let names: Vec<&str> = c.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Ana", "Sam", "Sam Lee", "Priya"]);
    }

    #[test]
    fn one_on_one_names_the_only_voice() {
        let lines = [line("me", 0, "Morning."), line("Speaker 1", 3, "Hey, how was the weekend?")];
        assert_eq!(named(&lines, &["Ana Lopez"]), [pair("Speaker 1", "Ana")]);
        // Recorded without telling voices apart: "others" is them too.
        let lines = [line("me", 0, "Morning."), line("others", 3, "Hey.")];
        assert_eq!(named(&lines, &["Ana Lopez"]), [pair("others", "Ana")]);
        // Two voices with one invitee: no guessing.
        let lines = [line("Speaker 1", 0, "Hi."), line("Speaker 2", 3, "Hello.")];
        assert!(named(&lines, &["Ana"]).is_empty());
        // Nobody invited: nothing to go on.
        assert!(named(&[line("Speaker 1", 0, "Hi.")], &[]).is_empty());
    }

    #[test]
    fn addressed_then_answered() {
        let lines = [
            line("me", 0, "Ana, what do you think?"),
            line("Speaker 2", 3, "I'd ship it."),
            line("Speaker 1", 6, "Me too."),
            line("me", 10, "And you, Sam?"),
            line("Speaker 1", 13, "Agreed."),
            line("me", 20, "What about the date, Ana?"),
            line("Speaker 2", 23, "Friday works."),
            line("Speaker 2", 26, "Sam can you take the release notes"),
            line("Speaker 1", 29, "Sure."),
        ];
        assert_eq!(named(&lines, &["Ana", "Sam", "Priya"]), [pair("Speaker 1", "Sam"), pair("Speaker 2", "Ana")]);
    }

    #[test]
    fn hand_overs_and_greetings_point_forward() {
        let lines = [
            line("me", 0, "Hi Ana."),
            line("Speaker 1", 2, "Hey."),
            line("Speaker 2", 5, "Sorry, go on, Ana."),
            line("Speaker 1", 7, "So, the numbers."),
        ];
        assert_eq!(named(&lines, &["Ana", "Sam"]), [pair("Speaker 1", "Ana")]);
    }

    #[test]
    fn one_answer_is_not_enough() {
        let lines = [line("me", 0, "Ana, what do you think?"), line("Speaker 2", 3, "Fine."), line("Speaker 1", 6, "Hmm.")];
        assert!(named(&lines, &["Ana", "Sam"]).is_empty());
    }

    #[test]
    fn introductions_count_double() {
        let lines = [
            line("Speaker 1", 0, "Hi everyone, it's Sam."),
            line("Speaker 2", 4, "Um, hello, this is Ana from design."),
            line("Speaker 3", 8, "I think this is Priya's doc."),
        ];
        assert_eq!(named(&lines, &["Ana", "Sam", "Priya"]), [pair("Speaker 1", "Sam"), pair("Speaker 2", "Ana")]);
    }

    #[test]
    fn thanks_points_back() {
        let lines = [
            line("Speaker 1", 0, "That's the plan for Q3."),
            line("Speaker 2", 4, "Thanks, Ana. Moving on."),
            line("Speaker 1", 8, "One more thing."),
            line("me", 12, "Thank you Ana, that helps."),
        ];
        assert_eq!(named(&lines, &["Ana", "Sam"]), [pair("Speaker 1", "Ana")]);
    }

    #[test]
    fn split_votes_leave_the_number() {
        let lines = [
            line("me", 0, "Ana?"),
            line("Speaker 1", 2, "Yes."),
            line("me", 5, "Ana?"),
            line("Speaker 1", 7, "Yes."),
            line("me", 10, "Sam?"),
            line("Speaker 1", 12, "Me again."),
            line("me", 15, "Sam?"),
            line("Speaker 1", 17, "Still me."),
        ];
        assert!(named(&lines, &["Ana", "Sam"]).is_empty());
    }

    #[test]
    fn a_tie_for_one_name_names_neither() {
        let lines = [line("Speaker 1", 0, "This is Ana."), line("Speaker 2", 4, "This is Ana."), line("Speaker 3", 8, "Hi, I'm Sam.")];
        assert_eq!(named(&lines, &["Ana", "Sam"]), [pair("Speaker 3", "Sam")]);
        // With more votes, one of them wins it, and nobody shares it.
        let mut more = lines.to_vec();
        more.push(line("me", 12, "Ana, you're up?"));
        more.push(line("Speaker 2", 14, "Right."));
        assert_eq!(named(&more, &["Ana", "Sam"]), [pair("Speaker 2", "Ana"), pair("Speaker 3", "Sam")]);
    }

    #[test]
    fn never_a_name_outside_the_participants() {
        let lines = [
            line("Speaker 1", 0, "Hi, it's Bob."),
            line("me", 4, "Bob, what do you think?"),
            line("Speaker 1", 6, "Fine by me."),
            line("me", 9, "Bob?"),
            line("Speaker 1", 11, "Yes."),
        ];
        assert!(named(&lines, &["Ana", "Sam"]).is_empty());
        assert!(named(&lines, &[]).is_empty());
    }

    #[test]
    fn a_voice_never_gets_a_name_it_used_for_someone_else() {
        let lines =
            [line("Speaker 1", 0, "Ana, what do you think?"), line("Speaker 1", 3, "Hi, I'm Ana."), line("Speaker 2", 5, "Sounds good.")];
        assert!(named(&lines, &["Ana", "Sam"]).is_empty());
    }

    #[test]
    fn plain_mentions_and_lowercase_words_dont_count() {
        let lines = [
            line("Speaker 1", 0, "Ana said the build is green."),
            line("Speaker 2", 3, "I'm sure it is."),
            line("Speaker 2", 6, "I will check, mark my words."),
            line("Speaker 1", 9, "I'm mark-ing it done."),
        ];
        assert!(named(&lines, &["Ana", "Sure", "Will", "Mark"]).is_empty());
    }

    #[test]
    fn user_names_are_kept_and_not_reused() {
        let lines = [line("Speaker 1", 0, "This is Ana."), line("Speaker 2", 4, "And this is Sam.")];
        let fixed: BTreeMap<String, String> = [("Speaker 2".to_string(), "Ana".to_string())].into();
        let names = name_speakers(&lines, &people(&["Ana", "Sam"]), &fixed);
        // Speaker 2 is the user's call, so Ana is taken and Speaker 1 keeps its number.
        assert!(names.is_empty(), "{names:?}");
    }

    #[test]
    fn a_name_the_user_answers_to_is_theirs() {
        let lines = [
            line("Speaker 1", 0, "Ryan, what do you think?"),
            line("me", 2, "Looks fine."),
            line("Speaker 1", 5, "And the date, Ryan?"),
            line("me", 7, "Friday."),
        ];
        // The user typed themselves in as a participant: it's not theirs to give.
        assert!(named(&lines, &["Ryan"]).is_empty());
        // With one other person invited, the one voice is still them.
        assert_eq!(named(&lines, &["Ryan", "Ana"]), [pair("Speaker 1", "Ana")]);
    }

    #[test]
    fn answers_that_come_too_late_dont_count() {
        let lines =
            [line("me", 0, "Ana?"), line("Speaker 1", 30, "Sorry, I was muted."), line("me", 40, "Ana?"), line("Speaker 1", 70, "Back.")];
        assert!(named(&lines, &["Ana", "Sam"]).is_empty());
    }

    #[test]
    fn all_caps_transcripts_still_match() {
        let lines = [line("Speaker 1", 0, "UM I'M SARAH THE PROJECT MANAGER"), line("Speaker 2", 4, "MY NAME IS EILEEN")];
        assert_eq!(named(&lines, &["Sarah", "Eileen"]), [pair("Speaker 1", "Sarah"), pair("Speaker 2", "Eileen")]);
    }
}
