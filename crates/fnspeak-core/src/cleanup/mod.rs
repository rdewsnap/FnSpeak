// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The second cleanup layer: a language model that removes judgment-call
//! fillers and repairs self-corrections across the whole dictation.
//!
//! Every backend gets the same prompt, and every result passes through [`guardrail`] before it's
//! trusted. Anything that fails falls back to the rule-based filter output.

mod cloud;
mod fnspeak;
mod local;
mod numbers;
mod prompt;
mod route;
mod skip;

pub use cloud::{AnthropicCleaner, OpenAiCompatCleaner};
pub use fnspeak::FnSpeakCleaner;
pub use local::{LlamaServer, LocalCleaner, LocalConfig};
pub use prompt::{build_user_message, SYSTEM_PROMPT};
pub(crate) use route::has_repeated_sentence;
pub use route::{needs_repair, RoutedCleaner};
pub use skip::needs_model;

use crate::context::DictationContext;
use crate::vocab::{alike, learn, Suggestion};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::LazyLock;

#[derive(Debug, thiserror::Error)]
pub enum CleanupError {
    #[error("cleanup model failed to load: {0}")]
    Load(String),
    #[error("cleanup request failed: {0}")]
    Request(String),
    #[error("cleanup model declined the request")]
    Refused,
    #[error("cleanup output rejected: {0}")]
    Rejected(String),
}

/// How the second layer runs. Chosen at first run from the hardware tier and
/// changeable in settings at any time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupMode {
    /// Local language model.
    Local,
    /// Hosted model (FnSpeak Cloud or the user's own API key). Text only;
    /// audio never leaves the machine.
    Cloud,
    /// Rule-based filter plus high-confidence vocabulary fixes. Instant.
    FilterOnly,
    /// Exactly what the speech engine heard.
    Raw,
}

pub struct CleanupRequest<'a> {
    /// Transcript after the rule-based filter.
    pub transcript: &'a str,
    pub context: &'a DictationContext,
    /// Vocabulary terms relevant to this dictation, best first.
    pub vocabulary: &'a [String],
    /// Sound-alike matches found in the transcript.
    pub suggestions: &'a [Suggestion],
    /// What the app being dictated into expects, from its app family.
    pub hints: &'a [String],
    /// Words in the transcript the user has swapped for one that sounds
    /// the same before, as (heard, meant). The sentence decides.
    pub sound_alikes: &'a [(String, String)],
}

pub trait Cleaner: Send {
    fn name(&self) -> String;
    fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError>;

    /// The model behind this cleaner, for longer free-form jobs like meeting
    /// summaries. None for cleaners that can't take arbitrary prompts.
    fn llm(&self) -> Option<Box<dyn Llm>> {
        None
    }

    /// A second cleaner on the same model, to clean part of a dictation on
    /// another thread while the speaker is still talking. None for cleaners
    /// that can't be shared; those only ever clean whole dictations. If this
    /// cleaner is replaced meanwhile, the fork's requests just fail.
    fn fork(&self) -> Option<Box<dyn Cleaner>> {
        None
    }
}

/// A detached handle to a cleanup model for jobs other than dictation. It
/// doesn't borrow the cleaner, so a minute-long summary never blocks a
/// dictation; if the cleaner is replaced meanwhile, requests just fail.
pub trait Llm: Send {
    fn name(&self) -> String;
    /// Input and output together.
    fn context_tokens(&self) -> usize;
    fn complete(&self, system: &str, user: &str, max_tokens: u32) -> Result<String, CleanupError>;
}

/// Words a cleanup model may introduce even though the speaker didn't say
/// them: articles, connectives and the like that fixing grammar needs.
const GLUE_WORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "to", "of", "in", "on", "for", "with", "is", "are", "was", "were", "be", "it", "that", "this",
    "i", "we", "you", "he", "she", "they", "s", "t", "m", "re", "ve", "ll", "d", "not", "do", "does", "am", "will", "would", "can", "as",
    "at", "by", "so", "if", "then", "also",
];

/// "Anyway, the build is green": an opener, which may go. Anywhere else it
/// carries meaning ("I'd ship it anyway") or is a misheard "any way".
static ANYWAY_OPENER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[.!?]\s+)(?:(?:so|and|but|well|okay|ok|yeah),?\s+)?anyways?,").unwrap());

/// Words a cleanup model may drop without being asked: fillers, the words
/// that open a spoken sentence, and words that become a symbol or an
/// abbreviation once written down.
const DROPPABLE_WORDS: &[&str] = &[
    "um",
    "uh",
    "er",
    "erm",
    "hmm",
    "mm",
    "ah",
    "oh",
    "like",
    "you",
    "know",
    "mean",
    "sort",
    "kind",
    "kinda",
    "sorta",
    "basically",
    "literally",
    "something",
    "whatever",
    "so",
    "well",
    "okay",
    "ok",
    "yeah",
    "yep",
    "yes",
    "alright",
    "right",
    "now",
    "look",
    "hey",
    "just",
    "percent",
    "dollar",
    "dollars",
    "degree",
    "degrees",
    "plus",
    "minus",
    "point",
    "clock",
    "mister",
    "missus",
    "doctor",
    "versus",
    "et",
    "cetera",
    "etcetera",
];

/// Spoken numbers, which come back as digits.
const NUMBER_WORDS: &[&str] = &[
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
    "hundred",
    "thousand",
    "million",
    "billion",
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "twentieth",
    "thirtieth",
    "half",
    "quarter",
    "halves",
    "thirds",
    "quarters",
    "fourths",
    "fifths",
    "sixths",
    "sevenths",
    "eighths",
    "ninths",
    "tenths",
];

/// Words the speaker said that are missing from the output, leaving out the
/// ones any cleanup may drop. A word counts as kept if the output has it,
/// has a respelling of it ("Rahman" → "Raman"), has it merged into a
/// longer word ("tam vo" → "Tamvo"), or has a word that sounds the same in
/// its place ("wood" → "would").
fn dropped_words(input_words: &[String], output_words: &[String], alike: &dyn Fn(&str, &str) -> bool) -> Vec<String> {
    let output: HashSet<&str> = output_words.iter().map(String::as_str).collect();
    let said: HashSet<&str> = input_words.iter().map(String::as_str).collect();
    let joined: String = output_words.concat();
    // "½" as well as "1/2".
    let has_digits = joined.chars().any(char::is_numeric);
    let mut dropped: Vec<String> = Vec::new();
    for word in input_words {
        let w = word.as_str();
        let free = w.chars().count() < 2
            || GLUE_WORDS.contains(&w)
            || DROPPABLE_WORDS.contains(&w)
            || (has_digits && (NUMBER_WORDS.contains(&w) || w.chars().all(|c| c.is_ascii_digit())));
        let kept = || {
            output.contains(w)
                || joined.contains(w)
                || output.iter().any(|o| strsim::jaro_winkler(o, w) >= 0.85 || (!said.contains(o) && alike(o, w)))
        };
        if !free && !kept() && !dropped.contains(word) {
            dropped.push(word.clone());
        }
    }
    dropped
}

/// The symbols that turn a word into a command, a flag, a mention or a tag,
/// and the words a speaker uses for them. Word comparison can't see these:
/// "/goal clear" and "goal clear" are the same words.
const MARKS: &[(&str, &[&str])] = &[
    ("--", &["dash", "flag", "hyphen", "minus", "option"]),
    ("-", &["dash", "flag", "hyphen", "minus", "option"]),
    ("/", &["slash", "command", "path", "directory", "folder"]),
    ("@", &["at", "mention", "handle", "tag"]),
    ("#", &["pound", "hash", "hashtag", "number", "channel", "tag", "issue", "hex"]),
];

/// The marked words in a text: "/goal", "--force", "-m", "@Priya", "#general".
/// Returns each with its mark.
fn marked(text: &str) -> Vec<(&'static str, &str)> {
    text.split_whitespace()
        .filter_map(|raw| {
            let token =
                raw.trim_start_matches(['(', '[', '"', '“', '`']).trim_end_matches([',', '.', '!', '?', ';', ':', ')', ']', '"', '”', '`']);
            let (mark, _) = MARKS.iter().find(|(mark, _)| token.starts_with(mark))?;
            let rest = &token[mark.len()..];
            let first = rest.chars().next()?;
            let shaped = match *mark {
                // A short flag, not a negative number or a hyphenated aside.
                "-" => first.is_ascii_alphabetic() && rest.chars().count() <= 4 && rest.chars().all(char::is_alphanumeric),
                "/" => first.is_alphabetic(),
                _ => first.is_alphanumeric(),
            };
            // Only a command is looked for in backticks.
            let shown = *mark == "/" || !raw.contains('`');
            (shaped && shown).then_some((*mark, token))
        })
        .collect()
}

