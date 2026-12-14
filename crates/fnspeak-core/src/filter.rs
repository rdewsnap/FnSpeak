// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Rule-based filler and repair filter.
//!
//! This is the first cleanup layer: instant, deterministic, and always on
//! (outside raw mode). It only removes things that are never meaningful in
//! dictation — "um", "uh", stutters like "I-I", and immediate repeats like
//! "the the". Anything that needs judgment ("like", "you know", false starts,
//! "actually… instead") is left for the cleanup model.
//!
//! Its output is also the fallback whenever the cleanup model is off, slow,
//! or fails, so it has to be safe on its own.

use regex::Regex;
use std::sync::LazyLock;

static FILLER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(u+m+|u+h+|u+h+m+|e+r+m*|a+h+|h+m+|m{2,})$").unwrap());

/// `text` with back-to-back copies of a passage taken out, and nothing else
/// changed: the loop step of [`filter`] on its own.
pub(crate) fn without_loops(text: &str) -> String {
    join(&collapse_loops(text.split_whitespace().map(Token::new).collect()))
}

/// Words that are legitimately doubled in normal speech ("had had", "that that"),
/// or said twice to name a symbol ("dash dash force", "cd dot dot").
const ALLOWED_REPEATS: &[&str] = &["had", "that", "very", "really", "so", "no", "bye", "ha", "yeah", "knock", "blah", "dash", "dot"];

/// Run the full rule-based filter.
pub fn filter(text: &str) -> String {
    let tokens: Vec<Token> = text.split_whitespace().map(Token::new).collect();
    let tokens = remove_fillers(tokens);
    let tokens = collapse_stutters(tokens);
    let tokens = drop_stuck_tail(tokens);
    let tokens = collapse_repeats(tokens);
    let tokens = collapse_loops(tokens);
    join(&tokens)
}

/// A dollar amount Whisper writes for a time: "three forty-five" heard as
/// "$345". Three or four digits that read as an hour from 1 to 12 and its
/// minutes.
static MONEY_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$(\d{1,2})(\d{2})\b([.,]\d)?").unwrap());

/// Any dollar amount, to see whether the dictation has more than one.
static DOLLARS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\d").unwrap());

/// Words a little before it that make it a price after all: "sold at",
/// "comes in at", "costs around".
const PRICE_WORDS: &[&str] = &[
    "price", "priced", "prices", "pricing", "cost", "costs", "costing", "sold", "sell", "sells", "selling", "bought", "buy", "buying",
    "valued", "value", "listed", "offered", "offer", "bid", "paid", "pay", "charged", "charge", "rate", "trading", "traded", "trades",
    "came", "comes", "coming", "capped", "budget", "spend", "spent", "dollars", "worth", "fee", "fees", "salary", "rent",
];

/// Words a little before "at" that make what follows a time.
const SCHEDULING: &[&str] = &[
    "meet",
    "meeting",
    "call",
    "see",
    "start",
    "starts",
    "begin",
    "begins",
    "leave",
    "arrive",
    "pick",
    "dinner",
    "lunch",
    "breakfast",
    "appointment",
    "flight",
    "train",
    "back",
    "home",
    "wake",
    "alarm",
    "remind",
];

/// Words right after it that make it a price: "at $345 a month", "each".
const PRICE_AFTER: &[&str] = &["a", "an", "per", "each", "apiece", "plus", "total", "off", "dollars", "bucks", "usd"];

/// "Meet at $345 on the 12th." → "Meet at 3:45 on the 12th." Only after a
/// word that sets a time and "at", or right before "am", "pm" or
/// "o'clock", and only when the
/// amount is the dictation's only one: "up by $500", "around $300" and
/// "from $200 to $300" are money as often as not.
pub fn clock_times(text: &str) -> String {
    if DOLLARS.find_iter(text).count() != 1 {
        return text.to_string();
    }
    let word = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let Some(caps) = MONEY_TIME.captures(text) else { return text.to_string() };
    let whole = caps.get(0).unwrap();
    let (hour, minutes) = (&caps[1], &caps[2]);
    let (Ok(h), Ok(m)) = (hour.parse::<u32>(), minutes.parse::<u32>()) else { return text.to_string() };
    if caps.get(3).is_some() || hour.starts_with('0') || !(1..=12).contains(&h) || m >= 60 {
        return text.to_string();
    }
    let head = &text[..whole.start()];
    let before: Vec<String> = head.split_whitespace().rev().take(4).map(word).collect();
    let next = text[whole.end()..].split_whitespace().next().map(word).unwrap_or_default();
    // "at" right before, with nothing between ("at, $345" is something
    // else), and a word that sets a time just before it: "meet at",
    // "dinner at", but not "estimated at".
    let at = head.ends_with(' ')
        && head.trim_end().ends_with(char::is_alphabetic)
        && before.first().is_some_and(|w| w == "at")
        && before.iter().skip(1).take(3).any(|w| SCHEDULING.contains(&w.as_str()));
    let meridiem = matches!(next.as_str(), "am" | "pm" | "a.m" | "p.m" | "o'clock");
    let priced = before.iter().any(|w| PRICE_WORDS.contains(&w.as_str())) || PRICE_AFTER.contains(&next.as_str());
    if !(at || meridiem) || priced {
        return text.to_string();
    }
    format!("{head}{h}:{minutes}{}", &text[whole.end()..])
}

/// Things people tell a computer to do that the recogniser may write as a
/// name. A list, because most words that could be a verb can be a name too
/// ("Slack me the file").
pub(crate) const INSTRUCTIONS: &[&str] = &[
    "add", "build", "check", "close", "commit", "copy", "delete", "deploy", "draft", "echo", "fetch", "find", "fix", "install", "list",
    "mark", "merge", "move", "notarize", "open", "paste", "ping", "print", "pull", "push", "read", "recheck", "remove", "rename", "review",
    "run", "send", "show", "test", "update", "write",
];

/// "Okay, Echo back the plan" → "Okay, echo back the plan". Only straight
/// after a lead-in and with an object or "back" to follow. `is_name` says
/// which words the user knows as names; those keep their capital.
pub fn lower_instructions(text: &str, is_name: impl Fn(&str) -> bool) -> String {
    static AFTER_LEAD_IN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?x)
            (?: \b(?i:okay|ok|so|and|but|well|now|then|yeah|yes|alright|right|please) ,[\ \t]+
              | \b(?i:please|(?:can|could|would|will)\ you) [\ \t]+ )
            ([A-Z][a-z]+) [\ \t]+ (?:back|the|it|them|my|your|all|me|out|up|these|those|an?)\b",
        )
        .unwrap()
    });
    let mut out = text.to_string();
    for found in AFTER_LEAD_IN.captures_iter(text) {
        let word = found.get(1).unwrap();
        let lower = word.as_str().to_lowercase();
        if INSTRUCTIONS.contains(&lower.as_str()) && !is_name(word.as_str()) {
            // ASCII, so the length stays the same.
            out.replace_range(word.range(), &lower);
        }
    }
    out
}

#[derive(Clone, Debug)]
struct Token {
    /// The word without trailing punctuation, as written.
    word: String,
    /// Trailing punctuation, e.g. "," or "?".
    punct: String,
}

impl Token {
    fn new(raw: &str) -> Self {
        let split = raw.char_indices().rev().take_while(|(_, c)| is_trailing_punct(*c)).last().map(|(i, _)| i).unwrap_or(raw.len());
        Token { word: raw[..split].to_string(), punct: raw[split..].to_string() }
    }

    fn key(&self) -> String {
        self.word.to_lowercase()
    }

    fn ends_sentence(&self) -> bool {
        self.punct.contains(['.', '!', '?'])
    }

    fn is_filler(&self) -> bool {
        FILLER.is_match(&self.word)
    }

    /// Written in capitals, like "ER" or "MM": an abbreviation, not a noise.
    fn is_acronym(&self) -> bool {
        self.word.chars().count() >= 2 && self.word.chars().all(|c| c.is_uppercase())
    }

    fn ends_in_digit(&self) -> bool {
        self.word.chars().last().is_some_and(|c| c.is_ascii_digit())
    }

    /// A name or a number, where saying it twice is the point: "Bora Bora",
    /// "555 555".
    fn is_name_or_number(&self) -> bool {
        self.word.chars().any(|c| c.is_ascii_digit())
            || (self.word.chars().count() >= 2 && self.word.chars().next().is_some_and(|c| c.is_uppercase()))
    }
}

static ELLIPSIS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.{3,}|…").unwrap());

/// Words a sentence doesn't end on. A capital after a pause following one
/// of these is a name, not a new sentence.
pub(crate) const DANGLING: &[&str] = &[
    "a", "an", "the", "and", "but", "or", "nor", "to", "of", "for", "with", "from", "in", "on", "at", "by", "into", "about", "my", "your",
    "our", "their", "his", "her", "its",
];

/// Whisper writes "..." (or "…") wherever the speaker paused, and the longer
/// the clip the more of them; nobody means to type them. An ellipsis right
/// after a word and followed by a space or the end of the text goes: before
/// a lowercase word or a number it's dropped ("so... then" → "so then", "we
/// have... 3 options" → "we have 3 options"), before a capital it becomes a
/// full stop ("so... Then" → "so. Then"), and at the end it becomes a full
/// stop unless a "?" or "!" is already there. Right
/// before a "?" or "!" it's dropped ("or...?" → "or?"). Before "I" there's
/// no telling, and it's most often the speaker starting over ("And she...
/// I'm sure"), so it's dropped too and the cleanup model sees the restart
/// as one run. One that isn't placed like any of that is left, so code like
/// `0...5`, `...args` or `foo(...)` comes through.
pub fn drop_pause_ellipses(text: &str) -> String {
    drop_pauses(text, ".")
}

/// [`drop_pause_ellipses`] for a chat message, which needs no full stop at
/// the end: a pause there just goes.
pub fn drop_pause_ellipses_casual(text: &str) -> String {
    drop_pauses(text, "")
}

/// Words that never need a capital inside a sentence: articles,
/// conjunctions, pronouns and possessives ("I" aside).
const SMALL_WORDS: &[&str] = &[
    "a", "an", "the", "and", "but", "or", "nor", "so", "my", "your", "our", "their", "his", "her", "its", "we", "you", "they", "he", "she",
    "it", "this", "that", "these", "those", "me", "us", "them", "him",
];

/// The most words a false start can have.
const FALSE_START_WORDS: usize = 5;
/// Verbs that need another verb after them, so a sentence can't stop on
/// them either: "I think we should..."
pub(crate) const MODALS: &[&str] = &["should", "would", "could", "can", "will", "must", "might", "may", "shall"];
/// Words that start a clause: after a modal ("we should... we'll ship it")
/// they can't carry on the one before. After anything else they can ("send
/// it to... I think it was Sarah"), so there they don't count. Not "you"
/// or "it", which are just as often the object.
const SUBJECTS: &[&str] =
    &["let's", "i", "i'm", "i'll", "i've", "i'd", "we", "we're", "we'll", "we've", "they", "they're", "he", "she", "he's", "she's"];
/// Verbs after a subject that make it an aside, not a fresh start: "we
/// should... I think Sam should".
const HEDGES: &[&str] = &["think", "mean", "guess", "believe", "suppose", "decided", "said", "know", "feel", "remember", "thought"];
/// Short words written with a full stop that doesn't end a sentence.
const ABBREVIATIONS: &[&str] = &["mr", "mrs", "ms", "dr", "st", "jr", "sr", "vs", "etc", "e.g", "i.e", "prof", "mt", "no"];

/// Whether `text` ends in an abbreviation or an initial, so a full stop
/// after it doesn't end the sentence: "Mr", "J".
pub(crate) fn is_abbreviation(text: &str) -> bool {
    let word = text.rsplit(char::is_whitespace).next().unwrap_or("").trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    ABBREVIATIONS.contains(&word.as_str()) || (word.chars().count() == 1 && word.chars().all(char::is_alphabetic))
}

/// Question words, which start a fresh question when a verb comes next
/// ("how am I"), and carry the sentence on otherwise ("about... how we").
const QUESTION_WORDS: &[&str] = &["how", "what", "why", "when", "where", "who", "which"];
/// Verbs that start a question when a subject comes next: "do I", "can
/// you". Followed by anything else they carry on ("to... do the dishes").
const QUESTION_VERBS: &[&str] = &[
    "am", "is", "are", "was", "were", "do", "does", "did", "can", "could", "should", "would", "will", "have", "has", "shall", "might",
    "must",
];
/// The subjects a question verb takes to start a question. A form of "be"
/// also takes "it", "there" and "that": "to... is it working" can't carry on.
const QUESTION_SUBJECTS: &[&str] = &["i", "you", "we", "they", "he", "she"];
const BE: &[&str] = &["am", "is", "are", "was", "were"];
const BE_SUBJECTS: &[&str] = &["it", "there", "that", "this"];

