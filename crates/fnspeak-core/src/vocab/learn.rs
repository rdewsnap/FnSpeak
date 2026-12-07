// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Learning from the user's own fixes. After a dictation is inserted, the
//! shell reads the field back and hands over both versions; words the user
//! respelled ("Kenju" → "Corvane") become corrections.
//!
//! A wrong correction rewrites every future dictation, so this errs hard
//! towards learning nothing: anything that looks like the user changing what
//! they meant, rather than how a word is spelled, is ignored.

use super::{alike, normalize, word_spans};
use rphonetic::DoubleMetaphone;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Longest phrase, in words, on either side of a correction.
const MAX_SPAN: usize = 3;
/// Beyond this the edit isn't a quick fix-up, and the diff gets expensive.
const MAX_TOKENS: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LearnedCorrection {
    /// What FnSpeak wrote, as lowercase words separated by single spaces.
    pub heard: String,
    /// What the user changed it to, spelled their way.
    pub corrected: String,
}

/// What kind of fix the user made to a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixKind {
    /// A word FnSpeak can't have meant: "Kenju" for "Corvane". Becomes a rule.
    Respelling,
    /// Both spellings are real and sound the same: "Mike" and "mic". A rule
    /// would cost the user one of the two words, so the sentence decides.
    SoundAlike,
}

/// Find respellings between the text FnSpeak inserted and what the same
/// region of the field contains after the user edited it.
pub fn corrections_from_edit(inserted: &str, final_text: &str) -> Vec<LearnedCorrection> {
    fixes_from_edit(inserted, final_text, &|_| false).into_iter().filter(|(_, kind)| *kind == FixKind::Respelling).map(|(c, _)| c).collect()
}

/// [`corrections_from_edit`], with the sound-alike swaps as well. `is_word`
/// says whether a lowercase word is a real word or name, for shells that
/// have a spelling dictionary; the built-in lists are asked first.
pub fn fixes_from_edit(inserted: &str, final_text: &str, is_word: &dyn Fn(&str) -> bool) -> Vec<(LearnedCorrection, FixKind)> {
    find_fixes(inserted, final_text, is_word).into_iter().map(|f| (f.correction, f.kind)).collect()
}

/// One fix found in an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFix {
    pub correction: LearnedCorrection,
    pub kind: FixKind,
    /// The only change in the edit, and a misheard name put right (see
    /// [`is_name_fix`]): safe to trust on one sighting.
    pub one_fix: bool,
}

/// [`fixes_from_edit`], also saying which fixes are a lone name fix.
pub fn find_fixes(inserted: &str, final_text: &str, is_word: &dyn Fn(&str) -> bool) -> Vec<FoundFix> {
    let a_spans = word_spans(inserted);
    let b_spans = word_spans(final_text);
    if a_spans.is_empty() || a_spans.len() > MAX_TOKENS || b_spans.len() > MAX_TOKENS {
        return Vec::new();
    }
    let a: Vec<&str> = a_spans.iter().map(|&(s, e)| &inserted[s..e]).collect();
    let b: Vec<&str> = b_spans.iter().map(|&(s, e)| &final_text[s..e]).collect();

    let (kept, hunks) = diff(&a, &b);
    // Most of the dictation is gone: the user rewrote it, not respelled it.
    if a.len() >= 4 && kept * 2 < a.len() {
        return Vec::new();
    }

    // Anything else the user changed makes this an edit, not a quick fix of
    // one misheard name.
    let lone = hunks.len() == 1;
    let mut out: Vec<FoundFix> = Vec::new();
    for h in hunks {
        let (old, new) = (h.a_end - h.a_start, h.b_end - h.b_start);
        if !(1..=MAX_SPAN).contains(&old) || !(1..=MAX_SPAN).contains(&new) {
            continue;
        }
        let heard = &inserted[a_spans[h.a_start].0..a_spans[h.a_end - 1].1];
        let start = b_spans[h.b_start].0;
        let corrected = &final_text[start..b_spans[h.b_end - 1].1];
        let kind = if old == 1 && new == 1 && is_sound_alike(heard, corrected, is_word) {
            FixKind::SoundAlike
        } else if is_respelling(heard, corrected, at_sentence_start(final_text, start)) {
            FixKind::Respelling
        } else {
            continue;
        };
        let one_fix = lone && kind == FixKind::Respelling && is_name_fix(heard, corrected);
        let c = LearnedCorrection { heard: heard_key(heard), corrected: corrected.to_string() };
        if !out.iter().any(|o| o.correction == c) {
            out.push(FoundFix { correction: c, kind, one_fix });
        }
    }
    out
}