/// Was "slash" said in the middle of a sentence, and did the model make
/// `word` a command because of it?
///
/// A command is the first thing said, and the rules have made those by the
/// time the model sees them (see `apps::rules`). Later in a sentence "slash"
/// is a word, but a model turns that into a command too: "Grok build slash
/// cursor" → "Grok build /cursor". So only a "slash" that opens a sentence,
/// with at most a lead-in before it ("okay, slash clear"), may become one,
/// and only as often as it was said that way.
fn slash_mid_sentence(input: &str, output: &str, word: &str) -> bool {
    let (mut opened, mut mid, mut mid_other) = (0, 0, 0);
    for sentence in input.split_inclusive(['.', '!', '?', '\n']) {
        let said = words(sentence);
        let mut opening = true;
        for (i, w) in said.iter().enumerate() {
            if w == "slash" {
                let named = said.get(i + 1).is_some_and(|next| next == word);
                match (opening, named) {
                    (true, true) => opened += 1,
                    (false, true) => mid += 1,
                    (false, false) => mid_other += 1,
                    (true, false) => {}
                }
            }
            opening &= w == "forward" || DROPPABLE_WORDS.contains(&w.as_str());
        }
    }
    let is_word = |token: &str| words(token).first().is_some_and(|w| w == word);
    let commands = |text: &str| marked(text).iter().filter(|(mark, token)| *mark == "/" && is_word(token)).count();
    let typed = commands(input);
    if opened + typed == 0 {
        return mid + mid_other > 0;
    }
    // Written where it was said as a word, not where it opens.
    let misplaced = || {
        output.split_inclusive(['.', '!', '?', '\n']).any(|sentence| {
            let mut tokens = sentence.split_whitespace().skip_while(|t| words(t).iter().all(|w| DROPPABLE_WORDS.contains(&w.as_str())));
            tokens.next();
            tokens.any(|t| commands(t) > 0)
        })
    };
    mid > 0 && (commands(output) > opened + typed || (typed == 0 && misplaced()))
}

/// Commands and symbols have to come through cleanup as they went in.
///
/// A marked word in the output has to be one from the input, or stand for a
/// word that was said ("slash" for "/"): a model can't invent a command.
/// A marked word in the input has to still be there: a model can't spell it
/// back out or drop its symbol. It can only go when the speaker took it back
/// ("--force, no wait, --force-with-lease").
fn check_marks(input: &str, output: &str, input_words: &[String], output_words: &[String]) -> Result<(), CleanupError> {
    let (said, written) = (marked(input), marked(output));
    for (mark, token) in &written {
        let kept = said.iter().any(|(_, t)| t.eq_ignore_ascii_case(token));
        // The word for the symbol has to sit right next to the word it
        // marks: "pound general" can become "#general", but "a pound of
        // coffee" can't become "#coffee".
        let marked_words = words(token);
        let cues = MARKS.iter().filter(|(m, _)| m == mark).flat_map(|(_, cues)| cues.iter());
        let spoken = marked_words.first().zip(marked_words.last()).is_some_and(|(first, last)| {
            cues.clone().any(|cue| {
                input_words.windows(2).any(|pair| (pair[0] == *cue && pair[1] == *first) || (pair[0] == *last && pair[1] == *cue))
            })
        });
        // "/etc/hosts" and "/index.html" are paths.
        let command = *mark == "/" && !token[1..].contains(['/', '.']);
        if command && marked_words.first().is_some_and(|first| slash_mid_sentence(input, output, first)) {
            return Err(CleanupError::Rejected(format!("made a command from the middle of a sentence: {token}")));
        }
        if !kept && !spoken {
            return Err(CleanupError::Rejected(format!("added a symbol that wasn't said: {token}")));
        }
    }
    let output_lower = output.to_lowercase();
    for (_, token) in &said {
        if output_lower.contains(&token.to_lowercase()) {
            continue;
        }
        let spelled_out = words(token).iter().all(|w| output_words.contains(w));
        if spelled_out || !needs_repair(input) {
            return Err(CleanupError::Rejected(format!("changed a command or symbol: {token}")));
        }
    }
    Ok(())
}