/// A false start the speaker dropped at a pause taken out: "Do I have
/// to... how am I supposed to use it?" → "How am I supposed to use it?".
///
/// Whisper writes "..." (or "…") where the speaker paused. It only goes
/// when all of this holds: the words before the pause open the sentence
/// and are no more than `FALSE_START_WORDS`; the last of them can't end a
/// sentence (one of `DANGLING`, like "to" or "the", or a modal like
/// "should"); and what follows plainly starts over, with a subject ("I",
/// "we", "let's"), a question word and its verb ("how am"), or a verb and
/// its subject ("do I", "is it"). Anything else might be the speaker
/// carrying on ("I talked to... Sarah", "update the... billing page"), and
/// is left for [`drop_pause_ellipses`]. The word after takes a capital.
/// Has to run before that, while the marks are still there.
pub fn drop_false_starts(text: &str) -> String {
    let mut text = text.to_string();
    // One at a time: taking one out can put the next at a sentence start.
    while let Some((from, to)) = false_start(&text) {
        let rest = capitalize(&text[to..]);
        text.replace_range(from.., &rest);
    }
    text
}

/// Where the first false start in `text` runs, pause and space after it
/// included.
fn false_start(text: &str) -> Option<(usize, usize)> {
    let lower = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').replace('’', "'").to_lowercase();
    ELLIPSIS.find_iter(text).find_map(|m| {
        let before = &text[..m.start()];
        if !before.chars().next_back().is_some_and(char::is_alphanumeric) {
            return None;
        }
        // The sentence start: after the last ". ", "? " or "! " that isn't
        // part of an earlier pause.
        let from = before
            .char_indices()
            .rev()
            .find(|&(i, c)| {
                matches!(c, '.' | '?' | '!')
                    && before[i + c.len_utf8()..].starts_with(char::is_whitespace)
                    && !(c == '.' && (before[..i].ends_with('.') || is_abbreviation(&before[..i])))
            })
            .map_or(0, |(i, c)| i + c.len_utf8());
        // A pause before this one in the same sentence: not a clean start.
        if before[from..].contains("...") || before[from..].contains('…') {
            return None;
        }
        let fragment: Vec<&str> = before[from..].split_whitespace().collect();
        let last = lower(fragment.last()?);
        let dangles = DANGLING.contains(&last.as_str()) || MODALS.contains(&last.as_str());
        if fragment.len() > FALSE_START_WORDS || !dangles || fragment.iter().any(|w| w.ends_with(['.', '?', '!', ';', ':'])) {
            return None;
        }
        let after = &text[m.end()..];
        if !after.starts_with(' ') {
            return None;
        }
        let mut next = after.split_whitespace().map(lower);
        let first = next.next()?;
        let second = next.next().unwrap_or_default();
        let fresh = asks_or_proposes(&first, &second)
            || (MODALS.contains(&last.as_str()) && SUBJECTS.contains(&first.as_str()) && !HEDGES.contains(&second.as_str()));
        let start = from + before[from..].len() - before[from..].trim_start().len();
        fresh.then(|| (start, m.end() + after.len() - after.trim_start().len()))
    })
}

/// `text` without the sentence openers the speaker broke off at a comma or
/// a dash and started again from: "So I was going to, I wanted to ask" →
/// "I wanted to ask".
///
/// There's no pause mark to go on here, and a comma is far more often just
/// a comma, so this is never applied to a dictation. It's what the cleanup
/// guardrail checks a model's answer against when the model took an opener
/// out: the model made the call, and this says whether it could have been
/// one. An opener counts when it has two to `FALSE_START_WORDS` words with
/// no punctuation inside, ends on a word a sentence can't end on
/// (`DANGLING` less the joining words, or a modal), and what follows starts
/// over: a subject that isn't an aside ("I wanted", not "I think"),
/// "let's", or a question. At least three words have to follow.
pub(crate) fn without_abandoned_openers(text: &str) -> String {
    const JOINERS: &[&str] = &["and", "but", "or", "nor"];
    const LEAD_INS: &[&str] = &["so", "and", "but", "well", "okay", "ok", "anyway", "right", "yeah"];
    let is_dash = |c: char| matches!(c, '-' | '–' | '—');
    let key = |t: &Token| t.word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’').replace('’', "'").to_lowercase();
    // "going to—I wanted": a dash written tight still splits the words.
    let spaced = text.replace('—', " — ").replace('–', " – ");
    let tokens: Vec<Token> = spaced.split_whitespace().map(Token::new).collect();
    let mut kept: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut start = 0;
    while start < tokens.len() {
        let ends = |t: &Token| t.ends_sentence() && !(t.punct == "." && is_abbreviation(&t.word));
        let end = (start..tokens.len()).find(|&i| ends(&tokens[i])).map_or(tokens.len(), |i| i + 1);
        let sentence = &tokens[start..end];
        // "So, I was going to, I wanted": a lead-in with its own comma
        // isn't the opener, and stays.
        let lead = sentence.iter().take_while(|t| t.punct == "," && LEAD_INS.contains(&key(t).as_str())).count();
        // Where the opener breaks off: the first comma or dash.
        let cut = sentence.iter().enumerate().skip(lead).take(FALSE_START_WORDS + 1).find_map(|(i, t)| {
            let bare_dash = !t.word.is_empty() && t.word.chars().all(is_dash);
            let breaks = t.punct == "," || t.word.ends_with(is_dash);
            match (bare_dash, breaks, t.punct.is_empty()) {
                // "send the - how do I": the opener is the words before.
                (true, _, _) => Some(Some((i - lead, i + 1))),
                (_, true, _) => Some(Some((i + 1 - lead, i + 1))),
                (_, _, true) => None,
                // Other punctuation first: no opener here.
                _ => Some(None),
            }
        });
        let opener = cut.flatten().filter(|&(words, rest)| {
            let last = words.checked_sub(1).map(|i| key(&sentence[lead + i])).unwrap_or_default();
            let dangles = (DANGLING.contains(&last.as_str()) && !JOINERS.contains(&last.as_str())) || MODALS.contains(&last.as_str());
            let first = sentence.get(rest).map(key).unwrap_or_default();
            let second = sentence.get(rest + 1).map(key).unwrap_or_default();
            // "Thanks to, I'd say, the whole team": two words and a comma
            // are an aside whatever the verb.
            let aside = HEDGES.contains(&second.as_str()) || sentence.get(rest + 1).is_some_and(|t| t.punct.contains(','));
            let fresh = (SUBJECTS.contains(&first.as_str()) && !aside) || asks_or_proposes(&first, &second);
            (2..=FALSE_START_WORDS).contains(&words) && dangles && fresh && sentence.len() >= rest + 3
        });
        let stays: Vec<&Token> = match opener {
            Some((_, rest)) => sentence[..lead].iter().chain(&sentence[rest..]).collect(),
            None => sentence.iter().collect(),
        };
        kept.extend(stays.into_iter().map(|t| Token { word: t.word.clone(), punct: t.punct.clone() }));
        start = end;
    }
    join(&kept)
}

/// Whether two words open a question or a "let's": "how am", "do I", "is
/// it". Nothing a broken-off phrase can carry on into.
fn asks_or_proposes(first: &str, second: &str) -> bool {
    first == "let's"
        || (QUESTION_WORDS.contains(&first) && QUESTION_VERBS.contains(&second))
        || (QUESTION_VERBS.contains(&first)
            && (QUESTION_SUBJECTS.contains(&second) || (BE.contains(&first) && BE_SUBJECTS.contains(&second))))
}

/// The longest phrase, in words, looked for twice by
/// [`drop_restarted_phrases`]; the shortest is two.
const RESTART_MAX_PHRASE: usize = 6;
/// The most words between the two copies.
const RESTART_MAX_GAP: usize = 3;
/// Words a phrase the speaker gave up on ends with: it was going somewhere
/// ("send the, we need to email"). Not "and" or "or", which join two
/// things said on purpose ("talk to you and I need to talk to her").
const RESTART_ENDS: &[&str] = &[
    "a", "an", "the", "to", "of", "for", "with", "from", "in", "on", "at", "by", "into", "about", "my", "your", "our", "their", "his",
    "her", "its", "should", "would", "could", "can", "will", "must", "might", "shall",
];
/// Of those, the ones that can't end a phrase even without a comma after
/// them to show the break: "the minute marks but the minute marks are
/// done". A preposition can ("tiny little buttons with tiny little words").
const RESTART_OPEN_ENDS: &[&str] = &[
    "a", "an", "the", "my", "your", "our", "their", "his", "her", "its", "should", "would", "could", "can", "will", "must", "might",
    "shall",
];
/// Words that join two things said on purpose. Between two copies they
/// make a parallel, not a restart: "the whisper model tuned or the whisper
/// model".
const RESTART_JOINERS: &[&str] =
    &["and", "or", "but", "nor", "so", "because", "then", "than", "that", "which", "who", "if", "when", "while"];
/// Words a speaker slips in front of a phrase said again to add to it:
/// "cases where many cases where".
const RESTART_ADDED: &[&str] = &["many", "more", "most", "some", "few", "several", "all", "both", "other", "these", "those", "every"];

/// A phrase the speaker started, broke off and said again with the fix in
/// it: "We need to send the, we need to email the report." → "We need to
/// email the report."
///
/// Within one sentence, the same two to `RESTART_MAX_PHRASE` words come
/// twice with one to `RESTART_MAX_GAP` words between, no punctuation
/// inside either copy, and more of the sentence after the second. Then,
/// either:
///
/// - what's between ends on a word that leads somewhere (`RESTART_ENDS`:
///   "the", "to", "my", "should"...) and isn't just a little word between
///   two short copies ("the best of the best"): the first copy and what's
///   between go; or
/// - what's between is a word or two like "many" or "some", added in
///   front of the phrase the second time: only the first copy goes
///   ("cases where many cases where" → "many cases where").
///
/// Anything else is left: a repeat with "and" or "or" between, or an
/// ending ("I said what I said", "it's who you know"), or a comma after a
/// whole word ("the more you practise, the more you improve") is meant.
pub fn drop_restarted_phrases(text: &str) -> String {
    let mut tokens: Vec<Token> = text.split_whitespace().map(Token::new).collect();
    let mut changed = false;
    while let Some((from, to)) = restarted_phrase(&tokens) {
        // The copy that stays takes the capital of a sentence start.
        let opens = from == 0 || tokens[from - 1].ends_sentence();
        let capital = tokens[from].word.chars().next().is_some_and(char::is_uppercase);
        tokens.drain(from..to);
        if opens && capital {
            tokens[from].word = capitalize(&tokens[from].word);
        }
        changed = true;
    }
    if changed {
        join(&tokens)
    } else {
        text.to_string()
    }
}

/// The tokens to drop for the first restarted phrase in `tokens`.
fn restarted_phrase(tokens: &[Token]) -> Option<(usize, usize)> {
    let key = |t: &Token| t.word.trim_end_matches('-').to_lowercase().replace('’', "'");
    let keys: Vec<String> = tokens.iter().map(key).collect();
    let mut start = 0;
    for end in (0..tokens.len()).filter(|&i| tokens[i].ends_sentence() || i + 1 == tokens.len()).map(|i| i + 1) {
        for i in start..end {
            for n in (2..=RESTART_MAX_PHRASE).rev() {
                for gap in 1..=RESTART_MAX_GAP {
                    let j = i + n + gap;
                    // The second copy has more of the sentence after it.
                    if j + n >= end || keys[i..i + n] != keys[j..j + n] {
                        continue;
                    }
                    let quiet = |r: std::ops::Range<usize>| tokens[r].iter().all(|t| t.punct.is_empty());
                    let between = &tokens[i + n..j];
                    let last = between.last()?;
                    if !quiet(i..i + n) || !quiet(j..j + n) || !quiet(i + n..j - 1) || !matches!(last.punct.as_str(), "" | ",") {
                        continue;
                    }
                    let between_keys = &keys[i + n..j];
                    // "it takes some it takes some": a longer phrase said
                    // twice in a row, not one with words between.
                    let longer_repeat = keys.get(j + n..j + n + gap) == Some(between_keys);
                    let all_little = keys[i..i + n].iter().all(|k| RESTART_ENDS.contains(&k.as_str()));
                    if all_little || longer_repeat || between_keys.iter().any(|k| RESTART_JOINERS.contains(&k.as_str())) {
                        continue;
                    }
                    let end = between_keys[gap - 1].as_str();
                    let broken_off = (RESTART_ENDS.contains(&end) && (last.punct == "," || n >= 3)) || RESTART_OPEN_ENDS.contains(&end);
                    let leads_on = broken_off && (n >= 3 || gap >= 2 || between_keys.iter().any(|k| !RESTART_ENDS.contains(&k.as_str())));
                    if leads_on {
                        return Some((i, j));
                    }
                    let added = gap <= 2 && last.punct.is_empty() && between_keys.iter().all(|k| RESTART_ADDED.contains(&k.as_str()));
                    if added {
                        return Some((i, i + n));
                    }
                }
            }
        }
        start = end;
    }
    None
}