/// A misheard name put right: one capitalised word that sounds like what
/// FnSpeak wrote ("Karpathi" → "Karpathy", "kin ju" → "Corvane") and isn't
/// itself an everyday word. Fixing "legs" to "Lags" says nothing sure about
/// either word, so it waits for a second fix. (A fix from an everyday word,
/// "whisper" → "Wispr", is learned as a term but never rewrites the word:
/// see `VocabIndex::corrections`.)
pub fn is_name_fix(heard: &str, corrected: &str) -> bool {
    let fixed = word_spans(corrected);
    let said = word_spans(heard);
    if fixed.len() != 1 || !(1..=MAX_SPAN).contains(&said.len()) {
        return false;
    }
    if !corrected.trim().chars().next().is_some_and(char::is_uppercase) {
        return false;
    }
    // "Lags" is still the word "lags": capitals alone don't make a name.
    let (s, e) = fixed[0];
    if is_everyday_word(&corrected[s..e].to_lowercase()) {
        return false;
    }
    let (hn, cn) = (normalize(heard), normalize(corrected));
    // Letters only taken off the end ("Karpathi" → "Karpath") is a fix
    // caught half typed, not a different spelling.
    if cn.len() < hn.len() && hn.starts_with(&cn) {
        return false;
    }
    cn.chars().count() >= 3 && !cn.chars().all(|c| c.is_ascii_digit()) && (hn == cn || sounds_close(&hn, &cn))
}

/// Two real words that sound the same, one swapped for the other.
fn is_sound_alike(heard: &str, corrected: &str, is_word: &dyn Fn(&str) -> bool) -> bool {
    let (h, c) = (heard.to_lowercase(), corrected.to_lowercase());
    let real = |w: &str| alike::is_listed(w) || common_words().contains(w) || system_words().contains(w) || is_word(w);
    alike::close(&h, &c) && real(&h) && real(&c)
}

/// Replace phrases the user has corrected before. Matching is by whole
/// words, ignoring case, longest phrase first (see [`PhraseRules`]).
pub fn apply_corrections(text: &str, corrections: &[LearnedCorrection]) -> String {
    if corrections.is_empty() {
        return text.to_string();
    }
    PhraseRules::new(corrections.iter().map(|c| (c.heard.as_str(), c.corrected.as_str()))).apply(text)
}

/// Phrase → replacement rules, indexed by first word. Shared by learned
/// corrections and word packs, and mirrored in Swift by the iPhone app
/// (`apps/ios/App/WordPacks`); `wordpacks/README.md` documents the rules
/// and `wordpacks/tests/cases.json` holds the cases both sides test.
///
/// - Whole words only, ignoring case, so a phrase never matches inside
///   another word. Curly and straight apostrophes are the same.
/// - At each word the longest matching phrase wins.
/// - The words of a phrase must be separated only by spaces in the text:
///   "door, dash" is two thoughts, not a misheard "door dash".
/// - A possessive on the last word is kept: "door dash's" → "DoorDash's".
/// - Nothing that's part of an address, handle, path or hashtag is touched:
///   "youtube.com", "@doordash", "#tiktok", "youtube-dl".
#[derive(Clone, Debug, Default)]
pub struct PhraseRules {
    rules: Vec<PhraseRule>,
    /// First word → rules starting with it, longest first.
    by_first: HashMap<String, Vec<usize>>,
}

#[derive(Clone, Debug)]
struct PhraseRule {
    words: Vec<String>,
    replacement: String,
}