/// A text with names written in code taken apart ("notifyIfChanged") and
/// "!=" read as "not equal".
fn code_spelled_out(text: &str) -> String {
    static CODE_NOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!=|(^|[\s(])!([A-Za-z(])").unwrap());
    static HUMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").unwrap());
    let text = CODE_NOT.replace_all(text, "$1 not $2").replace('’', "'");
    HUMP.replace_all(&text, "$1 $2").into_owned()
}

/// The words of a text for counting small ones, lowercase, with where each
/// one ends: contractions whole, and a phrase said twice in a row ("I do
/// not, I do not want to") once. Takes what [`code_spelled_out`] returns.
fn counted_words(text: &str) -> Vec<(String, usize)> {
    let mut said: Vec<(String, usize)> = Vec::new();
    let mut end = 0;
    for piece in text.split_inclusive(|c: char| !c.is_alphanumeric() && c != '\'') {
        let word = piece.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '\'');
        if !word.is_empty() {
            said.push((word.to_lowercase(), end + word.len()));
        }
        end += piece.len();
    }
    for n in 1..=4 {
        let mut once: Vec<(String, usize)> = Vec::with_capacity(said.len());
        for word in said {
            once.push(word);
            let len = once.len();
            if len >= 2 * n && (len - 2 * n..len - n).all(|i| once[i].0 == once[i + n].0) {
                once.drain(len - 2 * n..len - n);
            }
        }
        said = once;
    }
    said
}

/// "not", "don't", "dont", "cannot", "never" and the rest. "no" is for
/// [`negations`] to judge.
fn is_negation(word: &str) -> bool {
    const BARE: &[&str] = &[
        "dont", "cant", "wont", "isnt", "arent", "wasnt", "werent", "doesnt", "didnt", "wouldnt", "couldnt", "shouldnt", "havent", "hasnt",
        "hadnt", "aint", "mustnt", "neednt",
    ];
    matches!(word, "not" | "cannot" | "never" | "none" | "nobody" | "nothing" | "nowhere" | "neither" | "nor" | "without")
        || word.ends_with("n't")
        || BARE.contains(&word)
}

/// Which of a text's counted words say no to something. A spoken "no" often
/// doesn't: it corrects ("no wait", "no, sorry") or answers ("No, it's
/// fine"), and may go. "neither" and its "nor" are one negation, so that
/// "neither … or" can be put right.
fn negations(text: &str, said: &[(String, usize)]) -> Vec<usize> {
    let mut neither = false;
    let mut out = Vec::new();
    for (i, (word, _)) in said.iter().enumerate() {
        let counts = match word.as_str() {
            "no" => no_negates(text, said, i),
            "nor" => !neither,
            w => is_negation(w),
        };
        neither |= word == "neither";
        if counts {
            out.push(i);
        }
    }
    out
}

/// Is the "no" at `i` a negation, going by the words around it?
fn no_negates(text: &str, said: &[(String, usize)], i: usize) -> bool {
    // What follows a "no" that corrects, and one that answers.
    const CORRECTS: &[&str] =
        &["wait", "sorry", "actually", "scratch", "hang", "hold", "rather", "correction", "oops", "oh", "um", "uh", "make", "no", "not"];
    const ANSWERS: &[&str] = &[
        "i", "i'm", "i've", "i'll", "i'd", "we", "we're", "we'll", "you", "you're", "they", "they're", "he", "he's", "she", "she's", "it",
        "it's", "its", "that", "that's", "thats", "this", "there's", "let's", "the", "yeah", "don't", "can't", "what", "send", "just",
        "who", "when", "where", "which", "why", "how", "well", "a", "an",
    ];
    // What's had or not had, so that the "no" belongs to what follows it
    // ("there was no wait").
    const HAVE: &[&str] = &[
        "have",
        "has",
        "had",
        "having",
        "got",
        "there",
        "there's",
        "is",
        "isn't",
        "are",
        "was",
        "were",
        "be",
        "been",
        "with",
        "almost",
        "virtually",
        "practically",
        "see",
        "saw",
        "found",
        "expect",
    ];
    const AFTER: &[&str] =
        &["at", "for", "in", "on", "to", "time", "times", "list", "when", "there", "here", "this", "today", "of", "and", "or"];
    const NOUNS: &[&str] = &["wait", "hold", "hang", "make", "correction", "scratch"];
    const STATES: &[&str] = &["said", "say", "says", "saying", "is", "was", "or", "a"];
    let next = said.get(i + 1).map(|(w, _)| w.as_str());
    let end = said[i].1;
    let previous = i.checked_sub(1).map_or("", |i| said[i].0.as_str());
    let paused_before = text[..end - said[i].0.len()].trim_end().ends_with(|c: char| !c.is_alphanumeric());
    if next.is_some_and(|w| NOUNS.contains(&w)) && HAVE.contains(&previous) && !paused_before {
        let noun = said[i + 1].1;
        // "It is no wait, it was" and "what was no wait what is": then it
        // does correct.
        let goes_on = text[noun..].starts_with(['.', '!', '?']) || said.get(i + 2).is_none_or(|(w, _)| AFTER.contains(&w.as_str()));
        return text[end..noun].chars().all(|c| c.is_alphanumeric() || c == ' ') && !text[noun..].starts_with(',') && goes_on;
    }
    if next.is_some_and(|w| CORRECTS.contains(&w)) || (i > 0 && said[i - 1].0 == "oh") {
        return false;
    }
    if text[end..].trim_start().chars().next().is_none_or(|c| !c.is_alphanumeric() && c != '-') {
        // "The answer is no."
        return !paused_before && i > 0 && STATES.contains(&said[i - 1].0.as_str());
    }
    let number = |w: &str| w.starts_with(|c: char| c.is_ascii_digit()) || NUMBER_WORDS[1..].contains(&w);
    // "three no four" corrects; "no 5-star reviews" doesn't.
    let another = paused_before || number(previous);
    !next.is_some_and(|w| ANSWERS.contains(&w) || (another && number(w) && w != "one"))
}

/// Does the "no" at `i` take back the word before it ("Iceland no Norway")?
/// Read on its own it's a negation ("we saw no snow"), but then the word
/// before it would still be there.
fn no_takes_back(said: &[(String, usize)], i: usize, output: &str) -> bool {
    const HOLDS: &[&str] =
        &["have", "has", "had", "got", "there", "there's", "here's", "it's", "that's", "i've", "we've", "they've", "you've"];
    let Some((before, _)) = i.checked_sub(1).map(|i| &said[i]) else { return false };
    let small = GLUE_WORDS.contains(&before.as_str()) || DROPPABLE_WORDS.contains(&before.as_str()) || HOLDS.contains(&before.as_str());
    !small && !words(output).contains(before)
}

/// Where each sentence of a text ends.
fn sentence_ends(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.char_indices().filter_map(|(i, c)| {
        let end = i + c.len_utf8();
        let ends = c == '\n' || (matches!(c, '.' | '!' | '?' | '…') && text[end..].chars().next().is_none_or(char::is_whitespace));
        ends.then_some(end)
    })
}

/// Did the speaker take back what's at `at`? Cleanup may take out what was
/// taken back, and nothing else, so a correction cue only counts where it
/// follows within a few words, in the same sentence or opening the next. An
/// empty range stands for the negation that ends there.
///
/// Besides the cues that send a whole dictation to repair, a "no" that is
/// no negation counts ("three, no, four"), and "wait not three".
fn taken_back_near(text: &str, at: std::ops::Range<usize>, output: &str) -> bool {
    const WORDS: usize = 8;
    const LEAD_INS: &[&str] = &["oh", "so", "and", "but", "well", "okay", "ok", "yeah", "um", "uh", "no", "wait"];
    let said = counted_words(text);
    let start = |i: usize| said[i].1 - said[i].0.len();
    let mut cues = route::correction_cues(text);
    // "There was no wait": not a correction at all.
    cues.retain(|cue| !(0..said.len()).any(|i| said[i].0 == "no" && cue.contains(&start(i)) && no_negates(text, &said, i)));
    for i in 1..said.len() {
        match said[i].0.as_str() {
            "no" if !no_negates(text, &said, i) || no_takes_back(&said, i, output) => cues.push(start(i)..said[i].1),
            "er" => cues.push(start(i)..said[i].1),
            "not" | "it's" if said[i - 1].0 == "wait" => cues.push(start(i - 1)..said[i - 1].1),
            _ => {}
        }
    }
    let follows = |cue: &std::ops::Range<usize>| {
        if at.end <= cue.start {
            let between = &text[at.end..cue.start];
            let opens = match sentence_ends(between).collect::<Vec<_>>()[..] {
                [] => true,
                // "Order 12 chairs. Oh, no wait, 14."
                [end] => words(&between[end..]).iter().all(|w| LEAD_INS.contains(&w.as_str())),
                _ => false,
            };
            return opens && words(between).len() <= WORDS;
        }
        // "not 3 but 4", "wait, not 3" and "sorry, I meant south, not north":
        // a "not" in the correction itself, about something that's gone.
        let after = text.get(cue.end..at.start).unwrap_or_default();
        let said = words(after);
        let gone = || !at.is_empty() || words(&text[at.end..]).first().is_some_and(|w| !words(output).contains(w));
        let straight = said.len() == 1;
        let corrects = said.len() <= 5 && said.last().is_some_and(|w| w == "not") && sentence_ends(after).next().is_none();
        at.start < cue.end || (corrects && (straight || gone()))
    };
    if cues.iter().any(follows) {
        return true;
    }
    // Said over, with or without it.
    let from = sentence_ends(&text[..at.start]).last().unwrap_or(0);
    let to = sentence_ends(&text[at.end..]).nth(1).map_or(text.len(), |end| at.end + end);
    has_repeated_sentence(&text[from..to])
}

/// The most words of two texts compared against each other, one's count
/// times the other's.
const MOST_PAIRS: usize = 4_000_000;

/// The words two texts have in common, in order: where each is in one and in
/// the other. None if they're too long to compare.
fn common_words<T: PartialEq>(a: &[T], b: &[T]) -> Option<Vec<(usize, usize)>> {
    let front = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let (rest_a, rest_b) = (&a[front..], &b[front..]);
    let back = rest_a.iter().rev().zip(rest_b.iter().rev()).take_while(|(a, b)| a == b).count();
    let (n, m) = (rest_a.len() - back, rest_b.len() - back);
    if n * m > MOST_PAIRS {
        return None;
    }
    let mut common = vec![0u32; (n + 1) * (m + 1)];
    let cell = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            common[cell(i, j)] =
                if rest_a[i] == rest_b[j] { common[cell(i + 1, j + 1)] + 1 } else { common[cell(i + 1, j)].max(common[cell(i, j + 1)]) };
        }
    }
    let mut out: Vec<(usize, usize)> = (0..front).map(|i| (i, i)).collect();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if rest_a[i] == rest_b[j] {
            out.push((front + i, front + j));
            (i, j) = (i + 1, j + 1);
        } else if common[cell(i + 1, j)] >= common[cell(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out.extend((0..back).map(|k| (front + n + k, front + m + k)));
    Some(out)
}

/// Is every negation in the answer about what it was about when it was
/// said? "Do not ship the Mac build. Ship the Windows build." has as many
/// as it does the other way around. A negation may move within its clause
/// ("don't think we should", "think we shouldn't"), and `spare` of them may
/// come from somewhere else.
fn negations_in_place(input: &str, said: &[(String, usize)], output: &str, written: &[(String, usize)], spare: usize) -> bool {
    /// The furthest one may move, in words.
    const FURTHEST: usize = 6;
    let (no_said, no_written) = (negations(input, said), negations(output, written));
    if no_written.is_empty() {
        return true;
    }
    let others = |list: &[(String, usize)], no: &[usize]| -> Vec<usize> {
        let no: HashSet<&usize> = no.iter().collect();
        (0..list.len()).filter(|i| !no.contains(i)).collect()
    };
    let (from, to) = (others(said, &no_said), others(written, &no_written));
    let word = |list: &[(String, usize)], at: &[usize]| at.iter().map(|&i| list[i].0.clone()).collect::<Vec<_>>();
    let Some(common) = common_words(&word(said, &from), &word(written, &to)) else { return true };
    let (from, to): (Vec<usize>, Vec<usize>) = common.iter().map(|&(a, b)| (from[a], to[b])).unzip();
    // Is there the end of a clause between the word at `a` and the one at `b`?
    let parted = |text: &str, list: &[(String, usize)], a: usize, b: usize| {
        let between = text.get(list[a].1..list[b].1.saturating_sub(list[b].0.len())).unwrap_or_default();
        between.contains(['.', ',', ';', ':', '!', '?', '\n'])
            || words(between).iter().any(|w| matches!(w.as_str(), "and" | "but" | "then" | "so" | "because"))
    };
    // Its place is how many of the words in common come before it.
    let same = |&a: &usize, &b: &usize| {
        let (x, y) = (from.partition_point(|&i| i < a), to.partition_point(|&i| i < b));
        let (low, high) = (x.min(y), x.max(y));
        if x == y {
            return true;
        }
        // In the text where it comes first, up to the word it's after in
        // the other; and there, back to the word it came before.
        let word = |list: &[usize], i: usize, or: usize| list.get(i).copied().unwrap_or(or);
        let (in_said, in_written) = if x < y {
            (parted(input, said, a, word(&from, high, said.len() - 1)), parted(output, written, to[low], b))
        } else {
            (parted(input, said, from[low], a), parted(output, written, b, word(&to, high, written.len() - 1)))
        };
        high - low <= FURTHEST && !(in_said && in_written)
    };
    let (mut next, mut strays) = (0, 0);
    for b in &no_written {
        match no_said[next..].iter().position(|a| same(a, b)) {
            Some(at) => next += at + 1,
            None => strays += 1,
        }
    }
    strays <= spare
}

/// Small words that turn a sentence around when they go ("recheck, then
/// notarize", "should not ship"), too small a change for the other checks to
/// see. Each has to come out as often as it went in, or as a word that
/// sounds the same ("then" for "than"). No negation may appear either.
///
/// Negations of every kind ("no", "never", "without") count together, so one
/// can be written another way ("no one" as "nobody").
///
/// `taken_back`: the speaker corrected themselves, so these may go with the
/// rest; a negation only if they did so near it, or `restarted` after a
/// pause, which leaves no mark to say where. `symbols`: the dictation may spell out punctuation or a list, where
/// "then" and "also" can turn into layout.
fn check_small_words(
    input: &str,
    output: &str,
    taken_back: bool,
    restarted: bool,
    symbols: bool,
    broken_off: &[String],
    alike: &dyn Fn(&str, &str) -> bool,
) -> Result<(), CleanupError> {
    let (input, output) = (code_spelled_out(input), code_spelled_out(output));
    let (said, written) = (counted_words(&input), counted_words(&output));
    let opened = crate::filter::without_abandoned_openers(&input);
    let kept = counted_words(&opened);
    let given_up: Vec<(&str, Vec<(String, usize)>)> = broken_off.iter().map(|b| (b.as_str(), counted_words(b))).collect();
    for small in ["not", "then", "if", "also"] {
        let negation = small == "not";
        let count = |text: &str, list: &[(String, usize)]| {
            if negation {
                negations(text, list).len()
            } else {
                list.iter().filter(|(w, _)| w == small).count()
            }
        };
        // Sound-alikes one text has more of than the other.
        let extra = |more: &[(String, usize)], less: &[(String, usize)]| {
            let sounds = |w: &str| alike(w, small) || (negation && alike(w, "no"));
            let others = |list: &[(String, usize)]| list.iter().filter(|(w, _)| !(negation && is_negation(w)) && sounds(w)).count();
            others(more).saturating_sub(others(less))
        };
        let wrote = count(&output, &written);
        if negation && wrote > count(&input, &said) + extra(&said, &written) {
            return Err(CleanupError::Rejected("added a negation".into()));
        }
        if negation && !negations_in_place(&input, &said, &output, &written, extra(&said, &written)) {
            return Err(CleanupError::Rejected("moved a negation".into()));
        }
        if if negation { restarted } else { taken_back || (symbols && matches!(small, "then" | "also")) } {
            continue;
        }
        let gone: usize = given_up.iter().map(|(text, list)| count(text, list)).sum();
        let mut needed = count(&input, &said).saturating_sub(gone).min(count(&opened, &kept));
        if wrote + extra(&written, &said) >= needed {
            continue;
        }
        if negation {
            let near = |&i: &usize| {
                let (word, end) = &said[i];
                (word == "no" && no_takes_back(&said, i, &output)) || taken_back_near(&input, *end..*end, &output)
            };
            needed = needed.saturating_sub(negations(&input, &said).iter().filter(|i| near(i)).count());
        }
        if wrote + extra(&written, &said) < needed {
            return Err(CleanupError::Rejected(match negation {
                true => "dropped a negation".into(),
                false => format!("dropped words nothing asked it to: {small}"),
            }));
        }
    }
    Ok(())
}

/// Pairs of words standing in the same place in both texts, where the model
/// wrote a different one: the byte range of the word in `input`, and the new
/// word. Only where as many words went in as came out.
fn replaced_words(input: &str, output_words: &[String]) -> Vec<(std::ops::Range<usize>, String)> {
    let mut spans: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, c) in input.char_indices().filter(|(_, c)| c.is_alphanumeric()) {
        match spans.last_mut().filter(|s| s.end == at) {
            Some(span) => span.end = at + c.len_utf8(),
            None => spans.push(at..at + c.len_utf8()),
        }
    }
    let said: Vec<String> = spans.iter().map(|s| input[s.clone()].to_lowercase()).collect();
    let Some(common) = common_words(&said, output_words) else { return Vec::new() };
    let mut out = Vec::new();
    let mut from = (0, 0);
    for (i, j) in common.into_iter().chain([(said.len(), output_words.len())]) {
        if i - from.0 == j - from.1 {
            out.extend((from.0..i).zip(from.1..j).map(|(a, b)| (spans[a].clone(), output_words[b].clone())));
        }
        from = (i + 1, j + 1);
    }
    out
}