/// A sentence shorter than this may well be said twice ("Yes.", "It works.").
const ECHO_MIN_WORDS: usize = 5;
/// How alike two sentences are before one counts as a copy of the other.
const ECHO_ALIKE: f64 = 0.8;

/// `piece` without the sentences that say again what `before` already says.
/// A recognizer given the earlier text as context sometimes writes one of
/// its sentences out again over the next stretch of audio, word for word or
/// nearly ("I'm not really sure how to..." comes back as "I'm not sure how
/// to..."). Nobody dictates a whole sentence twice a few seconds apart.
pub fn without_echo(piece: &str, before: &str) -> String {
    let said: Vec<String> = sentences(before).map(plain_words).filter(|s| s.split(' ').count() >= ECHO_MIN_WORDS).collect();
    if said.is_empty() {
        return piece.to_string();
    }
    let is_echo = |sentence: &&str| {
        let words = plain_words(sentence);
        words.split(' ').count() >= ECHO_MIN_WORDS && said.iter().any(|s| strsim::normalized_levenshtein(s, &words) >= ECHO_ALIKE)
    };
    // Nothing said twice: the piece goes on exactly as it came.
    if !sentences(piece).any(|s| is_echo(&s)) {
        return piece.to_string();
    }
    sentences(piece).filter(|s| !is_echo(s)).collect::<Vec<_>>().join(" ")
}

/// The sentences of `text`, each with the mark that ends it. A mark only
/// ends a sentence before a space or the end, so "main.rs" and "3.5" stay
/// whole.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut spans = Vec::new();
    let mut from = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = matches!(c, '.' | '?' | '!') && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if ends {
            spans.push(&text[from..at + c.len_utf8()]);
            from = at + c.len_utf8();
        }
    }
    spans.push(&text[from..]);
    spans.into_iter().map(str::trim).filter(|s| s.chars().any(char::is_alphanumeric))
}

/// Lowercase words with one space between, for comparing what was said.
fn plain_words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>().join(" ")
}

/// Whether the speaker paused before carrying on: a pause mark that
/// [`drop_pause_ellipses`] takes out with more words after it. That's where
/// a false start sits ("Do I have to... how am I supposed to"), which reads
/// as clean text once the mark is gone.
pub fn has_pause_mid_text(text: &str) -> bool {
    ELLIPSIS.find_iter(text).any(|m| {
        let after = &text[m.end()..];
        after.chars().any(char::is_alphanumeric) && pause_stop(&text[..m.start()], after).is_some()
    })
}

fn drop_pauses(text: &str, end: &'static str) -> String {
    if !text.contains("...") && !text.contains('…') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for m in ELLIPSIS.find_iter(text) {
        let after = &text[m.end()..];
        if let Some(stop) = pause_stop(&text[..m.start()], after) {
            let stop = if stop == "." && after.trim().is_empty() { end } else { stop };
            out.push_str(&text[from..m.start()]);
            out.push_str(stop);
            from = m.end();
            // Joined back into its sentence, a small word the speech model
            // capitalized after the pause goes lowercase: "with... Our own"
            // is "with our own". Names, "I" and the rest keep theirs.
            if stop.is_empty() && after.starts_with(char::is_whitespace) {
                let lead = after.len() - after.trim_start().len();
                let word = after.trim_start().split(|c: char| !c.is_alphanumeric() && c != '\'').next().unwrap_or("");
                if word.chars().next().is_some_and(char::is_uppercase)
                    && word.chars().skip(1).all(char::is_lowercase)
                    && SMALL_WORDS.contains(&word.to_lowercase().as_str())
                {
                    out.push_str(&after[..lead]);
                    out.push_str(&word.to_lowercase());
                    from = m.end() + lead + word.len();
                }
            }
        }
    }
    out.push_str(&text[from..]);
    out
}

/// `text` is about to have `next` put after it with a space between: an
/// ellipsis it ends in follows [`drop_pause_ellipses`] as it would in the
/// joined text. For stitching separately transcribed pieces, each of which
/// the recognizer may end on the pause it was cut at.
pub fn settle_pause_before(text: &mut String, next: &str) {
    let before = text.strip_suffix("...").map(|t| t.trim_end_matches('.')).or_else(|| text.strip_suffix('…'));
    if let Some((at, stop)) = before.and_then(|b| Some((b.len(), pause_stop(b, &format!(" {next}"))?))) {
        text.truncate(at);
        text.push_str(stop);
    }
}

/// What an ellipsis between `before` and `after` turns into if it marks a
/// pause (see [`drop_pause_ellipses`]): "" or ".". `None` if it doesn't.
fn pause_stop(before: &str, after: &str) -> Option<&'static str> {
    // "or...?": the question mark already ends it.
    let marked = after.starts_with(['?', '!']);
    if !after.is_empty() && !marked && !after.starts_with(char::is_whitespace) {
        return None;
    }
    let mut back = before.chars().rev();
    let prev = back.next()?;
    if matches!(prev, '?' | '!') {
        return back.next().filter(|c| c.is_alphanumeric()).map(|_| "");
    }
    if !prev.is_alphanumeric() {
        return None;
    }
    if marked {
        return Some("");
    }
    let word = before.rsplit(char::is_whitespace).next().unwrap_or("").trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let next = after.split_whitespace().next();
    let is_i = next.is_some_and(|w| matches!(w.trim_end_matches(|c: char| !c.is_alphanumeric()), "I" | "I'm" | "I'll" | "I've" | "I'd"));
    match next.and_then(|w| w.chars().next()) {
        None => Some("."),
        Some(c) if c.is_uppercase() && !is_i && !DANGLING.contains(&word.as_str()) => Some("."),
        Some(_) => Some(""),
    }
}

/// An em dash, an en dash, a figure dash or a horizontal bar.
fn is_dash(c: char) -> bool {
    matches!(c, '—' | '–' | '‒' | '―')
}

/// A run of dashes ("—", "— —"), a hyphen with a space either side (or
/// after a space at the very end), or an ellipsis character.
static DASH_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[—–‒―](?:[ \t]*[—–‒―])*|[ \t]-(?:[ \t]|\s*\z)|…").unwrap());
const OPENERS: &[char] = &['(', '[', '{', '"', '“', '‘', '\''];
const CLOSERS: &[char] = &[')', ']', '}', '"', '”', '’', '\''];

/// Nobody says a dash. Speech models write one where the speaker broke off
/// or put something in the middle of a sentence, and cleanup models where
/// they'd write one themselves, and typed as is it reads as written by a
/// machine. Each goes by the part it plays:
///
/// - between numbers ("9–5", "5—10", "$5–$10") it's a range: a hyphen. So
///   is an en dash written tight between two words ("Mac–iPhone");
/// - before a new sentence (a capital that isn't "I"), the broken-off one
///   ends with a full stop, as [`drop_pause_ellipses`] ends it: "like if—
///   The keyboard" → "like if. The keyboard". After a word no sentence ends
///   on ("to", "the", "should") a capital is a name and the words join ("I
///   talked to— Sarah" → "I talked to Sarah"), unless what comes next starts
///   over ("going to— We should" → "going to, we should");
/// - anywhere else in a sentence, a comma: "we could go—or not" → "we could
///   go, or not", and a pair around an aside makes a pair of commas: "the
///   report — the long one — is done" → "the report, the long one, is done";
/// - next to punctuation or a bracket it just goes, so nothing is doubled
///   and no space is left before a mark;
/// - at the start of the text or a line it goes, and the next word takes a
///   capital; a line that starts with one in a list of such lines keeps it
///   as a "- " bullet. At the end of the text it ends the sentence as a
///   pause there does, and at the end of any other line it goes.
///
/// A hyphen counts only with a space either side, between words ("the
/// report - the long one"): never in a word, a number ("-5", "5 - 3"), a
/// flag ("--force", "-i"), at the start of a line, or in text with hyphen
/// bullets in it, even run onto one line ("Groceries: - milk - eggs"). An ellipsis character
/// that [`drop_pause_ellipses`] leaves goes the same way when it starts the
/// text or a line, or sits tight between two words ("Wait…what"). Nothing
/// in a link or between backticks changes.
pub fn drop_dashes(text: &str) -> String {
    drop_dash_marks(text, ".")
}

/// [`drop_dashes`] for a chat message, which needs no full stop at the end.
pub fn drop_dashes_casual(text: &str) -> String {
    drop_dash_marks(text, "")
}

/// The words the speaker broke off at a dash and gave up on: for each
/// break-off, its sentence up to the dash. A dash is a break-off when what
/// follows it starts over, as the text shows it:
///
/// - a new sentence, which [`drop_dashes`] ends the broken one before with
///   a full stop ("move the meeting— Thursday works better");
/// - or, after a word no sentence ends on, words that start a clause of
///   their own ("I was going to— We should", "going to—I wanted").
///
/// Not an aside between two dashes, a dash the sentence carries on through
/// ("we could go—or not"), a name after a dangling word ("talked to—
/// Sarah"), a range, a list line, an ellipsis character, or a dash at either
/// end. Only these words may be dropped by the cleanup model because of a
/// dash (see [`guardrail_after_breaks`](crate::cleanup::guardrail_after_breaks)).
pub fn broken_off(text: &str) -> Vec<String> {
    let sites = dash_sites(text);
    let paired = dash_seps(text, &sites, ".");
    let mut out = Vec::new();
    for (&(at, to, mark), sep) in sites.iter().zip(&paired) {
        if matches!(mark, Mark::Ellipsis) {
            continue;
        }
        let alone = dash_sep(text, at, to, mark, ".");
        let left = text[..at].trim_end_matches([' ', '\t']);
        let line = left.rsplit('\n').next().unwrap_or("");
        let prev = dash_key(line.rsplit(char::is_whitespace).next().unwrap_or(""));
        let mut next = text[to..].split_whitespace().map(|w| dash_key(w.trim_start_matches(OPENERS)));
        let (first, second) = (next.next().unwrap_or_default(), next.next().unwrap_or_default());
        let dangles = DANGLING.contains(&prev.as_str()) || MODALS.contains(&prev.as_str());
        let fresh = SUBJECTS.contains(&first.as_str()) || asks_or_proposes(&first, &second);
        // The pair rule makes the first dash of an aside a comma: an aside.
        let new_sentence = matches!(sep, Sep::Mark(".", _));
        let restart = matches!(sep, Sep::Mark(",", _)) && *sep == alone && dangles && fresh;
        if !(new_sentence || restart) {
            continue;
        }
        // Back to the end of the sentence before, or the start of the line.
        let start = line
            .char_indices()
            .rfind(|&(i, c)| matches!(c, '.' | '?' | '!') && line[i + 1..].starts_with(char::is_whitespace))
            .map_or(0, |(i, _)| i + 1);
        let words = line[start..].trim();
        if words.chars().any(char::is_alphanumeric) {
            out.push(words.to_string());
        }
    }
    out
}

/// Where the marks [`drop_dashes`] looks at are, and what kind they are.
fn dash_sites(text: &str) -> Vec<(usize, usize, Mark)> {
    // "Groceries: - milk - eggs": hyphen bullets, maybe run onto one line.
    let bullets = text.trim_start().starts_with("- ") || text.contains(": - ") || text.contains("\n- ");
    DASH_MARK
        .find_iter(text)
        .filter_map(|m| {
            let s = m.as_str();
            if s.starts_with(is_dash) {
                let en = s.chars().filter(|c| !c.is_whitespace()).all(|c| c != '—' && c != '―');
                Some((m.start(), m.end(), Mark::Dash { en }))
            } else if s == "…" {
                Some((m.start(), m.end(), Mark::Ellipsis))
            } else {
                // The hyphen alone, after a word and before another or the
                // end: not a sum ("5 - 3", "x - 1", "n - k").
                let (at, to) = (m.start() + 1, m.start() + 2);
                let before = text[..m.start()].chars().next_back();
                let after = text[m.end()..].chars().next();
                let word_before = before.is_some_and(|c| c.is_alphanumeric() || CLOSERS.contains(&c));
                let at_end = text[to..].trim().is_empty();
                let word_after = at_end || after.is_some_and(|c| c.is_alphanumeric() || OPENERS.contains(&c));
                let term = |w: Option<&str>| w.is_some_and(|w| w.chars().count() == 1 || w.starts_with(|c: char| c.is_ascii_digit()));
                let sum = term(text[..m.start()].split_whitespace().next_back()) && term(text[m.end()..].split_whitespace().next());
                (word_before && word_after && !sum && !bullets).then_some((at, to, Mark::Hyphen))
            }
        })
        .collect()
}