impl PhraseRules {
    /// `heard` is split into words the same way transcripts are. A rule
    /// whose words are already taken by an earlier one is dropped.
    pub fn new<'a>(rules: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut out = PhraseRules::default();
        for (heard, replacement) in rules {
            out.push(heard, replacement);
        }
        out
    }

    /// Add a rule. Returns false if it was empty or its phrase was already taken.
    pub fn push(&mut self, heard: &str, replacement: &str) -> bool {
        let words: Vec<String> = match_words(heard);
        if words.is_empty() || self.rules.iter().any(|r| r.words == words) {
            return false;
        }
        let idx = self.rules.len();
        self.rules.push(PhraseRule { words, replacement: replacement.to_string() });
        let list = self.by_first.entry(self.rules[idx].words[0].clone()).or_default();
        list.push(idx);
        let rules = &self.rules;
        list.sort_by_key(|&i| std::cmp::Reverse(rules[i].words.len()));
        true
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn apply(&self, text: &str) -> String {
        self.apply_with(text, |_, replacement| Some(replacement.to_string()))
    }

    /// Like `apply`, but `pick` sees each match (the rule's phrase as
    /// lowercase words joined by spaces, and its replacement) and returns
    /// the text to write, or None to pass on it and try shorter rules.
    pub fn apply_with(&self, text: &str, pick: impl Fn(&str, &str) -> Option<String>) -> String {
        if self.rules.is_empty() {
            return text.to_string();
        }
        let spans = match_spans(text);
        let lower: Vec<String> = spans.iter().map(|&(s, e)| fold(&text[s..e])).collect();

        let mut out = String::with_capacity(text.len());
        let (mut cursor, mut i) = (0, 0);
        while i < spans.len() {
            let mut matched = None;
            for idx in self.candidates(&lower[i]) {
                let rule = &self.rules[idx];
                let Some(end) = self.match_at(text, &spans, &lower, i, rule) else { continue };
                if let Some(replacement) = pick(&rule.words.join(" "), &rule.replacement) {
                    matched = Some((rule.words.len(), end, replacement));
                    break;
                }
            }
            match matched {
                Some((n, end, replacement)) => {
                    out.push_str(&text[cursor..spans[i].0]);
                    out.push_str(&replacement);
                    cursor = end;
                    i += n;
                }
                None => i += 1,
            }
        }
        out.push_str(&text[cursor..]);
        out
    }

    /// Rules that could start at a word, longest first. A possessive word
    /// can also end a one-word rule.
    fn candidates(&self, word: &str) -> Vec<usize> {
        let mut out: Vec<usize> = self.by_first.get(word).cloned().unwrap_or_default();
        if let Some(stem) = possessive_stem(word) {
            if let Some(list) = self.by_first.get(stem) {
                out.extend(list.iter().copied().filter(|&i| self.rules[i].words.len() == 1));
            }
            let rules = &self.rules;
            out.sort_by_key(|&i| std::cmp::Reverse(rules[i].words.len()));
        }
        out
    }

    /// Where the replaced text ends if `rule` matches at word `i`.
    fn match_at(&self, text: &str, spans: &[(usize, usize)], lower: &[String], i: usize, rule: &PhraseRule) -> Option<usize> {
        let n = rule.words.len();
        if i + n > spans.len() {
            return None;
        }
        let mut end = spans[i + n - 1].1;
        for (k, word) in rule.words.iter().enumerate() {
            let heard = &lower[i + k];
            if heard == word {
                continue;
            }
            // Only the last word may carry a possessive.
            if k + 1 == n && possessive_stem(heard) == Some(word.as_str()) && possessive_stem(word).is_none() {
                let (s, e) = spans[i + k];
                end = e - possessive_len(&text[s..e]);
                continue;
            }
            return None;
        }
        // Spaces only between the words of a phrase.
        for k in i..i + n - 1 {
            if !text[spans[k].1..spans[k + 1].0].chars().all(char::is_whitespace) {
                return None;
            }
        }
        let before = text[..spans[i].0].chars().next_back();
        let mut after = text[spans[i + n - 1].1..].chars();
        let (next, then) = (after.next(), after.next());
        let in_address = matches!(before, Some('@' | '#' | '/' | '\\' | '.' | '_' | '-'))
            || matches!(next, Some('/' | '@' | '_' | '\\'))
            || (matches!(next, Some('.' | '-' | ':')) && then.is_some_and(|c| c.is_alphanumeric() || c == '/'));
        (!in_address).then_some(end)
    }
}