/// "B2" from "b two", "v2" from "v two": letters that were said, joined to
/// digits. Digits are never counted as new words.
fn pieced_together(word: &str, known: &HashSet<String>) -> bool {
    let mut runs: Vec<String> = Vec::new();
    for c in word.chars() {
        match runs.last_mut().filter(|run| run.chars().next_back().is_some_and(|l| l.is_ascii_digit() == c.is_ascii_digit())) {
            Some(run) => run.push(c),
            None => runs.push(c.to_string()),
        }
    }
    runs.len() > 1 && runs.iter().all(|run| run.chars().all(|c| c.is_ascii_digit()) || known.contains(run))
}

/// Check that the model only cleaned the text and didn't write new content.
///
/// The model may remove, reorder and repunctuate words, and spell vocabulary
/// terms properly. It may not add substance: too many new words, or output
/// much longer than the input, means it answered, embellished or hallucinated.
///
/// It may not quietly lose substance either. Taking words out is the whole
/// job when the speaker corrected themselves, so a dictation with a
/// correction cue is left to the model. Without one, every word that isn't
/// filler has to survive: small models "tidy" a sentence that was already
/// fine by dropping a word or a clause from it.
///
/// It also may not add, drop or spell out a command or symbol (see
/// [`check_marks`]), lose a "not" or an "if" (see [`check_small_words`]), change
/// a number (see [`numbers`]), or write a name from the vocabulary where the
/// speaker said an ordinary word.
pub fn guardrail(input: &str, output: &str, vocabulary: &[String]) -> Result<(), CleanupError> {
    guardrail_with(input, output, vocabulary, &[], false)
}

/// [`guardrail`], with the user's own sound-alike pairs.
///
/// A word may be swapped for one that sounds the same: "wood" for "would",
/// "mic" for "Mike". The recogniser chose between them by guesswork, and
/// the sentence says which was meant. Only pairs from the built-in list
/// and the ones in `sound_alikes` (lowercase, either order) count; anything
/// looser would let a model change words.
///
/// `restarted`: the speaker paused and carried on mid-dictation, so a false
/// start may be in there ("Do I have to... how am I supposed to") and the
/// words of one may go, as they may after "scratch that".
pub fn guardrail_with(
    input: &str,
    output: &str,
    vocabulary: &[String],
    sound_alikes: &[(String, String)],
    restarted: bool,
) -> Result<(), CleanupError> {
    guardrail_after_breaks(input, output, vocabulary, sound_alikes, restarted, &[])
}