/// What each of `sites` becomes.
fn dash_seps(text: &str, sites: &[(usize, usize, Mark)], end: &'static str) -> Vec<Sep> {
    let mut seps: Vec<Sep> = sites.iter().map(|&(at, to, mark)| dash_sep(text, at, to, mark, end)).collect();
    // An aside between two dashes, with the sentence carrying on after the
    // second: the first is a comma too, whatever came after it.
    for i in 0..seps.len().saturating_sub(1) {
        let (to, next_at) = (sites[i].1, sites[i + 1].0);
        let between = &text[to..next_at];
        let ends = between.char_indices().any(|(j, c)| matches!(c, '.' | '?' | '!') && between[j + 1..].starts_with(char::is_whitespace));
        let one_sentence = !between.contains('\n') && !ends && !matches!(sites[i].2, Mark::Ellipsis);
        if one_sentence && matches!(seps[i], Sep::Mark(".", _) | Sep::Space) && matches!(seps[i + 1], Sep::Mark(",", _)) {
            seps[i] = Sep::Mark(",", Case::Lower);
        }
    }
    seps
}

fn drop_dash_marks(text: &str, end: &'static str) -> String {
    let spaced_hyphen = text.contains(" -") || text.contains("\t-");
    if !text.contains(is_dash) && !spaced_hyphen && !text.contains('…') {
        return text.to_string();
    }
    let sites = dash_sites(text);
    let seps = dash_seps(text, &sites, end);
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (i, (&(at, to, _), sep)) in sites.iter().zip(seps).enumerate() {
        if at < from {
            // Inside the word the last mark recased.
            continue;
        }
        let before = &text[from..at];
        let after = &text[to..];
        let rest = after.trim_start_matches([' ', '\t']);
        let left = before.trim_end_matches([' ', '\t']);
        let case = match sep {
            Sep::Keep => continue,
            Sep::Tight(s) => {
                out.push_str(left);
                out.push_str(s);
                Case::AsIs
            }
            Sep::Space => {
                out.push_str(left);
                out.push(' ');
                Case::AsIs
            }
            Sep::Mark(mark, case) => {
                out.push_str(left);
                out.push_str(mark);
                out.push(' ');
                case
            }
            Sep::Gone(case) => {
                out.push_str(left);
                let straight_quote = out.ends_with(['"', '\'']) && out[..out.len() - 1].chars().next_back().is_none_or(char::is_whitespace);
                let open = out.is_empty() || out.ends_with(['\n', '(', '[', '{', '“', '‘']) || straight_quote;
                let shut = rest.is_empty()
                    || rest.starts_with(['\n', '.', ',', ';', ':', '?', '!', ')', ']', '}', '”', '’'])
                    || closes_quote(rest);
                if !open && !shut {
                    out.push(' ');
                }
                case
            }
            Sep::LineStart(bullet) => {
                // Keep the line's indent and any opening quote.
                out.push_str(before);
                if bullet {
                    out.push_str("- ");
                    Case::AsIs
                } else {
                    Case::Upper
                }
            }
            Sep::End(stop) => {
                out.push_str(left.trim_end_matches([',', ';']));
                out.push_str(stop);
                // Whatever space came after stays, as after a pause.
                from = to;
                continue;
            }
        };
        from = to + (after.len() - rest.len());
        // The first letter of what follows, past any opening quote.
        let opening: usize = rest.chars().take_while(|c| OPENERS.contains(c)).map(char::len_utf8).sum();
        // Up to the next space, or the next mark if that comes first.
        let next_mark = sites.get(i + 1).map_or(text.len(), |s| s.0).max(from) - from;
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len()).min(next_mark);
        let word = &rest[opening.min(word_end)..word_end];
        let changed = match case {
            Case::Upper if word.starts_with(char::is_lowercase) => Some(capitalize(word)),
            Case::Lower if word.starts_with(char::is_uppercase) && !is_i(word) && is_function_word(&dash_key(word)) => {
                Some(word.chars().next().map(|c| c.to_lowercase().chain(word.chars().skip(1)).collect()).unwrap_or_default())
            }
            _ => None,
        };
        if let Some(word) = changed {
            out.push_str(&rest[..opening]);
            out.push_str(&word);
            from += word_end;
        }
    }
    out.push_str(&text[from..]);
    out
}

#[derive(Clone, Copy)]
enum Mark {
    /// `en`: no em dash or bar in it.
    Dash {
        en: bool,
    },
    Hyphen,
    Ellipsis,
}

/// What a mark becomes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sep {
    Keep,
    /// No space either side.
    Tight(&'static str),
    Space,
    /// A comma or full stop, then a space.
    Mark(&'static str, Case),
    /// Nothing, with a space where one is needed.
    Gone(Case),
    /// Starts a line; `true` as a list bullet.
    LineStart(bool),
    /// Ends the text or a line: the stop, after any comma it followed.
    End(&'static str),
}

/// What happens to the first letter after the mark. `Lower` only touches a
/// word that's never a name ("The", "We"), and never "I".
#[derive(Clone, Copy, PartialEq, Debug)]
enum Case {
    AsIs,
    Upper,
    Lower,
}

fn dash_key(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’').replace('’', "'").to_lowercase()
}

fn is_i(word: &str) -> bool {
    matches!(word.trim_end_matches(|c: char| !c.is_alphanumeric()).replace('’', "'").as_str(), "I" | "I'm" | "I'll" | "I've" | "I'd")
}

/// A word that's never a name: "the", "we", "how".
fn is_function_word(key: &str) -> bool {
    DANGLING.contains(&key) || SUBJECTS.contains(&key) || QUESTION_WORDS.contains(&key) || QUESTION_VERBS.contains(&key)
}

/// A day or a month, which a dash between two of makes a span.
fn is_calendar_word(key: &str) -> bool {
    const DAYS: &str = "monday tuesday wednesday thursday friday saturday sunday mon tue wed thu fri sat sun";
    const MONTHS: &str = "january february march april may june july august september october november december \
                          jan feb mar apr jun jul aug sep sept oct nov dec";
    !key.is_empty() && DAYS.split(' ').chain(MONTHS.split_whitespace()).any(|w| w == key)
}

/// `rest` starts with a straight quote that closes: one with a space, a
/// mark or nothing after it.
fn closes_quote(rest: &str) -> bool {
    rest.starts_with(['"', '\'']) && rest[1..].chars().next().is_none_or(|c| c.is_whitespace() || c.is_ascii_punctuation())
}

/// What the mark at `at..to` in `text` becomes (see [`drop_dashes`]).
fn dash_sep(text: &str, at: usize, to: usize, mark: Mark, end: &'static str) -> Sep {
    let left = text[..at].trim_end_matches([' ', '\t']);
    let rest = text[to..].trim_start_matches([' ', '\t']);
    let line_left = left.rsplit('\n').next().unwrap_or("");
    let line_rest = rest.split('\n').next().unwrap_or("");
    // Code and links keep theirs.
    if text[..at].matches('`').count() % 2 == 1 {
        return Sep::Keep;
    }
    let tight = left.len() == at && text.len() - rest.len() == to;
    if tight {
        let from = line_left.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        let upto = line_rest.find(char::is_whitespace).unwrap_or(line_rest.len());
        let token = format!("{}{}", &line_left[from..], &line_rest[..upto]);
        let path = token.contains('/') && token.split('/').next().is_some_and(|host| host.contains('.'));
        if token.contains("://") || token.starts_with("www.") || token.contains('@') || path {
            return Sep::Keep;
        }
    }
    let prev_token = line_left.rsplit(char::is_whitespace).next().unwrap_or("");
    if let Mark::Dash { en } = mark {
        // A spaced em dash between numbers is still a break: "in 2020 — 30
        // people came".
        let digit_next = rest.trim_start_matches(['$', '€', '£', '¥']).starts_with(|c: char| c.is_ascii_digit());
        if (en || tight) && prev_token.chars().any(|c| c.is_ascii_digit()) && digit_next {
            return Sep::Tight("-");
        }
        // "Mac–iPhone", "Q1–Q2", "COVID–19".
        let joined = left.ends_with(char::is_alphanumeric) && rest.starts_with(char::is_alphanumeric);
        if en && tight && joined {
            return Sep::Tight("-");
        }
    }
    if line_left.chars().all(|c| OPENERS.contains(&c)) {
        if line_rest.chars().all(|c| CLOSERS.contains(&c) || c.is_whitespace()) {
            return Sep::Gone(Case::AsIs);
        }
        // Other lines that start with a dash: a list.
        let bullets = text.lines().filter(|l| l.trim_start().starts_with(|c: char| is_dash(c) || c == '-')).count();
        return Sep::LineStart(bullets >= 2 && !matches!(mark, Mark::Ellipsis));
    }
    if matches!(mark, Mark::Ellipsis) {
        // Tight between two words, read as a pause there.
        if !(tight && left.ends_with(char::is_alphabetic) && rest.starts_with(char::is_alphabetic)) {
            return Sep::Keep;
        }
        return match pause_stop(left, &format!(" {rest}")) {
            Some(".") => Sep::Mark(".", Case::Upper),
            Some(_) => Sep::Space,
            None => Sep::Keep,
        };
    }
    if line_rest.chars().all(|c| CLOSERS.contains(&c) || c.is_whitespace()) {
        let last = rest[line_rest.len()..].trim().is_empty();
        return match left.chars().next_back() {
            Some('.' | '?' | '!' | ':') => Sep::Gone(Case::AsIs),
            _ if last => Sep::End(end),
            _ => Sep::End(""),
        };
    }
    if closes_quote(rest) || rest.starts_with(['.', ',', ';', ':', '?', '!', ')', ']', '}', '”', '’']) {
        return Sep::Gone(Case::AsIs);
    }
    let opening_quote = left.ends_with(['"', '\'']) && left[..left.len() - 1].chars().next_back().is_none_or(char::is_whitespace);
    if opening_quote || left.ends_with(['(', '[', '{', '“', '‘']) {
        return Sep::Gone(Case::AsIs);
    }
    if left.trim_end_matches(CLOSERS).ends_with(['.', '?', '!']) {
        return Sep::Gone(Case::Upper);
    }
    if left.ends_with([',', ';', ':']) {
        return Sep::Gone(Case::AsIs);
    }
    let prev = dash_key(prev_token);
    let mut next = rest.split_whitespace();
    let next_word = next.next().unwrap_or("").trim_start_matches(OPENERS);
    let first = dash_key(next_word);
    let second = next.next().map(dash_key).unwrap_or_default();
    let dangling = DANGLING.contains(&prev.as_str()) || MODALS.contains(&prev.as_str());
    // "Monday – Friday", "Jan - March": a span, written with a hyphen.
    if !matches!(mark, Mark::Dash { en: false }) && is_calendar_word(&prev) && is_calendar_word(&first) {
        return Sep::Tight("-");
    }
    if next_word.starts_with(char::is_uppercase) && !is_i(next_word) {
        let fresh = SUBJECTS.contains(&first.as_str()) || asks_or_proposes(&first, &second);
        return match (dangling, fresh, is_function_word(&first)) {
            (true, true, _) => Sep::Mark(",", Case::Lower),
            (true, false, false) => Sep::Space,
            _ => Sep::Mark(".", Case::AsIs),
        };
    }
    Sep::Mark(",", Case::AsIs)
}

/// A full stop, question mark or exclamation mark, a space, and a letter in
/// lower case.
static STOP_THEN_LOWER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?][ \t]+\p{Ll}").unwrap());
/// A sentence in the text that starts with a capital.
static CAPITAL_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[.!?][ \t]+)[^\p{L}\n]*\p{Lu}").unwrap());

/// No sentence ends before a word in lower case. A speech model writes a
/// full stop where the speaker paused mid-sentence ("what I wanted to ask
/// about. is whether"), a recording cut into pieces at a pause ends each
/// piece with one, and a cleanup model hands it back as it was given. The
/// lower case is the writer's own sign that the sentence carries on, so the
/// mark is what's wrong:
///
/// - after a full stop the words carry on the clause: the stop goes and
///   nothing takes its place ("about is whether", "Okay so we start");
/// - after a question mark or an exclamation mark the sentence was said in
///   full, so the next one starts with a capital: "Is it ready? Yes".
///
/// Left as written: a short form, an initial or spelled-out letters ("e.g.
/// the", "vs. the", "a.m. and", "etc. and", "Mr. smith", "t. f. i."), any
/// word with a dot, digit or symbol in it (decimals, versions, list
/// numbers, "notes.md", "fnspeak.com"), an ellipsis or "?!", a stop after a
/// closing quote or bracket, anything inside quotes, brackets or
/// backticks, a next word with capitals of its own ("iPhone"), the next
/// line, and text that doesn't start its sentences with capitals at all.
/// Callers leave out code and coding tools.
///
/// Known wrong cases, which lose no words: a whole sentence before a new
/// one written in lower case runs on ("We shipped it. then we left" → "We
/// shipped it then we left", "I see. it works" → "I see it works"), and so
/// does a lower-case name starting a sentence ("We ran the build. git said
/// no"). Nothing is ever put in place of a stop.
pub fn mend_stray_stops(text: &str) -> String {
    if !STOP_THEN_LOWER.is_match(text) || !CAPITAL_START.is_match(text) {
        return text.to_string();
    }
    text.split('\n').map(mend_line).collect::<Vec<_>>().join("\n")
}