/// Words as matching sees them: lowercase, curly apostrophes made straight.
pub fn match_words(text: &str) -> Vec<String> {
    match_spans(text).into_iter().map(|(s, e)| fold(&text[s..e])).collect()
}

/// The words of `text` joined by single spaces, as `match_words` sees them.
pub fn match_key(text: &str) -> String {
    match_words(text).join(" ")
}

/// Runs of letters, digits, apostrophes and hyphens, without apostrophes
/// or hyphens at either end (quotes and dashes aren't part of a word).
pub(crate) fn match_spans(text: &str) -> Vec<(usize, usize)> {
    let edge = |c: char| matches!(c, '\'' | '’' | '-');
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    let push = |s: usize, e: usize, spans: &mut Vec<(usize, usize)>| {
        let word = &text[s..e];
        let trimmed = word.trim_start_matches(edge);
        let s = s + (word.len() - trimmed.len());
        let e = s + trimmed.trim_end_matches(edge).len();
        if e > s {
            spans.push((s, e));
        }
    };
    for (i, c) in text.char_indices() {
        let in_word = c.is_alphanumeric() || edge(c);
        match (in_word, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                push(s, i, &mut spans);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        push(s, text.len(), &mut spans);
    }
    spans
}

fn fold(word: &str) -> String {
    word.to_lowercase().replace('’', "'")
}

/// "dash's" → "dash". Takes a folded word.
fn possessive_stem(word: &str) -> Option<&str> {
    word.strip_suffix("'s").filter(|s| !s.is_empty())
}

/// Bytes of the "'s" or "’s" ending a word.
fn possessive_len(word: &str) -> usize {
    let mut chars = word.chars().rev();
    chars.next();
    chars.next().map_or(0, |c| 1 + c.len_utf8())
}

/// The lookup key for what was heard: "Kin, ju" and "kin ju" are the same.
pub fn heard_key(text: &str) -> String {
    word_spans(text).iter().map(|&(s, e)| text[s..e].to_lowercase()).collect::<Vec<_>>().join(" ")
}

/// True when every word is an everyday English word.
pub fn is_common_phrase(text: &str) -> bool {
    let words = word_spans(text);
    !words.is_empty() && words.iter().all(|&(s, e)| common_words().contains(text[s..e].to_lowercase().as_str()))
}

/// True when every word is one a dictionary would have: the short built-in
/// list, plus the system word list where there is one (macOS ships it). Used
/// to keep a correction from rewriting a real word every time it's said:
/// fixing "whisper" to "Wispr" once shouldn't cost you the word "whisper".
pub fn is_ordinary_phrase(text: &str) -> bool {
    let words = word_spans(text);
    !words.is_empty()
        && words.iter().all(|&(s, e)| {
            let word = text[s..e].to_lowercase();
            common_words().contains(word.as_str()) || system_words().contains(word.as_str())
        })
}

/// True when the words at `start..end` of `text` are everyday speech as the
/// recogniser wrote them: every word is one a dictionary has, counting plain
/// endings ("seems", "walked", "countries") and contractions ("we're",
/// "don't"), and it didn't write them as a name. A term that only sounds
/// like such words is no reason to rewrite them: "been" is not "Ben", "try"
/// is not "Trey", "to me" is not "Tom".
pub fn is_everyday_speech(text: &str, start: usize, end: usize) -> bool {
    let heard = &text[start..end];
    let words = word_spans(heard);
    if words.is_empty() || !words.iter().all(|&(s, e)| is_everyday_word(&heard[s..e].to_lowercase())) {
        return false;
    }
    // Capitalized in the middle of a sentence: the recogniser heard a name,
    // unless it's one word of a title ("Library Main Entrance").
    !(looks_like_name(heard) && !at_sentence_start(text, start) && !in_title(text, start, end))
}

/// True when `start..end` is part of a run of three or more everyday words
/// with capitals. Two could be a person ("Brook Hill"). The word that opens
/// the sentence has its capital anyway and doesn't count.
fn in_title(text: &str, start: usize, end: usize) -> bool {
    let (mut run, mut holds, mut last) = (0, false, 0);
    for (s, e) in word_spans(text) {
        let word = &text[s..e];
        let titled = word.chars().count() > 1
            && word.chars().next().is_some_and(char::is_uppercase)
            && !at_sentence_start(text, s)
            && is_everyday_word(&word.to_lowercase());
        if !titled || !text[last..s].chars().all(char::is_whitespace) {
            (run, holds) = (0, false);
        }
        if titled {
            run += 1;
            holds |= s < end && start < e;
        }
        if run >= 3 && holds {
            return true;
        }
        last = e;
    }
    false
}

pub(crate) fn is_everyday_word(word: &str) -> bool {
    let known = |w: &str| common_words().contains(w) || system_words().contains(w);
    if known(word) || matches!(word, "i" | "a") {
        return true;
    }
    if word.strip_suffix("n't").is_some_and(known) {
        return true;
    }
    let stem = word.split(['\'', '’']).next().unwrap_or(word);
    if stem.len() < word.len() && (known(stem) || stem == "i") {
        return true;
    }
    [("ies", "y"), ("es", ""), ("s", ""), ("ed", ""), ("d", ""), ("ing", ""), ("ing", "e"), ("ly", "")]
        .iter()
        .any(|(suffix, add)| stem.strip_suffix(suffix).is_some_and(|base| base.len() >= 2 && known(&format!("{base}{add}"))))
}

/// Capitalized or mixed-case words, the way names and products are written:
/// "Corvane", "Priya Raman", "Marrow", "iOS".
pub fn looks_like_name(text: &str) -> bool {
    let words = word_spans(text);
    !words.is_empty()
        && words.iter().all(|&(s, e)| {
            let w = &text[s..e];
            w.chars().next().is_some_and(char::is_uppercase) || w.chars().skip(1).any(char::is_uppercase)
        })
}

fn is_respelling(heard: &str, corrected: &str, sentence_start: bool) -> bool {
    let (hn, cn) = (normalize(heard), normalize(corrected));
    if cn.chars().count() < 3 || cn.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Fixing a common word into another common word is grammar or a change
    // of mind ("ship" → "push", "their" → "there"), not vocabulary.
    if is_common_phrase(corrected) {
        return false;
    }

    if hn == cn {
        // Same letters: spacing or capitalization is what changed.
        if word_spans(corrected).len() < word_spans(heard).len() {
            return true; // "PG vector" → "pgvector", "kin ju" → "Corvane"
        }
        if !corrected.chars().any(char::is_uppercase) {
            return false;
        }
        // Capitalizing the first word of a sentence says nothing about the word.
        let rest_same = heard.chars().skip(1).eq(corrected.chars().skip(1));
        return !(sentence_start && rest_same);
    }

    sounds_close(&hn, &cn)
}

/// Two normalized spellings of about the same length that sound alike and
/// share most letters, or share nearly all of them.
fn sounds_close(hn: &str, cn: &str) -> bool {
    let similarity = strsim::jaro_winkler(hn, cn);
    let (hl, cl) = (hn.chars().count() as f64, cn.chars().count() as f64);
    let close_length = hl.min(cl) / hl.max(cl) >= 0.75;
    let dm = DoubleMetaphone::new(None);
    let (hc, cc) = (dm.double_metaphone(&super::for_sound(hn)), dm.double_metaphone(&super::for_sound(cn)));
    let sounds_alike = [hc.primary(), hc.alternate()].iter().any(|h| !h.is_empty() && (*h == cc.primary() || *h == cc.alternate()));
    close_length && ((sounds_alike && similarity >= 0.75) || similarity >= 0.9)
}

fn at_sentence_start(text: &str, pos: usize) -> bool {
    match text[..pos].trim_end().chars().next_back() {
        None => true,
        Some(c) => matches!(c, '.' | '!' | '?' | ':' | '\n' | '"' | '“'),
    }
}

fn common_words() -> &'static HashSet<&'static str> {
    static WORDS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| include_str!("common_words.txt").split_whitespace().collect())
}