/// [`guardrail_with`], where the speaker broke off at a dash and started
/// over: `broken_off` holds the words given up on (see
/// [`broken_off`](crate::filter::broken_off)), and only those may go. A
/// word said again after the break still has to be there. Every other word
/// is checked as strictly as with no break at all.
pub fn guardrail_after_breaks(
    input: &str,
    output: &str,
    vocabulary: &[String],
    sound_alikes: &[(String, String)],
    restarted: bool,
    broken_off: &[String],
) -> Result<(), CleanupError> {
    let alike = |a: &str, b: &str| alike::listed(a, b) || sound_alikes.iter().any(|(x, y)| (x == a && y == b) || (x == b && y == a));
    // Extra spaces say nothing.
    let spaced = |text: &str| {
        static GAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\u{a0}]{2,}").unwrap());
        GAP.replace_all(text.trim(), " ").into_owned()
    };
    let (input, output) = (&*spaced(input), &*spaced(output));
    let input_words = words(input);
    let output_words = words(output);

    if output.is_empty() {
        return if input_words.len() <= 3 {
            numbers::check_numbers(input, output, vocabulary, broken_off, &alike)
        } else {
            Err(CleanupError::Rejected("empty output for a non-trivial dictation".into()))
        };
    }
    if output.chars().count() > input.chars().count() * 3 / 2 + 40 {
        return Err(CleanupError::Rejected("output much longer than the dictation".into()));
    }
    check_marks(input, output, &input_words, &output_words)?;

    let known: HashSet<String> = input_words
        .iter()
        .cloned()
        .chain(vocabulary.iter().flat_map(|t| words(t)))
        .chain(GLUE_WORDS.iter().map(|w| w.to_string()))
        .collect();
    // Vocabulary fixes can merge spoken pieces ("tam vo" → "Tamvo").
    let joined_input: String = input_words.concat();

    let novel: Vec<&String> = output_words
        .iter()
        .filter(|w| {
            !known.contains(*w)
                && !w.chars().all(|c| c.is_ascii_digit())
                && !joined_input.contains(w.as_str())
                && !pieced_together(w, &known)
                && !input_words.iter().any(|said| alike(w, said))
        })
        .collect();
    // Nothing in the output came from the speaker: a placeholder such as
    // "(Nothing to output.)" for a dictation that was only filler.
    let glue: HashSet<&str> = GLUE_WORDS.iter().copied().collect();
    let substance = output_words.iter().filter(|w| !glue.contains(w.as_str())).count();
    if !novel.is_empty() && novel.len() == substance {
        return Err(CleanupError::Rejected("output shares no words with the dictation".into()));
    }
    let allowed = 2.max(output_words.len() / 10);
    if novel.len() > allowed {
        let sample: Vec<&str> = novel.iter().take(5).map(|s| s.as_str()).collect();
        return Err(CleanupError::Rejected(format!("introduced new words: {}", sample.join(", "))));
    }

    // Being in the vocabulary isn't enough to take an ordinary word's place:
    // a "main entrance" isn't Meena's.
    let terms: HashSet<String> = vocabulary.iter().flat_map(|t| words(t)).collect();
    for (at, new) in replaced_words(input, &output_words) {
        let old = input[at.clone()].to_lowercase();
        let named = terms.contains(&new) && !input_words.contains(&new) && !GLUE_WORDS.contains(&new.as_str());
        if named && !alike(&new, &old) && learn::is_everyday_speech(input, at.start, at.end) {
            return Err(CleanupError::Rejected(format!("wrote a name for an ordinary word: {old} → {new}")));
        }
    }

    // Spoken punctuation and symbols ("new line", "underscore") turn into
    // characters, so their words are expected to go.
    // That says nothing about "not", "if" or "anyway".
    let taken_back = restarted || needs_repair(input);
    let symbols = skip::FORMAT_CUES.is_match(input) || skip::CODE_CUES.is_match(input);
    check_small_words(input, output, taken_back, restarted, symbols, broken_off, &alike)?;
    numbers::check_numbers(input, output, vocabulary, broken_off, &alike)?;
    if !taken_back {
        // A word that became its symbol ("number 42" → "#42") was written,
        // not dropped.
        let written: Vec<&str> = marked(output).iter().map(|(mark, _)| *mark).collect();
        let anyways = input_words.iter().filter(|w| matches!(w.as_str(), "anyway" | "anyways")).count();
        let anyway_opens = ANYWAY_OPENER.find_iter(input).count() == anyways;
        let dropped_from = |said: &[String]| {
            let mut dropped = dropped_words(said, &output_words, &alike);
            dropped.retain(|w| !MARKS.iter().any(|(mark, cues)| written.contains(mark) && cues.contains(&w.as_str())));
            dropped.retain(|w| !(anyway_opens && w.starts_with("anyway")));
            dropped.retain(|w| !symbols || matches!(w.as_str(), "anyway" | "anyways"));
            dropped
        };
        let mut dropped = dropped_from(&input_words);
        // An opener the speaker broke off and started again from ("So I
        // was going to, I wanted to ask") may go, as long as everything
        // after it is still there.
        if !dropped.is_empty() {
            let rest = words(&crate::filter::without_abandoned_openers(input));
            if rest.len() < input_words.len() {
                dropped = dropped_from(&rest);
            }
        }
        // Words broken off at a dash may go, if they were only said there.
        if !dropped.is_empty() && !broken_off.is_empty() {
            let given_up: Vec<String> = broken_off.iter().flat_map(|b| words(b)).collect();
            let times = |list: &[String], w: &String| list.iter().filter(|x| *x == w).count();
            dropped.retain(|w| times(&given_up, w) < times(&input_words, w));
        }
        // A misheard word swapped for the vocabulary term it was ("Tori" →
        // "Tauri") leaves the output one word the speaker "said" short.
        let said: HashSet<&String> = input_words.iter().collect();
        let swapped = output_words.iter().filter(|w| terms.contains(*w) && !said.contains(w)).count();
        if dropped.len() > swapped {
            let sample: Vec<&str> = dropped.iter().take(5).map(|s| s.as_str()).collect();
            return Err(CleanupError::Rejected(format!("dropped words nothing asked it to: {}", sample.join(", "))));
        }
    }
    Ok(())
}

/// Undo a model padding out a name from the vocabulary: the speaker said
/// "Priya", the model wrote "Priya Raman". Any multi-word term in the output
/// is trimmed back to the words the speaker actually said.
pub fn trim_expanded_terms(input: &str, output: &str, vocabulary: &[String]) -> String {
    let said: HashSet<String> = words(input).into_iter().collect();
    let mut out = output.to_string();
    for term in vocabulary {
        let parts: Vec<&str> = term.split_whitespace().collect();
        if parts.len() < 2 || !out.contains(term.as_str()) {
            continue;
        }
        // A respelling counts as said ("Rahman" → "Raman"); a new word doesn't.
        let was_said = |w: &String| said.contains(w) || said.iter().any(|s| strsim::jaro_winkler(s, w) >= 0.85);
        let kept: Vec<&str> = parts.iter().copied().filter(|p| words(p).iter().all(was_said)).collect();
        if !kept.is_empty() && kept.len() < parts.len() {
            out = out.replace(term.as_str(), &kept.join(" "));
        }
    }
    out
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
}