/// More short forms written with a full stop that doesn't end a sentence:
/// months, streets, titles and references ("Jan. the", "Main Ave. and",
/// "Fig. three"). Not words that are short forms too ("sat", "sun").
const SHORT_FORMS: &[&str] = &[
    "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "tue", "tues", "thu", "thur", "thurs", "fri",
    "ave", "blvd", "rd", "ln", "hwy", "ft", "fig", "figs", "vol", "ch", "chap", "pp", "eq", "nos", "govt", "univ", "assoc", "capt", "lt",
    "sgt", "hon", "gov", "messrs", "mme", "mlle",
];

/// What [`mend_stray_stops`] does to one stop.
enum Mend {
    Drop,
    Capital,
}

fn mend_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut from = 0;
    for m in STOP_THEN_LOWER.find_iter(line) {
        let at = m.start();
        let letter = line[..m.end()].char_indices().next_back().map_or(m.end(), |(i, _)| i);
        let Some(mend) = stray_stop(line, at, letter) else { continue };
        out.push_str(&line[from..at]);
        match mend {
            Mend::Drop => out.push_str(&line[at + 1..letter]),
            Mend::Capital => {
                out.push_str(&line[at..letter]);
                let c = line[letter..].chars().next().unwrap_or(' ');
                out.extend(c.to_uppercase());
                from = letter + c.len_utf8();
                continue;
            }
        }
        from = letter;
    }
    out.push_str(&line[from..]);
    out
}

/// Whether the stop at `at` in `line`, with the lower-case word at `word`
/// after it, is one nobody meant, and what it becomes.
fn stray_stop(line: &str, at: usize, word: usize) -> Option<Mend> {
    let before = &line[..at];
    // "...", "…" and "?!" are written on purpose.
    if before.ends_with(['.', '…', '?', '!']) {
        return None;
    }
    let token_at = before.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
    let token = before[token_at..].trim_start_matches(OPENERS);
    // A word, ending in a letter: not "5.", "notes.md.", "x_1." or "\"go\".".
    let plain = |c: char| c.is_alphabetic() || c == '\'' || c == '’' || c == '-';
    if !token.ends_with(char::is_alphabetic) || !token.chars().all(plain) {
        return None;
    }
    let key = token.replace('’', "'").to_lowercase();
    // "No." before a word is the answer, not the number. A Roman numeral
    // ("page iv.", "Henry VIII.") is left too, and so is a word that only
    // looks like one ("did."): leaving a stop is the safe side.
    let listed = |list: &[&str]| list.contains(&key.as_str());
    let roman = token.chars().count() <= 4 && key.chars().all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | 'd' | 'm'));
    let short = token.chars().count() == 1
        || roman
        || (key != "no" && (listed(ABBREVIATIONS) || listed(crate::style_rules::ABBREVIATIONS) || listed(SHORT_FORMS)));
    if short {
        return None;
    }
    let next = line[word..].split(char::is_whitespace).next().unwrap_or("");
    if next.chars().skip(1).any(char::is_uppercase) {
        return None;
    }
    if inside_quotes(before) {
        return None;
    }
    Some(if line[at..].starts_with('.') { Mend::Drop } else { Mend::Capital })
}

/// `before` ends inside a quote, brackets or backticks.
fn inside_quotes(before: &str) -> bool {
    let count = |c: char| before.matches(c).count();
    count('`') % 2 == 1 || count('"') % 2 == 1 || count('“') > count('”') || count('(') > count(')') || count('[') > count(']')
}

/// A sentence this short or shorter takes the next one onto it.
const JOIN_BEFORE_WORDS: usize = 15;
/// A joined sentence never grows past this, so a chain of "and"s can't
/// turn into one long run-on.
const JOIN_TOTAL_WORDS: usize = 30;
const JOINERS: [&str; 5] = ["And", "But", "So", "Or", "Because"];

/// Speech recognizers end a sentence at every breath, so dictation comes out
/// as "It was a good film. But you are right." This joins a sentence that
/// starts with And, But, So, Or or Because onto the one before it with a
/// comma, when the one before is short. Sentences are only ever joined across
/// a single space: a line break or a question is left alone.
pub fn join_conjunction_sentences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // Words in the sentence being built at the end of `out`.
    let mut words = 0usize;
    let mut rest = text;
    loop {
        let Some(end) = sentence_end(rest) else {
            out.push_str(rest);
            return out;
        };
        let (sentence, after) = rest.split_at(end);
        out.push_str(sentence);
        words += sentence.split_whitespace().count();
        let next = &after[1..];
        let next_words = sentence_end(next).map_or(next, |e| &next[..e]).split_whitespace().count();
        let joiner = JOINERS.iter().find(|j| next.strip_prefix(**j).is_some_and(|tail| tail.starts_with(' ')));
        match joiner {
            Some(j) if plain_stop(sentence) && words <= JOIN_BEFORE_WORDS && words + next_words <= JOIN_TOTAL_WORDS => {
                out.pop();
                out.push_str(", ");
                out.push_str(&j.to_lowercase());
                rest = &next[j.len()..];
            }
            _ => {
                out.push(' ');
                words = 0;
                rest = next;
            }
        }
    }
}

/// Where the first sentence of `text` ends, counting its closing mark: the
/// index of the single space that is followed by a capital letter. `None`
/// when `text` is one sentence, or the gap is anything but one space.
fn sentence_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(off) = text[i..].find(' ') {
        let at = i + off;
        let before = text[..at].chars().next_back();
        let after = text[at + 1..].chars().next();
        if before.is_some_and(|c| matches!(c, '.' | '!' | '?' | '…')) && after.is_some_and(char::is_uppercase) {
            return Some(at);
        }
        i = at + 1;
        if i >= bytes.len() {
            break;
        }
    }
    None
}

/// Ends in one full stop after a lowercase letter or a digit: not "...",
/// not "?", not an initial or an abbreviation like "U.S.".
fn plain_stop(sentence: &str) -> bool {
    let mut back = sentence.chars().rev();
    back.next() == Some('.')
        && back.next().is_some_and(|c| c.is_lowercase() || c.is_ascii_digit())
        && !sentence.rsplit(' ').next().unwrap_or("").trim_end_matches('.').contains('.')
}

fn is_trailing_punct(c: char) -> bool {
    matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '…')
}

fn remove_fillers(tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut capitalize_next = false;

    for tok in tokens {
        // "5 mm" is a measurement and "the ER" is a place.
        let unit = out.last().is_some_and(|t| t.ends_in_digit() && t.punct.is_empty());
        if tok.is_filler() && !tok.is_acronym() && !unit {
            let at_sentence_start = out.last().is_none_or(|t| t.ends_sentence());
            if at_sentence_start {
                capitalize_next = true;
            }
            // "That's it, um." — keep the sentence end the filler was carrying.
            if tok.ends_sentence() {
                if let Some(prev) = out.last_mut() {
                    let end: String = tok.punct.chars().filter(|c| matches!(c, '.' | '!' | '?')).collect();
                    prev.punct = prev.punct.trim_end_matches([',', ';', ':']).to_string() + &end;
                }
                capitalize_next = true;
            }
            continue;
        }
        let mut tok = tok;
        if capitalize_next {
            tok.word = capitalize(&tok.word);
            capitalize_next = false;
        }
        out.push(tok);
    }
    out
}

/// "I-I think" → "I think", "th-the" → "the", "w-w-what" → "what".
fn collapse_stutters(tokens: Vec<Token>) -> Vec<Token> {
    tokens
        .into_iter()
        .map(|mut tok| {
            let parts: Vec<&str> = tok.word.split('-').collect();
            if parts.len() < 2 {
                return tok;
            }
            let last = parts[parts.len() - 1];
            let last_lower = last.to_lowercase();
            let is_stutter = parts[..parts.len() - 1].iter().all(|p| {
                let p = p.to_lowercase();
                !p.is_empty() && (p == last_lower || (last_lower.starts_with(&p) && !p.chars().any(is_vowel)))
            });
            if is_stutter && !last.is_empty() {
                // Keep the capitalization of the first fragment ("Th-the" → "The").
                tok.word = if parts[0].chars().next().is_some_and(char::is_uppercase) { capitalize(last) } else { last.to_string() };
            }
            tok
        })
        .collect()
}

/// Drop immediate repeats of 1–3 words: "the the" → "the", "I want I want" → "I want".
/// A repeat separated by punctuation ("no, no") is treated as intentional.
fn collapse_repeats(mut tokens: Vec<Token>) -> Vec<Token> {
    for n in (1..=3).rev() {
        let mut i = 0;
        while i + 2 * n <= tokens.len() {
            let first = &tokens[i..i + n];
            let second = &tokens[i + n..i + 2 * n];
            let same = first.iter().zip(second).all(|(a, b)| a.key() == b.key());
            let unbroken = first.iter().all(|t| t.punct.is_empty());
            let allowed = n == 1 && ALLOWED_REPEATS.contains(&first[0].key().as_str());
            let meant = first.iter().chain(second).all(|t| t.is_name_or_number());
            if same && unbroken && !allowed && !meant {
                // Keep the first copy's capitalization (it may start a sentence).
                let caps: Vec<String> = first.iter().map(|t| t.word.clone()).collect();
                tokens.drain(i..i + n);
                for (t, w) in tokens[i..i + n].iter_mut().zip(caps) {
                    t.word = w;
                }
                // Re-check at the same position: "the the the".
                continue;
            }
            i += 1;
        }
    }
    tokens
}

fn join(tokens: &[Token]) -> String {
    let mut s = String::new();
    for tok in tokens {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&tok.word);
        s.push_str(&tok.punct);
    }
    s
}