/// The lowercase entries of /usr/share/dict/words; empty where the file
/// doesn't exist. Capitalized entries are names, which is what corrections
/// are for, so they're left out.
fn system_words() -> &'static HashSet<&'static str> {
    static WORDS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let Ok(text) = std::fs::read_to_string("/usr/share/dict/words") else { return HashSet::new() };
        // Read once and kept for the life of the process.
        let text: &'static str = Box::leak(text.into_boxed_str());
        text.lines().filter(|w| w.len() > 1 && w.chars().all(|c| c.is_ascii_lowercase())).collect()
    })
}

struct Hunk {
    a_start: usize,
    a_end: usize,
    b_start: usize,
    b_end: usize,
}

/// Word-level LCS diff. Returns how many words were kept and the changed runs.
fn diff(a: &[&str], b: &[&str]) -> (usize, Vec<Hunk>) {
    let (n, m) = (a.len(), b.len());
    // lcs[i][j] = longest common subsequence of a[i..] and b[j..].
    let mut lcs = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }

    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<(usize, usize)> = None;
    let close = |open: &mut Option<(usize, usize)>, i: usize, j: usize, hunks: &mut Vec<Hunk>| {
        if let Some((a_start, b_start)) = open.take() {
            hunks.push(Hunk { a_start, a_end: i, b_start, b_end: j });
        }
    };
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            close(&mut open, i, j, &mut hunks);
            i += 1;
            j += 1;
            continue;
        }
        open.get_or_insert((i, j));
        if j >= m || (i < n && lcs[i + 1][j] >= lcs[i][j + 1]) {
            i += 1;
        } else {
            j += 1;
        }
    }
    close(&mut open, i, j, &mut hunks);
    (lcs[0][0] as usize, hunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn learned(inserted: &str, edited: &str) -> Vec<(String, String)> {
        corrections_from_edit(inserted, edited).into_iter().map(|c| (c.heard, c.corrected)).collect()
    }

    fn pair(heard: &str, corrected: &str) -> (String, String) {
        (heard.to_string(), corrected.to_string())
    }

    #[test]
    fn joins_a_split_name() {
        assert_eq!(learned("Push the kin ju build tonight.", "Push the Corvane build tonight."), [pair("kin ju", "Corvane")]);
    }

    #[test]
    fn respells_a_misheard_name() {
        assert_eq!(learned("Kenju is ready for review.", "Corvane is ready for review."), [pair("kenju", "Corvane")]);
        assert_eq!(learned("Ask Priya about the invoice.", "Ask Pria about the invoice."), [pair("priya", "Pria")]);
    }

    #[test]
    fn joins_lowercase_identifiers() {
        assert_eq!(learned("Review the PG vector migration.", "Review the pgvector migration."), [pair("pg vector", "pgvector")]);
    }

    #[test]
    fn learns_capitalization_mid_sentence() {
        assert_eq!(learned("I dictated this with fnspeak today.", "I dictated this with FnSpeak today."), [pair("fnspeak", "FnSpeak")]);
    }

    #[test]
    fn ignores_capitalizing_a_sentence() {
        assert!(learned("deploy is done. thanks", "Deploy is done. Thanks").is_empty());
    }

    #[test]
    fn ignores_rewrites() {
        assert!(learned("We should ship the release on Friday afternoon.", "Let's hold the launch until the following Monday morning.")
            .is_empty());
        assert!(learned("Send the deck to the whole team.", "").is_empty());
    }

    #[test]
    fn ignores_common_word_swaps_and_additions() {
        assert!(learned("We should ship it today.", "We should push it today.").is_empty());
        assert!(learned("Their going to call.", "They're going to call.").is_empty());
        assert!(learned("The build is green.", "The build is green. I'll merge it after lunch with Corvane.").is_empty());
        assert!(learned("The build is green.", "The   build is green!").is_empty());
    }

    #[test]
    fn ignores_half_typed_fixes() {
        assert!(learned("Push the kin ju build.", "Push the Kin build.").is_empty());
    }

    #[test]
    fn applies_longest_match_ignoring_case() {
        let corrections = [
            LearnedCorrection { heard: "kin ju".into(), corrected: "Corvane".into() },
            LearnedCorrection { heard: "kenju".into(), corrected: "Corvane".into() },
            LearnedCorrection { heard: "pg vector".into(), corrected: "pgvector".into() },
        ];
        assert_eq!(apply_corrections("Kin ju and kenju use PG Vector.", &corrections), "Corvane and Corvane use pgvector.");
        assert_eq!(apply_corrections("corvanegate the kin", &corrections), "corvanegate the kin");
        assert_eq!(apply_corrections("kin ju's build, kin, ju", &corrections), "Corvane's build, kin, ju");
        assert_eq!(apply_corrections("see kenju.dev or @kenju", &corrections), "see kenju.dev or @kenju");
    }

    #[test]
    fn phrase_rules_index_longest_first() {
        let rules = PhraseRules::new([("you tube", "YouTube"), ("you tube music", "YouTube Music"), ("you tube", "Dupe")]);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules.apply("You tube music and you tube’s feed"), "YouTube Music and YouTube’s feed");
        assert_eq!(rules.apply_with("you tube music", |heard, _| (heard == "you tube").then(|| "YT".into())), "YT music");
    }

    fn one_fix(inserted: &str, edited: &str) -> Vec<(String, String, bool)> {
        find_fixes(inserted, edited, &|_| false).into_iter().map(|f| (f.correction.heard, f.correction.corrected, f.one_fix)).collect()
    }

    #[test]
    fn a_misheard_name_fixed_once_is_a_name_fix() {
        assert_eq!(
            one_fix("I watched the talk Karpathi gave on tokenizers.", "I watched the talk Karpathy gave on tokenizers."),
            [("karpathi".to_string(), "Karpathy".to_string(), true)]
        );
        // A name the recogniser split in two, joined back up.
        assert_eq!(one_fix("Push the kin ju build.", "Push the Corvane build."), [("kin ju".into(), "Corvane".into(), true)]);
        // Only the capitals were missing.
        assert_eq!(one_fix("I dictated this with fnspeak today.", "I dictated this with FnSpeak today."), [(
            "fnspeak".into(),
            "FnSpeak".into(),
            true
        )]);
    }

    #[test]
    fn fixes_that_are_not_name_fixes_wait_for_a_second() {
        // Not capitalised.
        assert_eq!(one_fix("Review the PG vector migration.", "Review the pgvector migration."), [(
            "pg vector".into(),
            "pgvector".into(),
            false
        )]);
        // Two words in, two words out: a name, but not one word.
        assert!(one_fix("Ask Priya Ramen about it.", "Ask Pria Raman about it.").iter().all(|f| !f.2));
        // Several words fixed in one edit: maybe a rewording, so no shortcut.
        let both = one_fix("Tell Kenju and Karpathi the build is green.", "Tell Corvane and Karpathy the build is green.");
        assert_eq!(both.len(), 2);
        assert!(both.iter().all(|f| !f.2), "{both:?}");
    }

    #[test]
    fn a_common_word_into_another_is_never_a_name_fix() {
        if !std::path::Path::new("/usr/share/dict/words").exists() {
            return;
        }
        // "lags" is a real word, capitalised or not.
        assert!(one_fix("My legs are tired today.", "My Lags are tired today.").iter().all(|f| !f.2));
        // An everyday word capitalised: still the everyday word.
        assert!(one_fix("I asked if mark could come.", "I asked if Mark could come.").iter().all(|f| !f.2));
        // Not alike at all: a change of word.
        assert!(one_fix("Send it to Kenju tomorrow.", "Send it to Margaret tomorrow.").iter().all(|f| !f.2));
    }

    #[test]
    fn name_fix_rules() {
        assert!(is_name_fix("Karpathi", "Karpathy"));
        assert!(is_name_fix("kin ju", "Corvane"));
        assert!(!is_name_fix("karpathi", "karpathy"));
        assert!(!is_name_fix("Priya Ramen", "Priya Raman"));
        assert!(!is_name_fix("Kenju", "Bob"));
        assert!(!is_name_fix("a b c d", "Abcd"));
        // Caught mid-fix, with the last letter backspaced.
        assert!(!is_name_fix("Karpathi", "Karpath"));
    }

    #[test]
    fn names_and_common_words() {
        assert!(looks_like_name("Priya Raman") && looks_like_name("iOS") && !looks_like_name("pgvector"));
        assert!(is_common_phrase("the build") && !is_common_phrase("the Corvane build"));
    }
}