/// Strip wrappers small models like to add despite instructions, and the
/// <think> block some open models emit before answering.
pub(crate) fn tidy_output(raw: &str) -> String {
    let raw = match (raw.find("<think>"), raw.find("</think>")) {
        (Some(start), Some(end)) if end > start => format!("{}{}", &raw[..start], &raw[end + "</think>".len()..]),
        _ => raw.to_string(),
    };
    let mut text = raw.trim();
    for tag in ["<output>", "</output>"] {
        text = text.trim_start_matches(tag).trim_end_matches(tag).trim();
    }
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') && text.matches('"').count() == 2 {
        text = &text[1..text.len() - 1];
    }
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guardrail_accepts_repairs() {
        let input = "Send it to Sam on Friday. Actually, I actually want it to go to Priya instead.";
        assert!(guardrail(input, "Send it to Priya on Friday.", &[]).is_ok());
    }

    #[test]
    fn guardrail_accepts_spoken_corrections() {
        // "wait", "change it to" and "oops, I meant" take back what came
        // before them, and the cue words go with it.
        let cases = [
            ("Send it Tuesday, wait, Wednesday.", "Send it Wednesday."),
            ("Send it Tuesday. Wait, Wednesday.", "Send it Wednesday."),
            ("The meeting is at three, change it to four.", "The meeting is at four."),
            ("The meeting is at 3. Change it to 4.", "The meeting is at 4."),
            ("Tell Sam, oops, I meant Priya, about the launch.", "Tell Priya about the launch."),
            ("Tell Sam. Oops, I meant Priya, about the launch.", "Tell Priya about the launch."),
        ];
        for (input, output) in cases {
            assert!(guardrail(input, output, &[]).is_ok(), "{input} -> {output}: {:?}", guardrail(input, output, &[]));
        }
    }

    #[test]
    fn guardrail_still_guards_wait_and_change_as_ordinary_words() {
        // No correction here: dropping words is still a slip.
        assert!(guardrail("Wait for me at the door.", "Wait at the door.", &[]).is_err());
        assert!(guardrail("We need to change it to match the spec.", "We need to match the spec.", &[]).is_err());
        assert!(guardrail("I can't wait.", "I can't.", &[]).is_err());
        assert!(guardrail("I meant to call you about the launch.", "I meant to call you.", &[]).is_err());
    }

    #[test]
    fn guardrail_accepts_vocab_merges() {
        assert!(guardrail("push the tam vo build", "Push the Tamvo build.", &[]).is_ok());
        assert!(guardrail("ask siobhan", "Ask Siobhán.", &["Siobhán".into()]).is_ok());
    }

    #[test]
    fn guardrail_rejects_words_dropped_for_no_reason() {
        // Clean sentences a local model shortened on LibriSpeech.
        let input = "They approached the door, flanked on each side by a narrow tower or projection of the edifice.";
        assert!(guardrail(input, "They approached the door, flanked on each side by a narrow projection of the edifice.", &[]).is_err());
        assert!(guardrail("Husband, the next thing to a wife.", "The next thing to a wife.", &[]).is_err());
        let input = "She was doing everything, almost everything, within her power.";
        assert!(guardrail(input, "She was doing everything within her power.", &[]).is_err());
    }

    #[test]
    fn guardrail_keeps_small_words_that_carry_meaning() {
        assert!(guardrail("Fix it, recheck, then notarize, if nothing comes up.", "Fix it, recheck, notarize, if nothing comes up.", &[])
            .is_err());
        assert!(guardrail("Merge it if the tests pass.", "Merge it, the tests pass.", &[]).is_err());
        // A word inside a longer one isn't that word.
        assert!(guardrail("Sign in, then check the authentication.", "Sign in, check the authentication.", &[]).is_err());
        assert!(guardrail("It's bigger then the last one.", "It's bigger than the last one.", &[]).is_ok());
        assert!(guardrail("So it's bigger then mine rather than smaller.", "It's bigger than mine rather than smaller.", &[]).is_ok());
        // One of two.
        assert!(guardrail("So if it fails, stop, and if it passes, ship.", "If it fails, stop, and it passes, ship.", &[]).is_err());
        // Written into a name in code.
        assert!(guardrail("Rename it to notify if changed in camel case.", "Rename it to notifyIfChanged.", &[]).is_ok());
        assert!(guardrail("Call it is not empty in camel case.", "Call it isNotEmpty.", &[]).is_ok());
        assert!(guardrail("Check that x not equals null.", "Check that x != null.", &[]).is_ok());
    }

    #[test]
    fn guardrail_never_loses_or_adds_a_not() {
        assert!(guardrail("So we should not ship this today.", "We should ship this today.", &[]).is_err());
        assert!(guardrail("So we shouldn't ship this today.", "We should ship this today.", &[]).is_err());
        assert!(guardrail("So we should ship this today.", "We should not ship this today.", &[]).is_err());
        // One of two.
        assert!(guardrail("It's not slow and it's not broken.", "It's slow and it's not broken.", &[]).is_err());
        // The same thing written another way.
        assert!(guardrail("So we do not need it.", "We don't need it.", &[]).is_ok());
        assert!(guardrail("so we dont need it", "We don’t need it.", &[]).is_ok());
        assert!(guardrail("I can not open it", "I cannot open it.", &[]).is_ok());
        assert!(guardrail("tie a not in the rope", "Tie a knot in the rope.", &[]).is_ok());
        // Taken back along with what it was part of, or said twice.
        assert!(guardrail("Do not send it, scratch that, send it today.", "Send it today.", &[]).is_ok());
        assert!(guardrail("I do not, I do not want to go there.", "I do not want to go there.", &[]).is_ok());
        let input =
            "Combine this SVG with the overall schematic. And...oh wait, not the schematic. The uh...yeah, overall schematic. And it.";
        assert!(guardrail(input, "Combine this SVG with the overall schematic. And it.", &[]).is_ok());
    }

    fn accepts(cases: &[(&str, &str)]) {
        for (input, output) in cases {
            let result = guardrail(input, output, &[]);
            assert!(result.is_ok(), "{input} -> {output}: {result:?}");
        }
    }

    fn rejects(cases: &[(&str, &str)]) {
        for (input, output) in cases {
            assert!(guardrail(input, output, &[]).is_err(), "let through: {input} -> {output}");
        }
    }

    #[test]
    fn guardrail_rejects_a_changed_number() {
        rejects(&[
            ("Send 25 invoices to Sam.", "Send 35 invoices to Sam."),
            ("Send twenty five invoices to Sam.", "Send 20 invoices to Sam."),
            ("Meet me at two thirty pm.", "Meet me at 2:13 PM."),
            ("Upgrade to version 2.5 today.", "Upgrade to version 25 today."),
            ("It costs three thousand dollars.", "It costs $300."),
            ("Call five five five one two one two.", "Call 555-1213."),
            ("One apple for Sam.", "Two apples for Sam."),
            ("Ship it on the first.", "Ship it on the 2nd."),
            // Said twice, so it may go once.
            ("What are the ten best places, the ten best places in London?", "What are the best places in London?"),
            // One number standing in for two.
            ("Buy 5 apples and 6 pears.", "Buy 5 apples and 5 pears."),
        ]);
    }

    #[test]
    fn guardrail_rejects_a_dropped_or_added_number() {
        rejects(&[
            ("Order 12 chairs and 4 tables.", "Order 12 chairs and tables."),
            ("Order twelve chairs and four tables.", "Order 12 chairs and tables."),
            ("Book the room for the team.", "Book room 4 for the team."),
            ("Meet at three in room 12.", "Meet in room 12."),
            ("at 25", ""),
            // A pause isn't a correction.
            ("Order 12 chairs, then call Sam.", "Order chairs, then call Sam."),
        ]);
    }

    #[test]
    fn guardrail_accepts_numbers_written_another_way() {
        accepts(&[
            ("send twenty five invoices", "Send 25 invoices."),
            ("send twenty-five invoices", "Send 25 invoices."),
            ("meet at two thirty pm", "Meet at 2:30 PM."),
            ("meet at seven oh five", "Meet at 7:05."),
            ("meet at ten o'clock", "Meet at 10:00."),
            ("it went up five percent", "It went up 5%."),
            ("it costs three dollars", "It costs $3."),
            ("it costs two dollars and fifty", "It costs $2.50."),
            ("it costs three thousand dollars", "It costs $3,000."),
            ("it costs five k", "It costs 5K."),
            ("it raised one point five million", "It raised 1.5 million."),
            ("it raised 1.5 million", "It raised $1,500,000."),
            ("it raised five million", "It raised 5M."),
            ("the first of May", "The 1st of May."),
            ("on June twelfth", "On June 12."),
            ("it takes five to ten minutes", "It takes 5-10 minutes."),
            ("between one hundred and two hundred people", "Between 100 and 200 people."),
            ("a hundred people", "100 people."),
            ("call five five five one two one two", "Call 555-1212."),
            ("call 5551212", "Call 555-1212."),
            ("back in eighteen thirty eight", "Back in 1838."),
            ("by twenty twenty six", "By 2026."),
            ("by two thousand and eight", "By 2008."),
            ("two hundred and forty chairs", "240 chairs."),
            ("cell b two", "Cell B2."),
            ("add two and a half cups", "Add 2.5 cups."),
            ("add half a cup", "Add 1/2 a cup."),
            ("give me a second", "Give me a second."),
            ("two three five", "235"),
            ("a ratio of point seven eight", "A ratio of 0.78."),
            ("a ratio of point seven eight", "A ratio of .78."),
            ("wake me at oh six fifteen", "Wake me at 0615."),
            ("wake me at six fifteen", "Wake me at 06:15."),
            ("patent ten comma seven eighty nine comma four fifty six", "Patent 10,789,456."),
            ("between five and ten thousand dollars", "Between $5,000 and $10,000."),
            ("about four hundred and twenty thousand people", "About 420,000 people."),
            ("it was a dollar seventy nine", "It was $1.79."),
            ("it costs fifteen percent or so", "It costs 15% or so."),
        ]);
    }

    #[test]
    fn guardrail_accepts_a_number_taken_back() {
        accepts(&[
            ("meet at three, no wait, four", "Meet at 4."),
            ("Order 12 chairs. Scratch that, order 14 chairs.", "Order 14 chairs."),
            // Said twice.
            ("What are the ten best places, the ten best places in London?", "What are the 10 best places in London?"),
            ("Give me the top 10, the top 10 of them.", "Give me the top 10 of them."),
            ("We meet at 3 o'clock. Change it to 4 o'clock.", "We meet at 4 o'clock."),
            ("So I was going to, I wanted to ask for 3 chairs.", "I wanted to ask for 3 chairs."),
        ]);
        // The new number still has to be the one that was said.
        rejects(&[("meet at three, no wait, four", "Meet at 5.")]);
        // A correction at one end of a dictation doesn't excuse the other.
        let long = "Send it to Sam, no wait, Priya. After that I need you to go through the whole list with the rest of the \
                    team and make sure that everybody has had a good look at it, then order 12 chairs.";
        let lost = "Send it to Priya. After that I need you to go through the whole list with the rest of the team and make \
                    sure that everybody has had a good look at it, then order chairs.";
        rejects(&[(long, lost)]);
    }

    #[test]
    fn guardrail_lets_list_numbers_come_and_go() {
        accepts(&[
            ("Three things. First the deck. Second the room.", "Three things:\n1. The deck\n2. The room"),
            ("Three things. First the deck. Third the room.", "Three things:\n- The deck\n- The room"),
            ("Here are two things, the deck, and the room.", "Here are two things:\n1. The deck\n2. The room"),
        ]);
        accepts(&[("one venum two sapphire", "1. Venum\n2. Sapphire")]);
        // Amounts in the list are not its numbering.
        rejects(&[("Shopping list, 12 eggs, 3 pears.", "Shopping list:\n- Eggs\n- Pears")]);
    }

    #[test]
    fn guardrail_takes_a_number_from_the_vocabulary_or_a_sound_alike() {
        assert!(guardrail("deploy the kubernetes cluster", "Deploy the k8s cluster.", &["k8s".into()]).is_ok());
        accepts(&[("there are to files in the folder", "There are two files in the folder.")]);
        rejects(&[("wait for four hours for Sam", "Wait for hours for Sam.")]);
        let broken = ["Get twelve chairs".to_string()];
        assert!(guardrail_after_breaks("Get twelve chairs. Call Sam.", "Call Sam.", &[], &[], false, &broken).is_ok());
    }

    #[test]
    fn guardrail_never_loses_or_adds_any_negation() {
        rejects(&[
            ("There is no budget for this.", "There is budget for this."),
            ("There is budget for this.", "There is no budget for this."),
            ("We never ship on Friday.", "We ship on Friday."),
            ("None of the tests pass.", "The tests pass."),
            ("Nobody signed off on it.", "Somebody signed off on it."),
            ("Ship it without the flag on.", "Ship it with the flag on."),
            ("So nothing is broken.", "So something is broken."),
            ("We have no roses left.", "We've roses left."),
            ("Neither build passes.", "Either build passes."),
            ("I can't make it on Friday.", "I can make it on Friday."),
            ("I wont make it on Friday.", "I will make it on Friday."),
            ("I think the answer is no.", "I think the answer is yes."),
            // The cue is nowhere near it.
            (
                "Send it to Sam, no wait, Priya. After that I need you to go through the whole list with the rest of the team and make sure \
                 that everybody has had a good look at it, and do not ship it.",
                "Send it to Priya. After that I need you to go through the whole list with the rest of the team and make sure that everybody \
                 has had a good look at it, and do ship it.",
            ),
        ]);
    }

    #[test]
    fn guardrail_does_not_take_a_spoken_no_for_a_negation() {
        accepts(&[
            ("Send it Tuesday, no, sorry, Wednesday.", "Send it Wednesday."),
            ("Send it Tuesday no wait Wednesday.", "Send it Wednesday."),
            ("No wait, send it Wednesday.", "Send it Wednesday."),
            ("No I think it's fine.", "No, I think it's fine."),
            ("Grab milk, eggs, no, scratch that, not eggs, bread and coffee.", "Grab milk, bread and coffee."),
            // "no" on its own, taking back the word before it.
            ("Order three no four chairs. Sorry, red ones.", "Order 4 red chairs."),
            ("Sorry, it starts at count sixty four no count seventy two.", "It starts at count 72."),
            ("Sigrid is from Iceland no Norway, sorry.", "Sigrid is from Norway."),
            ("The florist quoted us eight hundred, sorry. No, eight fifty for the roses.", "The florist quoted us 850 for the roses."),
            ("Newton's law, oh no his second one, sorry.", "His second one."),
            // Said another way.
            ("No one signed off on it.", "Nobody signed off on it."),
            ("Neither Sam or Priya signed off.", "Neither Sam nor Priya signed off."),
            ("I know problem solving is hard.", "I know problem solving is hard."),
            ("It ships with no flag.", "It ships with no flag."),
        ]);
    }

    #[test]
    fn guardrail_rejects_a_slash_command_made_from_the_middle_of_a_sentence() {
        rejects(&[
            ("Grok build slash cursor", "Grok build /cursor"),
            ("Grok build slash cursor.", "Grok build `/cursor`."),
            ("Grok build, forward slash cursor", "Grok build /cursor"),
            ("Use the slash command clear", "Use the /clear"),
            ("Slash clear. Then Grok build slash cursor.", "/clear. Then Grok build /cursor."),
        ]);
        accepts(&[
            // Said first, as a command is.
            ("Slash code review", "/code-review"),
            ("Okay, slash clear", "/clear"),
            ("Forward slash clear", "/clear"),
            ("That's done. Slash clear.", "That's done. /clear"),
            // The rules wrote it.
            ("so run /cursor again", "Run /cursor again."),
            ("so run /cursor and slash cursor", "Run /cursor and slash cursor."),
            // A path, and a word that isn't a command at all.
            ("look in slash etc slash hosts", "Look in /etc/hosts."),
            ("look in the src directory", "Look in /src."),
            ("look at uri slash index dot html", "Look at URI /index.html."),
            // Other marks in backticks are left to the other rules.
            ("add the retry decorator to it", "Add the `@retry` decorator to it."),
            ("um Grok build slash cursor", "Grok build slash cursor."),
            ("the Grok build slash cursor thing", "The Grok build/cursor thing."),
        ]);
    }

    #[test]
    fn guardrail_lets_anyway_go_only_as_an_opener() {
        assert!(guardrail("Anyway, the build is green.", "The build is green.", &[]).is_ok());
        assert!(guardrail("So anyway, the build is green.", "The build is green.", &[]).is_ok());
        // "Any way we can tell", as the recogniser writes it.
        assert!(guardrail("Anyway we can tell if it broke.", "We can tell if it broke.", &[]).is_err());
        assert!(guardrail("Anyway we can tell if it broke.", "Any way we can tell if it broke?", &[]).is_ok());
        // A word that could be spoken punctuation doesn't excuse it.
        assert!(guardrail("Anyway we can tell and not put a period.", "We can tell and not put a period.", &[]).is_err());
        assert!(guardrail("Do not add a period.", "Do add a period.", &[]).is_err());
        assert!(guardrail("I'd ship it anyway.", "I'd ship it.", &[]).is_err());
    }

    #[test]
    fn guardrail_rejects_a_name_in_place_of_an_ordinary_word() {
        if !std::path::Path::new("/usr/share/dict/words").exists() {
            return;
        }
        let names = ["Meena".to_string(), "Marc".to_string(), "Tauri".to_string()];
        let input = "Side door on Garden Street at Library Main Entrance.";
        assert!(guardrail(input, "Side door on Garden Street at Library Meena Entrance.", &names).is_err());
        assert!(guardrail("Use the main door.", "Use the Meena door.", &names).is_err());
        // Written as a name, or no word at all: it may be that name.
        assert!(guardrail("I asked Mark about it.", "I asked Marc about it.", &names).is_ok());
        assert!(guardrail("I moved it off of Tori.", "I moved it off of Tauri.", &names).is_ok());
        let full = ["Brooke Hill".to_string()];
        assert!(guardrail("I asked Brook Hill about it.", "I asked Brooke Hill about it.", &full).is_ok());
        // Taught by the user.
        let taught = [("main".to_string(), "meena".to_string())];
        assert!(guardrail_with("Use the main door.", "Use the Meena door.", &names, &taught, false).is_ok());
    }

    #[test]
    fn guardrail_lets_an_abandoned_opener_go() {
        let input = "So I was going to, I wanted to ask if you could cover my shift on Saturday.";
        assert!(guardrail(input, "I wanted to ask if you could cover my shift on Saturday.", &[]).is_ok());
        assert!(guardrail("We should, let's move the review to Thursday.", "Let's move the review to Thursday.", &[]).is_ok());
        assert!(guardrail("Can you send the - how do I export this as a PDF?", "How do I export this as a PDF?", &[]).is_ok());
        assert!(guardrail(
            "So, I was going to—I wanted to ask if you could cover my shift.",
            "I wanted to ask if you could cover my shift.",
            &[]
        )
        .is_ok());
        // The opener may go, nothing after it may.
        assert!(guardrail(input, "I wanted to ask if you could cover my shift.", &[]).is_err());
        assert!(guardrail(input, "Cover my shift on Saturday.", &[]).is_err());
        // An opener that was meant: it doesn't break off, or what follows carries it on.
        assert!(guardrail("After the launch, we need to update the pricing page.", "We need to update the pricing page.", &[]).is_err());
        assert!(guardrail("Send the report to, I think it was Sarah in finance.", "I think it was Sarah in finance.", &[]).is_err());
        assert!(guardrail("Send the invoice to, Sarah needs it by Friday.", "Sarah needs it by Friday.", &[]).is_err());
        assert!(guardrail("Thanks to, I'd say, the whole team for shipping.", "I'd say the whole team for shipping.", &[]).is_err());
    }

    #[test]
    fn guardrail_lets_ordinary_cleanup_drop_words() {
        // Fillers and lead-ins.
        assert!(guardrail("Also, like, any info we can get from him.", "Also, any info we can get from him.", &[]).is_ok());
        assert!(guardrail("So I think we should, you know, ship on Friday", "I think we should ship on Friday.", &[]).is_ok());
        // Numbers and symbols written down.
        let input = "on the thirtieth of October eighteen thirty eight a company of two hundred and forty";
        assert!(guardrail(input, "On the 30th of October 1838, a company of 240.", &[]).is_ok());
        assert!(guardrail("it went up twelve percent", "It went up 12%.", &[]).is_ok());
        // Respellings and merges.
        assert!(guardrail("Unk and O Jo sat on a fallen tree trunk.", "Unk and Ojo sat on a fallen tree-trunk.", &[]).is_ok());
        assert!(guardrail("ask Priya Rahman about it", "Ask Priya Raman about it.", &["Priya Raman".into()]).is_ok());
        // A misheard word replaced by the vocabulary term it was.
        let fixed = "I moved the Torvalen landing page off of Tauri.";
        assert!(guardrail("I moved the tarvalen landing page off of Tori.", fixed, &["Torvalen".into(), "Tauri".into()]).is_ok());
        // Stutters.
        assert!(guardrail("I I think the the build is fine", "I think the build is fine.", &[]).is_ok());
        // Spoken formatting and, in code, spoken symbols.
        assert!(guardrail("Thanks for the help. New paragraph. See you Monday.", "Thanks for the help.\n\nSee you Monday.", &[]).is_ok());
        assert!(guardrail("rename the function to parse underscore config", "Rename the function to parse_config.", &[]).is_ok());
        // A correction: taking words out is the point.
        assert!(guardrail("Let's meet at three, no wait, four, in the big room.", "Let's meet at four in the big room.", &[]).is_ok());
    }

    #[test]
    fn guardrail_lets_a_sound_alike_be_swapped() {
        let input = "I wood like to send the report to their office before it gets too late";
        assert!(guardrail(input, "I would like to send the report to their office before it gets too late.", &[]).is_ok());
        assert!(guardrail("put it over their on the shelf by the door", "Put it over there on the shelf by the door.", &[]).is_ok());
        assert!(guardrail("plug the mike into the mixer on the left side", "Plug the mic into the mixer on the left side.", &[]).is_ok());
        // Not a sound-alike: a different word.
        assert!(guardrail(input, "I could like to send the report to their office before it gets too late.", &[]).is_err());
        // The other word was already said, so nothing was swapped for it.
        assert!(guardrail("the wood would not burn in the stove", "The would not burn in the stove.", &[]).is_err());
    }

    #[test]
    fn only_words_broken_off_at_a_dash_may_go() {
        let input = "We should probably move the meeting. Thursday works better for everyone.";
        let broken = ["We should probably move the meeting".to_string()];
        assert!(guardrail_after_breaks(input, "Thursday works better for everyone.", &[], &[], false, &broken).is_ok());
        // Nothing broken off: every word has to stay, as before.
        assert!(guardrail_after_breaks(input, "Thursday works better for everyone.", &[], &[], false, &[]).is_err());
        // The words after the break still have to be there.
        assert!(guardrail_after_breaks(input, "Thursday works better.", &[], &[], false, &broken).is_err());
        // A word said both before and after the break has to stay.
        let input = "The meeting should move. The meeting works better on Thursday.";
        let broken = ["The meeting should move".to_string()];
        assert!(guardrail_after_breaks(input, "Works better on Thursday.", &[], &[], false, &broken).is_err());
        assert!(guardrail_after_breaks(input, "The meeting works better on Thursday.", &[], &[], false, &broken).is_ok());
    }

    #[test]
    fn guardrail_takes_the_users_own_sound_alikes() {
        let input = "the kernel signed off on the plan this morning";
        let fixed = "The colonel signed off on the plan this morning.";
        assert!(guardrail(input, fixed, &[]).is_err());
        assert!(guardrail_with(input, fixed, &[], &[("kernel".into(), "colonel".into())], false).is_ok());
    }

    #[test]
    fn guardrail_keeps_commands_and_symbols() {
        // Same words, different text: only the marks tell them apart.
        assert!(guardrail("/goal clear", "/goal clear", &[]).is_ok());
        assert!(guardrail("/goal clear", "GoalClear", &[]).is_err());
        assert!(guardrail("/goal clear", "Goal clear.", &[]).is_err());
        assert!(guardrail("so run it with --force", "Run it with --force.", &[]).is_ok());
        assert!(guardrail("so run it with --force", "Run it with force.", &[]).is_err());
        assert!(guardrail("um @Priya can you review this", "@Priya, can you review this?", &[]).is_ok());
        assert!(guardrail("um @Priya can you review this", "Priya, can you review this?", &[]).is_err());
        assert!(guardrail("post it in #general", "Post it in general.", &[]).is_err());
        assert!(guardrail("git commit -m wip", "Git commit m wip.", &[]).is_err());
    }

    #[test]
    fn guardrail_rejects_symbols_nobody_said() {
        assert!(guardrail("the goal is clear", "/goal is clear", &[]).is_err());
        assert!(guardrail("tell priya the build is green", "@Priya the build is green", &[]).is_err());
        assert!(guardrail("we launch on friday", "We #launch on Friday.", &[]).is_err());
        // Said as a word, written as its symbol: that's cleanup's job.
        assert!(guardrail("ping at priya about the launch", "Ping @Priya about the launch.", &[]).is_ok());
        assert!(guardrail("push with dash dash force", "Push with --force.", &[]).is_ok());
        assert!(guardrail("it fixes issue number 42", "It fixes issue #42.", &[]).is_ok());
        assert!(guardrail("use the force flag", "Use --force.", &[]).is_ok());
        // The word was said, but not about this.
        assert!(guardrail("a pound of coffee and I'm at Priya's place", "#coffee at Priya's place", &[]).is_err());
        assert!(guardrail("look at the dash board for priya", "Look at the --board for @Priya.", &[]).is_err());
        // Marks that aren't commands: a list, a negative number, a fraction.
        assert!(guardrail("first eggs second milk", "- eggs\n- milk", &[]).is_ok());
        assert!(guardrail("it dropped to minus 5 or so and or less", "It dropped to -5 or so and/or less.", &[]).is_ok());
    }

    #[test]
    fn guardrail_lets_a_correction_take_a_symbol_back() {
        let input = "send it to @Sam, no wait, @Priya";
        assert!(guardrail(input, "Send it to @Priya.", &[]).is_ok());
        // Without a correction, a mention can't just vanish.
        assert!(guardrail("send it to @Sam and @Priya today", "Send it to @Priya today.", &[]).is_err());
    }

    #[test]
    fn guardrail_accepts_letters_joined_to_digits() {
        assert!(guardrail("b two", "B2", &[]).is_ok());
        assert!(guardrail("put the total in cell b 2", "Put the total in cell B2.", &[]).is_ok());
        assert!(guardrail("b two", "Q7", &[]).is_err());
    }

    #[test]
    fn guardrail_rejects_answers() {
        let input = "what's the capital of France";
        assert!(guardrail(input, "The capital of France is Paris, a city known for the Eiffel Tower.", &[]).is_err());
    }

    #[test]
    fn guardrail_rejects_placeholders_for_nothing() {
        // What hosted models write when a dictation was only filler.
        assert!(guardrail("um uh", "(Nothing to output.)", &[]).is_err());
        assert!(guardrail("um uh", "(No output)", &[]).is_err());
    }

    #[test]
    fn guardrail_rejects_empty_for_long_input() {
        assert!(guardrail("this is a real sentence with words", "", &[]).is_err());
        assert!(guardrail("um okay", "", &[]).is_ok());
    }

    #[test]
    fn trims_names_the_speaker_did_not_say() {
        let vocab = vec!["Priya Raman".to_string(), "Copper Lantern".to_string()];
        assert_eq!(trim_expanded_terms("send it to priya", "Send it to Priya Raman.", &vocab), "Send it to Priya.");
        assert_eq!(trim_expanded_terms("ask priya raman", "Ask Priya Raman.", &vocab), "Ask Priya Raman.");
        assert_eq!(trim_expanded_terms("ask Priya Rahman", "Ask Priya Raman.", &vocab), "Ask Priya Raman.");
        assert_eq!(trim_expanded_terms("the copper lantern repo", "The Copper Lantern repo.", &vocab), "The Copper Lantern repo.");
    }

    #[test]
    fn tidy_strips_wrappers() {
        assert_eq!(tidy_output("<output>Hi there.</output>"), "Hi there.");
        assert_eq!(tidy_output("\"Hi there.\""), "Hi there.");
        assert_eq!(tidy_output("He said \"hi\" twice"), "He said \"hi\" twice");
        assert_eq!(tidy_output("<think>hmm</think>\nHello."), "Hello.");
    }
}