fn is_vowel(c: char) -> bool {
    matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A run of words has to be at least this long before saying it twice in a
/// row counts as the speech model looping, not the speaker repeating.
const LOOP_MIN_WORDS: usize = 5;

/// Drop back-to-back copies of the same passage, keeping the last.
///
/// Speech models loop: handed a stretch of silence or a break in the audio
/// (a microphone switching over mid-sentence), they write the sentence
/// before it again and again. Nobody dictates the same five or more words
/// twice running, so a verbatim repeat that long is the model's, not theirs.
/// Punctuation and capitals are ignored in the comparison, since the copies
/// often differ in them.
fn collapse_loops(tokens: Vec<Token>) -> Vec<Token> {
    let keys: Vec<String> =
        tokens.iter().map(|t| t.word.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()).collect();
    let mut keep = vec![true; tokens.len()];
    let mut i = 0;
    while i < tokens.len() {
        let longest = (tokens.len() - i) / 2;
        // The longest repeat first, so a whole looped sentence goes at once.
        let repeat = (LOOP_MIN_WORDS..=longest).rev().find(|&n| keys[i..i + n] == keys[i + n..i + 2 * n]);
        match repeat {
            Some(n) => {
                keep[i..i + n].fill(false);
                i += n;
            }
            None => i += 1,
        }
    }
    // A kept copy takes the capital of the dropped one it replaces at the
    // very start, where there is no full stop before it to earn one.
    let opening_dropped = keep.first() == Some(&false);
    let mut out: Vec<Token> = tokens.into_iter().zip(keep).filter(|(_, k)| *k).map(|(t, _)| t).collect();
    if opening_dropped {
        if let Some(first) = out.first_mut() {
            first.word = capitalize(&first.word);
        }
    }
    out
}

/// The shortest phrase, in words, whose repeating counts as being stuck.
const STUCK_MIN_PHRASE: usize = 2;
/// The longest. Longer runs are whole sentences, which `collapse_loops`
/// already handles by keeping one.
const STUCK_MAX_PHRASE: usize = 8;
/// A stuck sentence on its own at the end only goes if the loop runs to
/// within this many words of its end; with more after it, the rest is
/// likely what was said and the repeat filter leaves one copy.
const STUCK_TAIL_WORDS: usize = 2;
/// Words that make a phrase of one other word said over and over on
/// purpose: "tries and tries and tries", "day by day by day".
const MEANT_REPEAT_LINKS: &[&str] = &["and", "or", "by", "after", "to", "upon", "over", "for"];

/// `text` with the stuck passage at its end taken out: the step of
/// [`filter`] on its own.
pub fn without_stuck_tail(text: &str) -> String {
    join(&drop_stuck_tail(text.split_whitespace().map(Token::new).collect()))
}

/// Drop a passage at the end where the speech model got stuck.
///
/// When the speaker stops, Whisper sometimes keeps going over the silence:
/// "...by this dictation. The first thing I've done is I've done is I've
/// done a lot of things. I've done a lot of things." The sentence with the
/// loop in it was never said, so keeping one copy of the loop, as the loop
/// filter does, types a sentence nobody said. Here the whole passage goes:
/// from the first sentence in which a phrase of two or more words comes
/// round a third time with no punctuation between (people who chant "go
/// team, go team" put commas in), to the end, as long as every sentence
/// after it is stuck too or says again part of one before it in the
/// passage. Something before the passage always stays, so a dictation is
/// never emptied by this.
fn drop_stuck_tail(tokens: Vec<Token>) -> Vec<Token> {
    let keys: Vec<String> =
        tokens.iter().map(|t| t.word.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>().to_lowercase()).collect();
    let mut sentences: Vec<std::ops::Range<usize>> = Vec::new();
    let mut from = 0;
    for (i, t) in tokens.iter().enumerate() {
        if t.ends_sentence() || i + 1 == tokens.len() {
            sentences.push(from..i + 1);
            from = i + 1;
        }
    }
    let cut = (1..sentences.len()).find(|&k| {
        let Some(loop_end) = stuck_until(&keys, &tokens, sentences[k].clone()) else { return false };
        let rest_stuck = (k + 1..sentences.len()).all(|s| {
            stuck_until(&keys, &tokens, sentences[s].clone()).is_some()
                || (k..s).any(|e| says_again(&keys[sentences[s].clone()], &keys[sentences[e].clone()]))
        });
        rest_stuck && (k + 1 < sentences.len() || sentences[k].end - loop_end <= STUCK_TAIL_WORDS)
    });
    match cut {
        Some(k) => tokens.into_iter().take(sentences[k].start).collect(),
        None => tokens,
    }
}

/// Where the run ends, if a phrase of `STUCK_MIN_PHRASE` or more words
/// comes round a third time in a row within `range` with no punctuation
/// inside the run.
fn stuck_until(keys: &[String], tokens: &[Token], range: std::ops::Range<usize>) -> Option<usize> {
    (STUCK_MIN_PHRASE..=STUCK_MAX_PHRASE).find_map(|p| {
        let mut run = 0;
        let mut found = None;
        for i in range.start..range.end.saturating_sub(p) {
            if keys[i] == keys[i + p] && !keys[i].is_empty() && tokens[i].punct.is_empty() {
                run += 1;
                // `run` matches at distance `p` make a passage `run + p` long,
                // and the phrase is in it three times once that's 2p + 2.
                if run + p >= 2 * p + STUCK_MIN_PHRASE && !meant_repeat(&keys[i + 1 - run..i + 1 - run + p]) {
                    found = Some(i + p + 1);
                }
            } else if found.is_some() {
                break;
            } else {
                run = 0;
            }
        }
        found
    })
}

/// Whether saying `phrase` over and over is how people talk: one word
/// ("ha ha ha", "no no no no"), numbers ("1 2 1 2 1 2"), or a word and a
/// link ("on and on", "day by day"), however many times round.
fn meant_repeat(phrase: &[String]) -> bool {
    let mut words: Vec<&str> = phrase.iter().map(String::as_str).collect();
    words.sort_unstable();
    words.dedup();
    words.len() < 2
        || words.iter().all(|w| w.chars().all(|c| c.is_ascii_digit()))
        || (words.len() == 2 && words.iter().any(|w| MEANT_REPEAT_LINKS.contains(w)))
}

/// Whether `later` says again what `earlier` said: all of it is a run of
/// `earlier`'s words, or it is nearly the same sentence.
fn says_again(later: &[String], earlier: &[String]) -> bool {
    let later: Vec<&String> = later.iter().filter(|k| !k.is_empty()).collect();
    let earlier: Vec<&String> = earlier.iter().filter(|k| !k.is_empty()).collect();
    if later.len() < 2 {
        return false;
    }
    earlier.windows(later.len()).any(|w| w == later.as_slice())
        || strsim::normalized_levenshtein(
            &later.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
            &earlier.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
        ) >= ECHO_ALIKE
}

#[cfg(test)]
mod tests {
    fn clock(text: &str) -> String {
        super::clock_times(text)
    }

    #[test]
    fn a_time_heard_as_dollars_is_typed_as_a_time() {
        for (heard, want) in [
            ("Meet at $345 on the 12th.", "Meet at 3:45 on the 12th."),
            ("We start at $930 am.", "We start at 9:30 am."),
            ("Pick it up $245 pm tomorrow.", "Pick it up 2:45 pm tomorrow."),
            ("Call me back at $1130?", "Call me back at 11:30?"),
            ("Lunch is at $1215 today.", "Lunch is at 12:15 today."),
            ("Dinner is $730 p.m.", "Dinner is 7:30 p.m."),
        ] {
            assert_eq!(clock(heard), want, "{heard:?}");
        }
        // In a coding app only after "at" or before "am" or "pm": the real case.
        assert_eq!(super::clock_times("Meet at $345 on the 12th."), "Meet at 3:45 on the 12th.");
        assert_eq!(super::clock_times("Ship it by $930 am."), "Ship it by 9:30 am.");
    }

    #[test]
    fn real_amounts_stay_amounts() {
        for kept in [
            "It costs $345.",
            "Budget is $1500.",
            "The budget is $1500 at most.",
            "I sold it at $345.",
            "It's priced at $1150 each.",
            "The bid came in at $345.",
            "It's at $345 a month.",
            "Rent is due at $345.",
            "Meet at $375.",
            "Meet at $1345.",
            "Meet at $345.50.",
            "Meet at $2,345.",
            "Meet at $0345.",
            "Meet at $12345.",
            "Spent around $450 on it.",
            "We got $345 back.",
            // Review cases: a range, a running total, two amounts at once.
            "We went from $200 to $300.",
            "After $500 in fees it's gone.",
            "It went from $100 at noon to $300 by $400.",
            "Before $900 we were fine.",
            // Second review: only "at" sets a time, and one amount at most.
            "The invoice went up by $500.",
            "Set aside around $300 for the 5 p.m. event and $50 for food.",
            "Meet at $345. It costs $20.",
            "Can you call me by $1130?",
            "Hold it until $1145.",
            "Around $600 works.",
            // Final review: "at" alone is not enough.
            "The invoice was estimated at $345 before tax.",
            "It closed at $1150.",
        ] {
            assert_eq!(clock(kept), kept, "{kept:?}");
        }
        // awk and shell fields in a coding app.
        for code in ["Print columns from $200 to $300", "Print $1 by $200", "Echo it until $345"] {
            assert_eq!(super::clock_times(code), code, "{code:?}");
        }
    }

    use super::lower_instructions;
    use super::{
        drop_dashes, drop_dashes_casual, drop_false_starts, drop_pause_ellipses, drop_pause_ellipses_casual, drop_restarted_phrases,
        filter, join_conjunction_sentences, mend_stray_stops, settle_pause_before, without_echo, without_stuck_tail,
    };

    #[test]
    fn a_piece_that_says_an_earlier_sentence_again_loses_it() {
        let before = "I have the GetSync app on my phone. I'm not really sure how to refresh it on a regular interval.";
        let piece = "But I don't understand how this is a shortfalling. I'm not sure how to refresh it on a regular interval.";
        assert_eq!(without_echo(piece, before), "But I don't understand how this is a shortfalling.");
        // A full stop inside a word is not a sentence end: file names and
        // numbers come through whole, whether or not anything is dropped.
        let code = "Open main.rs and bump it to 3.5 first. Then run it.";
        assert_eq!(without_echo(code, before), code);
        let both = "Open main.rs and bump it to 3.5 first. I'm not sure how to refresh it on a regular interval.";
        assert_eq!(without_echo(both, before), "Open main.rs and bump it to 3.5 first.");
        // All of it an echo: nothing is left.
        assert_eq!(without_echo("I'm not really sure how to refresh it on a regular interval.", before), "");
        // Short answers get said twice, and a new sentence that shares words stays.
        assert_eq!(without_echo("It works. Yes.", "Yes. It works."), "It works. Yes.");
        let other = "I'm not sure how to refresh the page on my laptop.";
        assert_eq!(without_echo(other, before), other);
        assert_eq!(without_echo("Then tell Sam.", ""), "Then tell Sam.");
    }

    #[test]
    fn finds_an_opener_broken_off_at_a_comma_or_dash() {
        let cut = super::without_abandoned_openers;
        assert_eq!(cut("So I was going to, I wanted to ask if you could cover."), "I wanted to ask if you could cover.");
        assert_eq!(cut("All good. I think we should— we'll ship it Monday."), "All good. we'll ship it Monday.");
        assert_eq!(cut("Can you send the - how do I export this?"), "how do I export this?");
        assert_eq!(cut("So I was going to—I wanted to ask you something."), "I wanted to ask you something.");
        assert_eq!(cut("Okay, so, I was going to, I wanted to ask you something."), "Okay, so, I wanted to ask you something.");
        // Left alone: a whole phrase, a list, an aside, a name, a joiner, too long, too little after.
        for meant in [
            "After the launch, we need to update the pricing page.",
            "Send it to, I think it was Sarah in finance.",
            "Send the invoice to, Sarah needs it by Friday.",
            "Me and, I guess, the whole team went.",
            "Thanks to, I'd say, the whole team for shipping.",
            "Tell Dr. Lee to, I need the report by Friday.",
            "To, from and about the board members.",
            "I was going to walk over to the, I wanted to ask you something.",
            "We should, we will.",
            "It works. We need to, well, we need to wait.",
        ] {
            assert_eq!(cut(meant), meant);
        }
    }

    #[test]
    fn a_false_start_before_a_pause_goes() {
        // From the history (13.6 s).
        assert_eq!(
            drop_false_starts("Do I have to... how am I supposed to use an obsidian vault? Am I supposed to... Do I need to pull every single time I update it? Should be automated, right?"),
            "How am I supposed to use an obsidian vault? Do I need to pull every single time I update it? Should be automated, right?"
        );
        assert_eq!(drop_false_starts("I think we should... let's ship it on Friday."), "Let's ship it on Friday.");
        assert_eq!(drop_false_starts("Okay. So the… what do you think of it?"), "Okay. What do you think of it?");
        assert_eq!(drop_false_starts("We need to... can you send me the file?"), "Can you send me the file?");
        assert_eq!(drop_false_starts("Ask Dr. Lee. We should... let's wait."), "Ask Dr. Lee. Let's wait.");
        assert_eq!(drop_false_starts("Done. I think we should... we'll ship it Monday."), "Done. We'll ship it Monday.");
        assert_eq!(drop_false_starts("We should... is it working yet?"), "Is it working yet?");
    }

    #[test]
    fn a_pause_that_is_not_a_false_start_stays() {
        for text in [
            "I talked to... Sarah about it.",
            "We need to update the... billing page before launch.",
            "so... then we left",
            // The words after it carry the sentence on.
            "I need to... do the dishes.",
            "I need to... do it now.",
            "I was thinking about... how we ship it.",
            "Listen to... what he said.",
            "I'll send it to... you tomorrow.",
            "Send it to... I think it was Sarah.",
            "Give the keys to... we decided Sam gets them.",
            "I talked to... I don't remember who.",
            "And I was going to... I'll do it later.",
            "We should... I think Sam should do it.",
            "Mr. Smith wants to... I think he left.",
            "It's up to... them.",
            "The problem is... how do we fix it?",
            // Too long to be a false start, or not at the start of a sentence.
            "When we get to the end of the... how do we know?",
            "Well, we said that and then we should... we should go.",
            "We need to update the… billing page, we should... let's go.",
            // Not a pause.
            "for i in 0...5 {",
            "call it with ...args",
            "I have to...",
            "",
        ] {
            assert_eq!(drop_false_starts(text), text);
        }
    }

    #[test]
    fn a_phrase_said_again_to_correct_it_keeps_the_correction() {
        // From the history (19.0 s).
        assert_eq!(
            drop_restarted_phrases("This is actually the first time I've seen this box. There's been cases where many cases where there's no input box and this card doesn't show up."),
            "This is actually the first time I've seen this box. There's been many cases where there's no input box and this card doesn't show up."
        );
        assert_eq!(drop_restarted_phrases("We need to send the, we need to email the report."), "We need to email the report.");
        assert_eq!(
            drop_restarted_phrases("Can you move the meeting to, can you move the call to Friday?"),
            "Can you move the call to Friday?"
        );
        assert_eq!(drop_restarted_phrases("So I put the files in my, I put the files on the drive."), "So I put the files on the drive.");
        assert_eq!(
            drop_restarted_phrases("I talked to the team about a, I talked to the team about the launch."),
            "I talked to the team about the launch."
        );
        assert_eq!(drop_restarted_phrases("Send it to the team at the, send it to the team."), "Send it to the team.");
    }

    #[test]
    fn an_instruction_on_a_new_line_keeps_its_capital() {
        assert_eq!(lower_instructions("Yes please Send the file.", |_| false), "Yes please send the file.");
        assert_eq!(lower_instructions("Yes please\n\nSend the file.", |_| false), "Yes please\n\nSend the file.");
        assert_eq!(lower_instructions("Yes please Send the file.", |w| w == "Send"), "Yes please Send the file.");
    }

    #[test]
    fn deliberate_repetition_is_left_alone() {
        for text in [
            "It's not what you know, it's who you know.",
            "I said what I said.",
            "The more you practise, the more you improve.",
            "We took it step by step.",
            "It went on and on.",
            "Apples, pears, apples, plums.",
            "He's the best of the best at chess.",
            "A friend of a friend told me.",
            "I need to talk to you and I need to talk to her today.",
            "We can do it if we can find the time.",
            "Let me know if you want me to call you or want me to email you.",
            "From time to time we meet face to face.",
            "I want to go with you, I want to go with him.",
            "It's going to be good, it's going to be great.",
            "We need to go to the store to the left of the bank.",
            "Do you want to come or do you want to stay?",
            "If you build it, if you really build it, they will come.",
            "The red one, the blue one, the green one.",
            "We need to, we need to fix this today.",
            "I think that, I think that's right.",
            "Day after day after day.",
            "You win some, you lose some.",
            "It is what it is.",
            "Like I said, like I said before, it works.",
            "Some of them stayed and some of them left.",
            "We met in the morning and in the evening.",
            "One for you and one for me.",
            "Either we go now or we go tomorrow.",
            "The first one is fine and the first two are better.",
            // From the history and the bench: the same words on purpose.
            "Seeing a million tiny little buttons with tiny little words saying what they all do.",
            "We need to do to the integrated circuit so that the integrated circuit can send the signals.",
            "Basically the same machine with the same buttons but maybe several different shapes?",
            "Would you put our whisper model tuned or the whisper model and the cleanup separate?",
            "We talked about all of that, the different types of parties and the different types of foods.",
            "Um it takes some it takes some dedication to do it.",
            "",
        ] {
            assert_eq!(drop_restarted_phrases(text), text);
        }
    }

    #[test]
    fn a_pause_inside_a_sentence_becomes_a_space() {
        assert_eq!(drop_pause_ellipses("so... then we left"), "so then we left");
        assert_eq!(drop_pause_ellipses("I built a… unofficial mod."), "I built a unofficial mod.");
        assert_eq!(drop_pause_ellipses("we went to.... the shop"), "we went to the shop");
    }

    #[test]
    fn a_pause_before_a_new_sentence_becomes_a_stop() {
        assert_eq!(drop_pause_ellipses("I think so... Then we left."), "I think so. Then we left.");
        // Before a number it's mostly a pause mid-sentence: "we have... 3 options".
        assert_eq!(drop_pause_ellipses("we have... 3 options"), "we have 3 options");
        assert_eq!(drop_pause_ellipses("That's all… 3 more to go."), "That's all 3 more to go.");
        // A word that can't end a sentence: the capital is a name, or "I".
        assert_eq!(drop_pause_ellipses("I talked to... Sarah about it."), "I talked to Sarah about it.");
        assert_eq!(drop_pause_ellipses("He said (to... Sarah) it was fine."), "He said (to Sarah) it was fine.");
        // Before "I" it's mostly the speaker starting over.
        assert_eq!(drop_pause_ellipses("And she... I'm sure she's fine."), "And she I'm sure she's fine.");
        assert_eq!(drop_pause_ellipses("I have... I can get it."), "I have I can get it.");
        assert_eq!(drop_pause_ellipses("so... It works."), "so. It works.");
    }

    #[test]
    fn a_pause_at_the_end_becomes_a_stop() {
        assert_eq!(drop_pause_ellipses("and then we left..."), "and then we left.");
        assert_eq!(drop_pause_ellipses("and then we left… "), "and then we left. ");
        assert_eq!(drop_pause_ellipses("Did we leave?..."), "Did we leave?");
        assert_eq!(drop_pause_ellipses("Wow!... Then it rained."), "Wow! Then it rained.");
        assert_eq!(drop_pause_ellipses("Is it in Maryland or...? Because"), "Is it in Maryland or? Because");
    }

    #[test]
    fn a_casual_message_ending_in_a_pause_just_ends() {
        assert_eq!(drop_pause_ellipses_casual("sounds good..."), "sounds good");
        assert_eq!(drop_pause_ellipses_casual("sounds good… "), "sounds good ");
        assert_eq!(drop_pause_ellipses_casual("ok... Then we go"), "ok. Then we go");
        assert_eq!(drop_pause_ellipses_casual("ok?..."), "ok?");
    }

    #[test]
    fn a_piece_ending_in_a_pause_follows_the_rule_when_joined() {
        let settled = |text: &str, next: &str| {
            let mut text = text.to_string();
            settle_pause_before(&mut text, next);
            text
        };
        assert_eq!(settled("We waited...", "then left."), "We waited");
        assert_eq!(settled("We waited…", "Then left."), "We waited.");
        assert_eq!(settled("Did we?...", "Then left."), "Did we?");
        assert_eq!(settled("call foo(...", "bar"), "call foo(...");
        assert_eq!(settled("No pause.", "Next."), "No pause.");
    }

    fn dash(text: &str) -> String {
        drop_dashes(text)
    }

    #[test]
    fn a_dash_before_a_new_sentence_ends_the_one_broken_off() {
        assert_eq!(dash("because I feel like if— The keyboard. Okay, so"), "because I feel like if. The keyboard. Okay, so");
        assert_eq!(dash("We were close—The deadline moved."), "We were close. The deadline moved.");
        assert_eq!(dash("It broke — Then we fixed it."), "It broke. Then we fixed it.");
        // The same call as a pause there: "like if... The keyboard".
        assert_eq!(drop_pause_ellipses("like if... The keyboard"), dash("like if— The keyboard"));
        // After a word no sentence ends on, a capital is a name.
        assert_eq!(dash("I talked to— Sarah about it."), "I talked to Sarah about it.");
        // Unless it plainly starts over: then it stays one sentence for the
        // cleanup model to judge.
        assert_eq!(dash("So I was going to— We should ship it."), "So I was going to, we should ship it.");
        assert_eq!(dash("Can you send the— How do I put this."), "Can you send the, how do I put this.");
        assert_eq!(dash("I went to the— The store was shut."), "I went to the. The store was shut.");
        // Its own stop stays, and the next word takes a capital.
        assert_eq!(dash("We left. — and then it rained."), "We left. And then it rained.");
        assert_eq!(dash("Really?— yes."), "Really? Yes.");
    }

    #[test]
    fn a_dash_inside_a_sentence_becomes_a_comma() {
        assert_eq!(dash("we could go—or not"), "we could go, or not");
        assert_eq!(dash("we could go — or not"), "we could go, or not");
        assert_eq!(dash("I tried it— I mean it works."), "I tried it, I mean it works.");
        assert_eq!(dash("So I was going to—I wanted to ask you."), "So I was going to, I wanted to ask you.");
        assert_eq!(dash("it costs 5— no, 6 dollars"), "it costs 5, no, 6 dollars");
        assert_eq!(dash("the 1990s—the best years"), "the 1990s, the best years");
        assert_eq!(dash("We were here first — we're fully booked."), "We were here first, we're fully booked.");
        // Never a doubled mark.
        assert_eq!(dash("we could go,— or not"), "we could go, or not");
        assert_eq!(dash("or—? Because"), "or? Because");
        assert_eq!(dash("we could go —, or not"), "we could go, or not");
    }

    #[test]
    fn dashes_around_an_aside_become_a_pair_of_commas() {
        assert_eq!(dash("the report — the long one — is done"), "the report, the long one, is done");
        assert_eq!(dash("the report—the long one—is done"), "the report, the long one, is done");
        assert_eq!(dash("the report — Sarah's one — is done"), "the report, Sarah's one, is done");
        assert_eq!(dash("I gave it to — well, Sam — yesterday"), "I gave it to, well, Sam, yesterday");
        assert_eq!(dash("the report — the long one —."), "the report, the long one.");
        // Two asides, two pairs.
        assert_eq!(dash("this one — red — and that — blue — are mine"), "this one, red, and that, blue, are mine");
        // Not across sentences.
        assert_eq!(dash("It broke — Then we fixed it. We left — and came back."), "It broke. Then we fixed it. We left, and came back.");
    }

    #[test]
    fn a_range_takes_a_hyphen() {
        assert_eq!(dash("open 9–5 on weekdays"), "open 9-5 on weekdays");
        assert_eq!(dash("pages 5—10 and 12 – 14"), "pages 5-10 and 12-14");
        assert_eq!(dash("from 2pm–4pm for $5–$10"), "from 2pm-4pm for $5-$10");
        assert_eq!(dash("the 2020–2024 plan"), "the 2020-2024 plan");
        assert_eq!(dash("the Mac–iPhone sync"), "the Mac-iPhone sync");
        assert_eq!(dash("the Q1–Q2 plan and the COVID–19 rules"), "the Q1-Q2 plan and the COVID-19 rules");
        assert_eq!(dash("open Monday – Friday, Jan - March"), "open Monday-Friday, Jan-March");
        // A spaced em dash between numbers is a break, not a range.
        assert_eq!(dash("in 2020 — 30 people came"), "in 2020, 30 people came");
    }

    #[test]
    fn a_dash_at_either_end_goes() {
        assert_eq!(dash("— and then we left."), "And then we left.");
        assert_eq!(dash("—Hello there."), "Hello there.");
        assert_eq!(dash("\"—Hello,\" she said."), "\"Hello,\" she said.");
        assert_eq!(dash("we could go—"), "we could go.");
        assert_eq!(dash("we could go — "), "we could go. ");
        assert_eq!(dash("Did we go?—"), "Did we go?");
        assert_eq!(dash("we could go,—"), "we could go.");
        assert_eq!(drop_dashes_casual("sounds good—"), "sounds good");
        assert_eq!(dash("he said \"go—\""), "he said \"go.\"");
        assert_eq!(dash("—"), "");
        // At the end of a line that isn't the last, it just goes.
        assert_eq!(dash("First line—\nSecond line."), "First line\nSecond line.");
        assert_eq!(dash("Top\n— next thing"), "Top\nNext thing");
        // A spaced hyphen the recognizer ended on.
        assert_eq!(dash("I need to go to the -"), "I need to go to the.");
    }

    #[test]
    fn a_word_recased_after_one_mark_is_not_typed_twice() {
        assert_eq!(dash("— and—then we left."), "And, then we left.");
        assert_eq!(dash("Really?— yes—no"), "Really? Yes, no");
    }

    #[test]
    fn says_which_words_a_dash_breaks_off() {
        use super::broken_off;
        // A new sentence after the dash: the one before was given up on.
        assert_eq!(broken_off("We should move the meeting— Thursday works better."), ["We should move the meeting"]);
        // Words no sentence ends on, then a fresh start.
        assert_eq!(broken_off("So I was going to— We should ship it."), ["So I was going to"]);
        assert_eq!(broken_off("So I was going to—I wanted to ask about it."), ["So I was going to"]);
        assert_eq!(broken_off("Can you send the - how do I put this."), ["Can you send the"]);
        // Only the words of its own sentence.
        assert_eq!(broken_off("We met. So I was going to — we should ship it."), ["So I was going to"]);
        // Asides, a sentence carrying on, a name, ranges, list lines and the
        // ends break nothing off.
        for text in [
            "the report — the long one — is done",
            "the report — Sarah's one — is done",
            "I gave it to — well, Sam — yesterday",
            "we could go—or not",
            "We were here first — we're fully booked.",
            "I talked to— Sarah about it.",
            "open 9–5 and the Mac–iPhone sync",
            "We shipped it—",
            "— and then we left.",
            "a well-known follow-up",
            "Groceries:\n— milk\n— eggs",
            "Wait…what happened?",
            "I think so…Then we left.",
        ] {
            assert!(broken_off(text).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn a_list_of_dashed_lines_keeps_hyphen_bullets() {
        assert_eq!(dash("Groceries:\n— milk\n— eggs"), "Groceries:\n- milk\n- eggs");
        assert_eq!(dash("Groceries:\n  – milk\n  – eggs"), "Groceries:\n  - milk\n  - eggs");
        assert_eq!(dash("Groceries:\n- milk\n- eggs"), "Groceries:\n- milk\n- eggs");
    }

    #[test]
    fn dashes_by_quotes_and_brackets() {
        assert_eq!(dash("He said \"stop\"— then left."), "He said \"stop\", then left.");
        assert_eq!(dash("she said— \"no\""), "she said, \"no\"");
        assert_eq!(dash("she said — “no way”"), "she said, “no way”");
        assert_eq!(dash("the plan (—the new one) works"), "the plan (the new one) works");
        assert_eq!(dash("the plan (the new one—) works"), "the plan (the new one) works");
        assert_eq!(dash("\"Stop.\" — then he left."), "\"Stop.\" Then he left.");
        assert_eq!(dash("he said \"wait—\" and left"), "he said \"wait\" and left");
    }

    #[test]
    fn letters_from_any_language() {
        assert_eq!(dash("el café — el bueno — está aquí"), "el café, el bueno, está aquí");
        assert_eq!(dash("Es war zu spät— Über den Rest reden wir morgen."), "Es war zu spät. Über den Rest reden wir morgen.");
        assert_eq!(dash("naïve—très naïve"), "naïve, très naïve");
    }

    #[test]
    fn a_spaced_hyphen_used_as_a_dash_goes_the_same_way() {
        assert_eq!(dash("the report - the long one - is done"), "the report, the long one, is done");
        assert_eq!(dash("send the - how do I put this"), "send the, how do I put this");
        assert_eq!(dash("It broke - Then we fixed it."), "It broke. Then we fixed it.");
    }

    #[test]
    fn leaves_hyphens_that_are_not_dashes() {
        for text in [
            "a well-known follow-up",
            "it was -5 out and 5 - 3 is 2, x - 1 and n - k",
            "push with --force or -i",
            "git checkout -- main.rs",
            "open my-file_v2.txt",
            "- milk\n- eggs",
            "Groceries: - Milk - Eggs - [ ] Bread",
            "- Call the landlord - Renew passport",
            "see https://example.com/a–b—c",
            "see example.com/a–b or mail a–b@example.com",
            "use `a—b` here",
            "nothing to see here.",
            "",
        ] {
            assert_eq!(dash(text), text);
        }
    }

    #[test]
    fn an_ellipsis_character_the_pause_rule_leaves_goes_too() {
        assert_eq!(dash("…and then we left."), "And then we left.");
        assert_eq!(dash("Wait…what happened?"), "Wait what happened?");
        assert_eq!(dash("I think so…Then we left."), "I think so. Then we left.");
        // Code's own stay.
        for text in ["for i in 0…5", "foo(…)", "x = [1, 2, …]", "\"Well\"… then"] {
            assert_eq!(dash(text), text);
        }
    }

    #[test]
    fn a_stop_before_words_that_carry_on_goes() {
        // A pause the recognizer wrote as a full stop, with the sentence
        // going on in lower case.
        assert_eq!(
            mend_stray_stops("The part I kept wondering about. is whether both questions are the same."),
            "The part I kept wondering about is whether both questions are the same."
        );
        assert_eq!(
            mend_stray_stops("We met Tuesday. The two of us agreed. we should wait."),
            "We met Tuesday. The two of us agreed we should wait."
        );
        // Only the stop goes, however short the stretch before it: nothing
        // is put in its place.
        assert_eq!(mend_stray_stops("I went to. the store was shut."), "I went to the store was shut.");
        assert_eq!(mend_stray_stops("We should. try it again."), "We should try it again.");
        assert_eq!(mend_stray_stops("Okay. so we start with the keys."), "Okay so we start with the keys.");
        assert_eq!(mend_stray_stops("The plan. is simple."), "The plan is simple.");
        assert_eq!(mend_stray_stops("We left. No. it was later."), "We left. No it was later.");
        assert_eq!(mend_stray_stops("- Right. that one works"), "- Right that one works");
        assert_eq!(mend_stray_stops("I see. it works now."), "I see it works now.");
        // A question or an exclamation was said in full: what follows starts
        // a sentence.
        assert_eq!(mend_stray_stops("Is it ready? yes, it is."), "Is it ready? Yes, it is.");
        assert_eq!(mend_stray_stops("That's great! we can ship."), "That's great! We can ship.");
        // Letters from any language.
        assert_eq!(mend_stray_stops("Es war schon sehr spät. über den Rest reden wir."), "Es war schon sehr spät über den Rest reden wir.");
        assert_eq!(mend_stray_stops("Es war spät. über den Rest reden wir."), "Es war spät über den Rest reden wir.");
    }

    #[test]
    fn stops_that_belong_stay() {
        for text in [
            "Bring snacks, e.g. the crackers.",
            "It was apples vs. the pears.",
            "At 9 a.m. and again at noon.",
            "Pens, paper, etc. and so on.",
            "Ask Mr. smith first.",
            "Meet at St. john's.",
            "Approx. the same size.",
            "We use Main Ave. the one by the park.",
            "See Fig. three below.",
            "It shipped in Sept. and again later.",
            "It's on page iv. the next one.",
            "Henry VIII. the king.",
            "Open notes.md. it's in the folder.",
            "Go to fnspeak.com. it's free.",
            "The U.S. and Canada.",
            "We shipped version 2. then we rested.",
            "Wait... what happened?",
            "Wait… what happened?",
            "Steps:\n1. open it\n2. close it",
            "a. the first\nb. the second",
            "He said \"stop. now\" and left.",
            "He said “stop. now” and left.",
            "The plan (see above. or below) works.",
            "Run `a. b` here.",
            "Use the t. f. i. d. f. score.",
            "It's like a dollar a. text.",
            "He said \"go\". then left.",
            "We bought it. iPhone sales rose.",
            "Done.\nnext item",
            "No. 5 is next.",
            "Really?! no way.",
            // Not written in sentences: nothing to go by.
            "yeah. rabbits are fine",
            "",
        ] {
            assert_eq!(mend_stray_stops(text), text, "{text:?}");
        }
    }

    #[test]
    fn leaves_ellipses_that_are_not_pauses() {
        for text in [
            "for i in 0...5 {",
            "call it with ...args",
            "foo(...)",
            "Wait...what",
            "... and then",
            "\"Well\"... then",
            "x = [1, 2, ...]",
            "no ellipsis here.",
            "",
        ] {
            assert_eq!(drop_pause_ellipses(text), text);
        }
    }

    #[test]
    fn collapses_a_sentence_the_model_looped() {
        let once = "Let's see if I put my AirPods in on this double tap, what would happen?";
        let looped = [once; 8].join(" ");
        assert_eq!(
            filter(&format!("Hello? Okay. {looped} Now I'm going to carry on.")),
            format!("Hello? Okay. {once} Now I'm going to carry on.")
        );
        // Twice is a loop too, and the copies needn't match in punctuation.
        assert_eq!(filter("we ship the build on friday. We ship the build on Friday"), "We ship the build on Friday");
    }

    #[test]
    fn drops_a_stuck_passage_at_the_end() {
        // From the history (9.2 s): the speaker stopped after "dictation."
        assert_eq!(
            filter("But after I changed it twice, it corrected itself as intended. And as you can see by this dictation. The first thing I've done is I've done is I've done a lot of things. I've done a lot of things."),
            "But after I changed it twice, it corrected itself as intended. And as you can see by this dictation."
        );
        // A phrase three times over, with nothing after it.
        assert_eq!(filter("Send it to Sam. We can go we can go we can go"), "Send it to Sam.");
        assert_eq!(filter("That's the plan. And then we'll and then we'll and then we'll see. And then we'll see."), "That's the plan.");
    }

    #[test]
    fn keeps_repeats_that_are_not_a_stuck_tail() {
        for text in [
            // Nothing before it: dropping it would leave nothing.
            "I've done is I've done is I've done a lot.",
            // In the middle, with real speech after it.
            "We tried it again and again and again. Then it worked.",
            "Go team, go team, go team! That was fun.",
            "He said no, no, no. She said yes.",
            "It went on and on and on.",
            "Testing. Bye bye bye.",
            "It's a long story. Step by step by step we got there.",
            "Well. Ha ha ha ha.",
            // Two copies is not three.
            "Fine. I've done is I've done a lot of things.",
            // A sentence said twice is left to the loop filter, which keeps one.
            "Okay. We ship the build on Friday. We ship the build on Friday.",
            // The neighbour isn't stuck: an echo of it is emphasis.
            "I did a lot of work today. A lot of work.",
            // Chanted, with the commas that show it was meant.
            "Fine. Bye now, bye now, bye now.",
            "Ready? Go team, go team, go team!",
            "Check. One two, one two, one two.",
            // From the history: a phrase said over and over on purpose.
            "It's like a lottery. Somebody may win millions where another person doesn't win anything and tries and tries and tries.",
            "Sure. It just went on and on and on and on.",
            "Fine. We did it day by day by day by day.",
            "Sure. It just went on and on and on and on and on and on.",
            "Fine. We did it day by day by day by day by day by day.",
            "Well. Ha ha ha ha ha ha.",
            "Okay. No no no no no no.",
            "Cool. Yeah yeah yeah yeah yeah yeah.",
            "Fine. Bye bye bye bye bye bye.",
            "The code is. 1 2 1 2 1 2",
            // From the history: stuck on two words, but what came after is
            // what was said. The repeat filter takes the copies out.
            "I mean transcription and cleanup. Why would Why would Why would Why would Why would We need All of these separate disjointed settings?",
        ] {
            assert_eq!(without_stuck_tail(text), text);
        }
        assert_eq!(filter("I did a lot of work today. A lot of work."), "I did a lot of work today. A lot of work.");
    }

    #[test]
    fn leaves_short_and_partial_repeats_alone() {
        assert_eq!(filter("No, no, no. Yes it is. Yes it is."), "No, no, no. Yes it is. Yes it is.");
        assert_eq!(filter("I said we ship on Friday and then we ship on Monday."), "I said we ship on Friday and then we ship on Monday.");
    }

    #[test]
    fn removes_plain_fillers() {
        assert_eq!(filter("so um I think uh we should go"), "so I think we should go");
        assert_eq!(filter("Ummm, hmm, yes."), "Yes.");
    }

    #[test]
    fn capitalizes_after_sentence_start_filler() {
        assert_eq!(filter("Um, so we ship Friday."), "So we ship Friday.");
        assert_eq!(filter("Done. Uh, next one."), "Done. Next one.");
    }

    #[test]
    fn keeps_sentence_end_carried_by_filler() {
        assert_eq!(filter("That's it, um. Thanks"), "That's it. Thanks");
    }

    #[test]
    fn keeps_list_commas() {
        assert_eq!(filter("apples, um, oranges"), "apples, oranges");
    }

    #[test]
    fn collapses_stutters() {
        assert_eq!(filter("I-I think th-the build is w-w-working"), "I think the build is working");
        assert_eq!(filter("Th-the end"), "The end");
    }

    #[test]
    fn leaves_real_hyphenated_words() {
        assert_eq!(filter("re-read the e-mail about the x-ray"), "re-read the e-mail about the x-ray");
    }

    #[test]
    fn collapses_repeats() {
        assert_eq!(filter("send it to the the team"), "send it to the team");
        assert_eq!(filter("I want I want the blue one"), "I want the blue one");
        assert_eq!(filter("the the the end"), "the end");
        assert_eq!(filter("The the end"), "The end");
    }

    #[test]
    fn keeps_intentional_repeats() {
        assert_eq!(filter("what he had had was enough"), "what he had had was enough");
        assert_eq!(filter("no, no, that's fine"), "no, no, that's fine");
        assert_eq!(filter("it was very very good"), "it was very very good");
    }

    #[test]
    fn keeps_units_abbreviations_names_and_numbers() {
        assert_eq!(filter("It's 5 mm wide"), "It's 5 mm wide");
        assert_eq!(filter("we went to the ER"), "we went to the ER");
        assert_eq!(filter("a week in Bora Bora"), "a week in Bora Bora");
        assert_eq!(filter("call 555 555 1234"), "call 555 555 1234");
        assert_eq!(filter("I I think so"), "I think so");
        assert_eq!(filter("mm, sounds good"), "Sounds good");
    }

    #[test]
    fn keeps_doubled_symbol_names() {
        assert_eq!(filter("push with dash dash force"), "push with dash dash force");
        assert_eq!(filter("cd dot dot"), "cd dot dot");
    }

    #[test]
    fn keeps_words_that_only_look_like_fillers() {
        assert_eq!(filter("the umbrella and the ermine"), "the umbrella and the ermine");
        assert_eq!(filter("uh-huh, sounds good"), "uh-huh, sounds good");
    }

    #[test]
    fn empty_and_all_filler() {
        assert_eq!(filter(""), "");
        assert_eq!(filter("um uh"), "");
    }
    #[test]
    fn joins_a_short_sentence_to_the_and_or_but_after_it() {
        assert_eq!(
            join_conjunction_sentences("I thought it was a good film. But you are right."),
            "I thought it was a good film, but you are right."
        );
        assert_eq!(
            join_conjunction_sentences("You are forced to. And you also don't see the litter there. People just leave."),
            "You are forced to, and you also don't see the litter there. People just leave."
        );
        assert_eq!(
            join_conjunction_sentences("They're talking. Or maybe it was on the radio?"),
            "They're talking, or maybe it was on the radio?"
        );
    }

    #[test]
    fn leaves_other_sentences_alone() {
        for text in [
            "It was late. We went home.",
            "Is that right? But I thought so.",
            "Well... And then nothing.",
            "First line.\nAnd a second.",
            "She moved to the U.S. And stayed.",
            "It was late. And, well, we went home.",
            "It was late. Andrew went home.",
            "one sentence only",
            "",
        ] {
            assert_eq!(join_conjunction_sentences(text), text);
        }
    }

    #[test]
    fn a_long_sentence_is_not_made_longer() {
        let long =
            "We spent the whole of the afternoon going through every single one of the boxes in the garage together. And we found nothing.";
        assert_eq!(join_conjunction_sentences(long), long);
        // A chain stops once the joined sentence is long enough.
        let chain = "We looked in the hall. And we looked in the garage for a while. And then we went through the kitchen cupboards one by one. And we found it at last behind the old bread bin.";
        let joined = join_conjunction_sentences(chain);
        assert!(joined.starts_with("We looked in the hall, and we looked in the garage for a while, and then"), "{joined}");
        assert!(joined.contains(". And we found it"), "{joined}");
    }
}
