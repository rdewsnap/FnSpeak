// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The rule stage for app knowledge: spoken commands and symbols become
//! what the app expects, by fixed rules, so it works with the cleanup model
//! off and nothing can be made up.
//!
//! Position decides, not the word. "slash" is a command only as the first
//! word of a dictation and only before a command the app has; "dash" is a
//! flag only inside a command line or before a single letter; "at" is a
//! mention only where a sentence opens with a name. Everything else is left
//! as the words that were said, for the cleanup model to judge.
//!
//! Three shapes take over the whole dictation and are then kept from the
//! cleanup model: a slash command, a command line (a known tool and
//! subcommand first), and a spreadsheet formula. Otherwise the rules below
//! are tried word by word.

use super::{Position, Profile, Symbol};
use crate::context::DictationContext;
use crate::vocab::learn::{is_common_phrase, looks_like_name};
use std::ops::Range;

mod spoken_code;
use spoken_code::spoken_code;

/// Rules a `[[symbol]]` entry can name.
pub const SYMBOL_RULES: &[&str] =
    &["long_flag", "short_flag", "command_line", "join", "mention", "prefix", "tag", "channel", "number", "hex", "wrap"];
/// Rules a family switches on in `rules`.
pub const PLAIN_RULES: &[&str] =
    &["command_line", "files", "domain", "email", "cell", "formula", "units", "issue_key", "naming", "spoken_code"];

/// The text after the rules, and what they wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub text: String,
    /// Byte ranges of `text` the rules produced.
    pub protected: Vec<Range<usize>>,
    /// The whole dictation is a command: no cleanup model, no sentence
    /// punctuation.
    pub verbatim: bool,
}

/// Words that mark prose. A command line has none of them, and none of
/// them can be a flag, a tag or a name.
const STOP: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "is", "are", "was", "were", "be", "been", "it", "its", "i", "we", "you", "he",
    "she", "they", "me", "my", "our", "your", "their", "should", "can", "could", "will", "would", "do", "does", "did", "and", "but", "or",
    "because", "so", "of", "for", "with", "about", "when", "if", "then", "there", "here", "not", "just", "also", "very", "really",
    "please", "to", "in", "on", "at", "from", "by", "as", "what", "which", "who", "how", "why", "some", "any", "no", "every", "each",
    "have", "has", "had",
];

/// Before "hashtag" or "underscore" these make it the thing itself, not a
/// symbol to type: "the hashtag", "an underscore".
const DETERMINERS: &[&str] = &[
    "a", "an", "the", "this", "that", "which", "what", "any", "no", "every", "each", "one", "another", "single", "double", "leading",
    "trailing",
];

const CALENDAR: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "christmas",
    "easter",
    "thanksgiving",
];

const NUMBERS: &[&str] = &[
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
];

#[derive(Clone, Debug)]
struct Tok {
    lead: String,
    word: String,
    trail: String,
}

impl Tok {
    fn low(&self) -> String {
        self.word.to_lowercase()
    }

    fn raw(&self) -> String {
        format!("{}{}{}", self.lead, self.word, self.trail)
    }

    fn ends_sentence(&self) -> bool {
        self.trail.contains(['.', '!', '?'])
    }

    fn is_alphabetic(&self) -> bool {
        !self.word.is_empty() && self.word.chars().all(char::is_alphabetic)
    }

    fn is_alphanumeric(&self) -> bool {
        !self.word.is_empty() && self.word.chars().all(char::is_alphanumeric)
    }

    fn is_stop(&self) -> bool {
        STOP.contains(&self.low().as_str())
    }
}

fn tokenize(text: &str) -> Vec<Tok> {
    let is_lead = |c: char| matches!(c, '(' | '[' | '"' | '“' | '‘');
    let is_trail = |c: char| matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | ')' | ']' | '"' | '”' | '…');
    text.split_whitespace()
        .map(|raw| {
            let start = raw.find(|c| !is_lead(c)).unwrap_or(raw.len());
            let end = start + raw[start..].trim_end_matches(is_trail).len();
            if end == start {
                return Tok { lead: String::new(), word: raw.to_string(), trail: String::new() };
            }
            Tok { lead: raw[..start].to_string(), word: raw[start..end].to_string(), trail: raw[end..].to_string() }
        })
        .collect()
}

/// `words` are said at `i`, with no punctuation breaking them up.
fn said(toks: &[Tok], i: usize, words: &[String]) -> bool {
    !words.is_empty()
        && i + words.len() <= toks.len()
        && words.iter().enumerate().all(|(k, w)| toks[i + k].low() == *w && (k + 1 == words.len() || toks[i + k].trail.is_empty()))
}

/// The first spoken form in `forms` said at `i`, and how many words it is.
fn said_any<'a>(toks: &[Tok], i: usize, forms: &'a [(Vec<String>, &'a Symbol)]) -> Option<(usize, &'a Symbol)> {
    forms.iter().find(|(words, _)| said(toks, i, words)).map(|(words, symbol)| (words.len(), *symbol))
}

/// Digits as they are, a spoken number up to twenty as digits.
fn number(tok: &Tok) -> Option<String> {
    if !tok.word.is_empty() && tok.word.chars().all(|c| c.is_ascii_digit()) {
        return Some(tok.word.clone());
    }
    NUMBERS.iter().position(|n| *n == tok.low()).map(|n| n.to_string())
}

fn strip_sentence_end(text: &str) -> &str {
    text.trim_end().trim_end_matches(['.', '!', '?', ',', ';'])
}

fn whole(text: String) -> Applied {
    // One range covering the whole text.
    let protected = std::iter::once(0..text.len()).collect();
    Applied { text, protected, verbatim: true }
}

/// Apply the profile's rules to a transcript that's been through the
/// rule-based filter.
pub fn apply(text: &str, profile: &Profile, ctx: &DictationContext) -> Applied {
    let untouched = || Applied { text: text.to_string(), protected: Vec::new(), verbatim: false };
    let toks = tokenize(text);
    if toks.is_empty() || profile.ids.is_empty() {
        return untouched();
    }
    if let Some(command) = slash_command(&toks, profile, ctx)
        .or_else(|| command_line(&toks, profile))
        .or_else(|| formula(&toks, profile))
        .or_else(|| spoken_code(&toks, profile))
    {
        return whole(command);
    }
    // Nothing but a path: the path alone, without a full stop.
    if let Some((_, path)) = spoken_path(&toks, 0).filter(|(used, _)| profile.has("files") && *used == toks.len()) {
        return whole(path);
    }
    // Nothing but a naming style and its words: the identifier alone.
    if let Some((_, name)) = naming(&toks, 0, profile).filter(|(used, _)| *used == toks.len()) {
        return whole(name);
    }
    inline(&toks, profile).unwrap_or_else(untouched)
}

fn position_ok(position: Position, ctx: &DictationContext) -> bool {
    let before = ctx.text_before.as_str();
    match position {
        Position::Dictation => true,
        Position::Field => before.trim().is_empty(),
        Position::Line => before.trim().is_empty() || before.trim_end_matches([' ', '\t']).ends_with('\n'),
    }
}

/// "Slash goal clear." → "/goal clear". Only as the first words, only where
/// the family says a command can start, and only for a command the app has
/// (or any word, where the family allows that).
fn slash_command(toks: &[Tok], p: &Profile, ctx: &DictationContext) -> Option<String> {
    if p.slash.is_empty() && p.slash_any.is_none() {
        return None;
    }
    // What follows a command, with any path in it written as one.
    let args = |from: usize| {
        if p.has("files") {
            with_paths(&toks[from..])
        } else {
            toks[from..].iter().map(Tok::raw).collect::<Vec<_>>().join(" ")
        }
    };
    let finish = |command: &str, from: usize| strip_sentence_end(&format!("{command} {}", args(from))).to_string();
    // "slash tmp slash logs" is a path, not the command "/tmp". A command
    // the app has comes first: "slash review slash tmp slash logs".
    let path = p.has("files") && spoken_path(toks, 0).is_some();

    // The speech model sometimes writes the slash itself.
    let first = toks[0].word.as_str();
    if let Some(name) = first.strip_prefix('/').filter(|n| n.chars().next().is_some_and(char::is_alphabetic)) {
        let known = p.slash.iter().find(|c| c.write[1..].eq_ignore_ascii_case(name) && position_ok(c.position, ctx));
        return match (known, p.slash_any) {
            (Some(c), _) => Some(finish(&c.write, 1)),
            // A written path ("/Users/Sam/Projects", "/Applications") is
            // left as written.
            (None, _) if path || name.contains('/') || written_folder(name) => None,
            (None, Some(position)) if position_ok(position, ctx) => Some(finish(&first.to_lowercase(), 1)),
            _ => None,
        };
    }

    let start = match toks[0].low().as_str() {
        "slash" => 1,
        "forward" if toks.get(1).is_some_and(|t| t.low() == "slash") => 2,
        _ => return None,
    };
    let rest = &toks[start..];
    let known = p
        .slash
        .iter()
        .find(|c| position_ok(c.position, ctx) && c.words.len() <= rest.len() && c.words.iter().zip(rest).all(|(w, t)| t.low() == *w));
    if let Some(c) = known {
        return Some(finish(&c.write, start + c.words.len()));
    }
    if path {
        return None;
    }
    let position = p.slash_any?;
    let name = rest.first()?;
    // Unknown commands are one word, and the whole thing is short: a
    // sentence that happens to open with "slash" is left alone.
    if !position_ok(position, ctx) || !name.is_alphanumeric() || name.is_stop() || toks.len() > 8 {
        return None;
    }
    Some(finish(&format!("/{}", name.low()), start + 1))
}

/// Top folders of a Mac disk, as a written "/Applications" names them.
const MAC_FOLDERS: &[&str] = &[
    "Applications",
    "Users",
    "Library",
    "System",
    "Volumes",
    "Developer",
    "Network",
    "opt",
    "usr",
    "etc",
    "tmp",
    "var",
    "private",
    "bin",
    "sbin",
];

/// A folder the speech model wrote after a slash, not a command: a top
/// folder of the disk as written, or a name with a capital inside ("MyApp").
fn written_folder(name: &str) -> bool {
    MAC_FOLDERS.contains(&name) || name.chars().skip(1).any(char::is_uppercase)
}

/// Top folders of a Mac or Linux disk that a path said without its first
/// "slash" still starts from: the speech model often drops that one. Not
/// ones that are also words people say about code ("var", "bin").
const ROOT_FOLDERS: &[&str] = &["tmp", "etc", "usr", "opt", "sbin", "mnt", "volumes"];

/// "slash tmp slash logs" → "/tmp/logs": path parts joined by "slash", at
/// least two of them. Starts from a "slash", a part the speech model wrote
/// with its slash ("/tmp"), or a top folder of the disk ("tmp slash logs").
/// A relative pair ("src slash main"), numbers ("12 slash 11") and
/// anything run on from a link or a number are left alone. Returns the
/// words used.
fn spoken_path(toks: &[Tok], i: usize) -> Option<(usize, String)> {
    // A run starts a phrase: not straight after a number, a link or a file
    // name it would hang off ("example.com slash api").
    if let Some(prev) = i.checked_sub(1).map(|k| &toks[k]) {
        if prev.trail.is_empty() && !prev.is_alphabetic() {
            return None;
        }
    }
    let slash_at = |j: usize| match toks.get(j).map(Tok::low).as_deref() {
        Some("slash") => 1,
        Some("forward") if toks[j].trail.is_empty() && toks.get(j + 1).is_some_and(|t| t.low() == "slash") => 2,
        _ => 0,
    };
    let shaped = |w: &str| {
        w.chars().next().is_some_and(char::is_alphanumeric) && w.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    let said_slash = slash_at(i);
    let written = toks
        .get(i)
        .and_then(|t| t.word.strip_prefix('/'))
        .filter(|rest| toks[i].lead.is_empty() && !rest.ends_with('/') && rest.split('/').all(&shaped));
    // After a spoken or written first slash a part may be a number
    // ("/tmp/2026"); without one, numbers are dates ("12 slash 11").
    let rooted = written.is_some() || said_slash > 0;
    let part = |j: usize| {
        toks.get(j).filter(|t| {
            t.lead.is_empty()
                && shaped(&t.word)
                && (rooted || t.word.chars().any(char::is_alphabetic))
                && !t.is_stop()
                && t.low() != "slash"
        })
    };
    let mut parts: Vec<String> = Vec::new();
    let mut j = i;
    if let Some(rest) = written {
        parts.push(rest.to_string());
    } else {
        if said_slash > 0 && !toks[i + said_slash - 1].trail.is_empty() {
            return None;
        }
        j += said_slash;
        let first = part(j)?;
        // A capital Whisper gave a top folder for starting the sentence goes.
        let low = first.low();
        let only_first = first.word.chars().skip(1).all(|c| !c.is_uppercase());
        parts.push(if ROOT_FOLDERS.contains(&low.as_str()) && only_first { low } else { first.word.clone() });
    }
    if !rooted && !ROOT_FOLDERS.contains(&parts[0].as_str()) {
        return None;
    }
    loop {
        if !toks[j].trail.is_empty() {
            break;
        }
        let n = slash_at(j + 1);
        if n == 0 || !toks[j + n].trail.is_empty() {
            break;
        }
        // Without a spoken first slash, only plain lower-case folder names.
        let Some(next) = part(j + 1 + n).filter(|t| rooted || !t.word.chars().any(char::is_uppercase)) else { break };
        parts.push(next.word.clone());
        j += 1 + n;
    }
    (parts.len() >= 2).then(|| (j + 1 - i, format!("/{}", parts.join("/"))))
}

/// `toks` as text, with each spoken path written as one.
fn with_paths(toks: &[Tok]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if let Some((used, path)) = spoken_path(toks, i) {
            out.push(format!("{}{path}{}", toks[i].lead, toks[i + used - 1].trail));
            i += used;
        } else {
            out.push(toks[i].raw());
            i += 1;
        }
    }
    out.join(" ")
}

/// "--no-verify" from "dash dash no verify", "--save-dev" from "dash dash
/// save dash dev", "--force" from "dash dash force". Returns the words used.
fn long_flag(toks: &[Tok], i: usize, p: &Profile) -> Option<(usize, String)> {
    let forms = p.spoken("long_flag");
    let (n, symbol) = said_any(toks, i, &forms)?;
    if toks[i + n - 1].trail.is_empty() {
        // A listed flag first: "no verify" starts with a word that would
        // otherwise read as prose.
        if let Some((words, flag)) = p.flags.iter().find(|(words, _)| said(toks, i + n, words)) {
            return Some((n + words.len(), flag.clone()));
        }
        let first = toks.get(i + n).filter(|t| t.is_alphanumeric() && !t.is_stop())?;
        let mut flag = format!("{}{}", symbol.write, first.low());
        let mut used = n + 1;
        // "save dash dev": a dash and a whole word carry the flag on. A dash
        // and a letter or two is the next flag.
        let short = p.spoken("short_flag");
        while toks[i + used - 1].trail.is_empty() {
            if said_any(toks, i + used, &forms).is_some() {
                break;
            }
            let Some((m, _)) = said_any(toks, i + used, &short) else { break };
            let Some(next) = toks.get(i + used + m).filter(|t| t.is_alphabetic() && t.word.chars().count() > 2 && !t.is_stop()) else {
                break;
            };
            flag.push('-');
            flag.push_str(&next.low());
            used += m + 1;
        }
        return Some((used, flag));
    }
    None
}

/// "-m", "--force": a flag the speech model already wrote as one.
fn written_flag(tok: &Tok) -> bool {
    let name = tok.word.trim_start_matches('-');
    tok.word.starts_with('-') && tok.word.len() - name.len() <= 2 && name.chars().next().is_some_and(char::is_alphabetic)
}

#[derive(Clone, Copy)]
enum Naming {
    Camel,
    Pascal,
    Snake,
    Kebab,
    Constant,
}

/// Spoken naming styles, longest first so "screaming snake case" isn't
/// read as "screaming" and then "snake case".
const NAMING: &[(&[&str], Naming)] = &[
    (&["screaming", "snake", "case"], Naming::Constant),
    (&["camel", "case"], Naming::Camel),
    (&["pascal", "case"], Naming::Pascal),
    (&["snake", "case"], Naming::Snake),
    (&["kebab", "case"], Naming::Kebab),
    (&["constant", "case"], Naming::Constant),
];

/// A naming style said at `i`, as words ("camel case") or as Whisper often
/// writes it, one word ("CamelCase", "snake_case"). A comma may follow it.
/// Returns how many tokens it takes.
fn naming_style(toks: &[Tok], i: usize) -> Option<(usize, Naming)> {
    let ends_ok = |t: &Tok| t.trail.is_empty() || t.trail == ",";
    let first = toks.get(i).filter(|t| t.lead.is_empty())?;
    let squashed: String = first.low().chars().filter(|c| !matches!(c, '_' | '-')).collect();
    let one_word = match squashed.as_str() {
        "camelcase" => Some(Naming::Camel),
        "pascalcase" => Some(Naming::Pascal),
        "snakecase" => Some(Naming::Snake),
        "kebabcase" => Some(Naming::Kebab),
        "constantcase" | "screamingsnakecase" => Some(Naming::Constant),
        _ => None,
    };
    if let Some(style) = one_word.filter(|_| ends_ok(first)) {
        return Some((1, style));
    }
    NAMING
        .iter()
        .find(|(words, _)| {
            words.iter().enumerate().all(|(k, w)| {
                toks.get(i + k).is_some_and(|t| t.low() == *w && if k + 1 == words.len() { ends_ok(t) } else { t.trail.is_empty() })
            })
        })
        .map(|(words, style)| (words.len(), *style))
}

/// Most words a naming style takes after it.
const NAMING_WORDS: usize = 6;

/// "camel case user profile id" → "userProfileId". The style, then up to six
/// words, ending before a stop word or a spoken symbol and at the first word
/// with punctuation after it. "dot" and a file extension right after carry
/// on as the file's ending: "snake case parse config dot py" →
/// "parse_config.py". Returns the words used, style included.
fn naming(toks: &[Tok], i: usize, p: &Profile) -> Option<(usize, String)> {
    if !p.has("naming") {
        return None;
    }
    let (style_len, style) = naming_style(toks, i)?;
    let symbols: Vec<_> = ["long_flag", "short_flag", "join", "wrap"].iter().flat_map(|rule| p.spoken(rule)).collect();
    let start = i + style_len;
    let mut words: Vec<String> = Vec::new();
    let mut j = start;
    while words.len() < NAMING_WORDS {
        let Some(t) = toks.get(j) else { break };
        // Whisper hears "user" as "use your".
        if t.low() == "use" && t.trail.is_empty() && toks.get(j + 1).is_some_and(|n| n.low() == "your" && n.lead.is_empty()) {
            words.push("user".into());
            j += 2;
            if !toks[j - 1].trail.is_empty() {
                break;
            }
            continue;
        }
        if !t.lead.is_empty() || !t.is_alphanumeric() || t.is_stop() || t.low() == "dot" || said_any(toks, j, &symbols).is_some() {
            break;
        }
        words.push(t.low());
        j += 1;
        if !t.trail.is_empty() {
            break;
        }
    }
    if words.is_empty() {
        return None;
    }
    let capitalized = |w: &str| {
        let mut chars = w.chars();
        chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
    };
    let mut name = match style {
        Naming::Camel => words[..1].iter().cloned().chain(words[1..].iter().map(|w| capitalized(w))).collect::<String>(),
        Naming::Pascal => words.iter().map(|w| capitalized(w)).collect(),
        Naming::Snake => words.join("_"),
        Naming::Kebab => words.join("-"),
        Naming::Constant => words.join("_").to_uppercase(),
    };
    let ext = toks.get(j + 1).filter(|t| {
        toks[j - 1].trail.is_empty()
            && toks[j].low() == "dot"
            && toks[j].trail.is_empty()
            && t.lead.is_empty()
            && p.has("files")
            && p.extensions.contains(&t.low())
    });
    if let Some(ext) = ext {
        name.push('.');
        name.push_str(&ext.low());
        j += 2;
    }
    Some((j - i, name))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Tool,
    Flag,
    Arg,
    Operator,
}

/// A dictation that opens with a tool and one of its subcommands is typed
/// as a command line: "Git rebase dash i." → "git rebase -i".
fn command_line(toks: &[Tok], p: &Profile) -> Option<String> {
    if !p.has("command_line") {
        return None;
    }
    let subcommands = p.tools.get(&toks[0].low())?;
    let (long, short, symbols) = (p.spoken("long_flag"), p.spoken("short_flag"), p.spoken("command_line"));
    let symbol_at =
        |i: usize| said_any(toks, i, &long).or_else(|| said_any(toks, i, &short)).or_else(|| said_any(toks, i, &symbols)).map(|(n, _)| n);
    // "dash m" or "dash dash message": what follows is free text.
    let quoted_at = |i: usize| -> bool {
        let short_one = said_any(toks, i, &short).and_then(|(n, s)| toks.get(i + n).map(|t| format!("{}{}", s.write, t.word)));
        let long_one = long_flag(toks, i, p).map(|(_, flag)| flag);
        short_one.into_iter().chain(long_one).any(|flag| p.quote_after.contains(&flag))
    };

    // Prose has prose words in it; a command line doesn't.
    let mut has_symbol = false;
    let mut i = 1;
    while i < toks.len() {
        if quoted_at(i) || p.quote_after.contains(&toks[i].word) {
            has_symbol = true;
            break;
        }
        if let Some((used, _)) = naming(toks, i, p) {
            has_symbol = true;
            i += used;
            continue;
        }
        // A whole flag at once: "force with lease" has a prose word in it.
        if let Some((used, _)) = long_flag(toks, i, p) {
            has_symbol = true;
            i += used;
            continue;
        }
        // The speech model sometimes writes the flag itself.
        if written_flag(&toks[i]) {
            has_symbol = true;
            i += 1;
            continue;
        }
        if let Some(n) = symbol_at(i) {
            has_symbol = true;
            i += n + 1;
            continue;
        }
        if toks[i].is_stop() {
            return None;
        }
        i += 1;
    }
    let subcommand = toks.get(1).is_some_and(|t| subcommands.contains(&t.low()));
    let is_command =
        if subcommands.is_empty() { has_symbol } else { (subcommand && (has_symbol || toks.len() <= 5)) || symbol_at(1).is_some() };
    if !is_command {
        return None;
    }

    let mut parts: Vec<(String, Part)> = Vec::new();
    let mut glue = false;
    let mut i = 0;
    while i < toks.len() {
        if i == 0 || (i == 1 && subcommand) {
            parts.push((toks[i].low(), Part::Tool));
            i += 1;
            continue;
        }
        if let Some((used, name)) = naming(toks, i, p) {
            match parts.last_mut().filter(|_| glue) {
                Some((last, _)) => last.push_str(&name),
                None => parts.push((name, Part::Arg)),
            }
            glue = false;
            i += used;
            continue;
        }
        let mut flag = None;
        if let Some((used, text)) = long_flag(toks, i, p) {
            flag = Some((used, text));
        } else if written_flag(&toks[i]) {
            flag = Some((1, toks[i].word.clone()));
        } else if let Some((n, symbol)) = said_any(toks, i, &short) {
            if let Some(next) = toks.get(i + n).filter(|t| t.is_alphanumeric()) {
                // After a plain argument, a dash and a whole word is a
                // hyphen in a name: "feature dash login".
                let in_name = !glue && parts.last().is_some_and(|(_, kind)| *kind == Part::Arg) && next.word.chars().count() > 2;
                if in_name {
                    let last = &mut parts.last_mut().expect("checked above").0;
                    last.push_str(&symbol.write);
                    last.push_str(&next.word);
                    i += n + 1;
                    continue;
                }
                flag = Some((n + 1, format!("{}{}", symbol.write, next.word)));
            }
        }
        if let Some((used, text)) = flag {
            let quote = p.quote_after.contains(&text);
            parts.push((text, Part::Flag));
            glue = false;
            i += used;
            if quote {
                let rest = toks[i..].iter().map(Tok::raw).collect::<Vec<_>>().join(" ");
                let rest = strip_sentence_end(&rest);
                if !rest.is_empty() {
                    parts.push((format!("\"{}\"", rest.replace('"', "")), Part::Arg));
                }
                break;
            }
            continue;
        }
        if let Some((n, symbol)) = said_any(toks, i, &symbols) {
            match symbol.glue.as_str() {
                "spaced" => {
                    parts.push((symbol.write.clone(), Part::Operator));
                    glue = false;
                }
                "none" => {
                    parts.push((symbol.write.clone(), Part::Arg));
                    glue = false;
                }
                _ => {
                    match parts.last_mut().filter(|(_, kind)| *kind == Part::Arg) {
                        Some((last, _)) => last.push_str(&symbol.write),
                        None => parts.push((symbol.write.clone(), Part::Arg)),
                    }
                    glue = true;
                }
            }
            i += n;
            continue;
        }
        match parts.last_mut().filter(|_| glue) {
            Some((last, _)) => last.push_str(&toks[i].word),
            None => parts.push((toks[i].word.clone(), Part::Arg)),
        }
        glue = false;
        i += 1;
    }
    Some(parts.into_iter().map(|(text, _)| text).collect::<Vec<_>>().join(" "))
}

/// "B2", or "b" and "two": a cell reference. Returns the words used.
fn cell_ref(toks: &[Tok], i: usize) -> Option<(usize, String)> {
    let tok = toks.get(i)?;
    let letters = tok.word.chars().take_while(char::is_ascii_alphabetic).count();
    let digits = &tok.word[letters..];
    if (1..=2).contains(&letters) && !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        return Some((1, tok.word.to_uppercase()));
    }
    if (1..=2).contains(&letters) && digits.is_empty() && tok.trail.is_empty() {
        let row = number(toks.get(i + 1)?)?;
        return Some((2, format!("{}{row}", tok.word.to_uppercase())));
    }
    None
}

/// A reference, or two joined by "through", "to" or "colon".
fn cell_range(toks: &[Tok], i: usize) -> Option<(usize, String)> {
    let (used, from) = cell_ref(toks, i)?;
    let joiner = toks
        .get(i + used)
        .is_some_and(|t| toks[i + used - 1].trail.is_empty() && matches!(t.low().as_str(), "through" | "thru" | "to" | "colon"));
    if joiner {
        if let Some((more, to)) = cell_ref(toks, i + used + 1) {
            return Some((used + 1 + more, format!("{from}:{to}")));
        }
    }
    Some((used, from))
}

/// "Equals sum of B2 through B10" → "=SUM(B2:B10)". Only when every word
/// after the function is a reference, a number or a joining word.
fn formula(toks: &[Tok], p: &Profile) -> Option<String> {
    if !p.has("formula") || toks.len() < 3 || !matches!(toks[0].low().as_str(), "equals" | "equal") {
        return None;
    }
    let function = toks[1].word.to_uppercase();
    if !p.functions.contains(&function) {
        return None;
    }
    let mut args: Vec<String> = Vec::new();
    let mut i = 2;
    while i < toks.len() {
        if matches!(toks[i].low().as_str(), "of" | "and" | "comma") {
            i += 1;
        } else if let Some((used, range)) = cell_range(toks, i) {
            args.push(range);
            i += used;
        } else {
            args.push(number(&toks[i])?);
            i += 1;
        }
    }
    (!args.is_empty()).then(|| format!("={function}({})", args.join(",")))
}

struct Out {
    pieces: Vec<(String, bool)>,
    changed: bool,
}

impl Out {
    fn word(&mut self, tok: &Tok) {
        self.pieces.push((tok.raw(), false));
    }

    /// Something a rule wrote, with the punctuation that followed it.
    fn wrote(&mut self, text: String, lead: &Tok, trail: &Tok) {
        self.pieces.push((format!("{}{text}{}", lead.lead, trail.trail), true));
        self.changed = true;
    }
}

/// The word-by-word rules. `None` when none of them fired.
fn inline(toks: &[Tok], p: &Profile) -> Option<Applied> {
    let forms = |rule: &str| p.spoken(rule);
    let (short, join, mention, prefix, tag, channel, numbered, hex, wrap) = (
        forms("short_flag"),
        forms("join"),
        forms("mention"),
        forms("prefix"),
        forms("tag"),
        forms("channel"),
        forms("number"),
        forms("hex"),
        forms("wrap"),
    );
    let dot = |i: usize| toks.get(i).is_some_and(|t| t.low() == "dot" && t.trail.is_empty());
    let sentence_start = |i: usize| i == 0 || toks[i - 1].ends_sentence();
    let prev_low = |i: usize| if i == 0 { String::new() } else { toks[i - 1].low() };

    // "example dot com", "main dot rs", "api dot example dot co dot uk":
    // labels joined by "dot", ending in one from `endings`.
    let dotted = |i: usize, endings: &dyn Fn(&str) -> bool| -> Option<(usize, String)> {
        let first = toks.get(i).filter(|t| {
            t.trail.is_empty()
                && !t.is_stop()
                && !t.word.is_empty()
                && t.word.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        })?;
        let mut labels = vec![first.word.clone()];
        let mut best = None;
        let mut j = i + 1;
        while dot(j) {
            let Some(label) = toks.get(j + 1).filter(|t| t.is_alphanumeric()) else { break };
            labels.push(label.word.clone());
            j += 2;
            if endings(&label.low()) {
                best = Some((j - i, labels.len()));
            }
            if !label.trail.is_empty() {
                break;
            }
        }
        let (used, count) = best?;
        // A capital that's only there because the sentence started.
        if sentence_start(i) && first.word.chars().skip(1).all(char::is_lowercase) {
            labels[0] = first.low();
        }
        let tail: Vec<String> = labels[1..count].iter().map(|l| l.to_lowercase()).collect();
        Some((used, format!("{}.{}", labels[0], tail.join("."))))
    };
    let is_tld = |label: &str| p.tlds.contains(label);
    let is_ending = |label: &str| (p.has("domain") && p.tlds.contains(label)) || (p.has("files") && p.extensions.contains(label));

    let mut out = Out { pieces: Vec::new(), changed: false };
    let mut i = 0;
    while i < toks.len() {
        let tok = &toks[i];
        let low = tok.low();

        // "sam at example dot com", where an address is expected.
        if p.has("email") && tok.trail.is_empty() && toks.get(i + 1).is_some_and(|t| t.low() == "at" && t.trail.is_empty()) {
            let expected = i == 0
                || toks[i - 1].trail.ends_with(':')
                || matches!(prev_low(i).as_str(), "at" | "to" | "is" | "email" | "address" | "cc" | "bcc" | "from" | "contact");
            let name_ok =
                !tok.word.is_empty() && !tok.is_stop() && tok.word.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'));
            // The speech model often joins the domain itself: "sam at example.com".
            let joined = toks.get(i + 2).filter(|t| {
                let mut labels = t.word.rsplit('.');
                let tld = labels.next().unwrap_or_default().to_lowercase();
                t.word.contains('.') && is_tld(&tld) && labels.all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'))
            });
            if let Some(domain) = joined.filter(|_| expected && name_ok) {
                out.wrote(format!("{low}@{}", domain.word.to_lowercase()), tok, domain);
                i += 3;
                continue;
            }
            if let Some((used, domain)) = dotted(i + 2, &is_tld).filter(|_| expected && name_ok) {
                out.wrote(format!("{low}@{}", domain.to_lowercase()), tok, &toks[i + 1 + used]);
                i += 2 + used;
                continue;
            }
        }

        // "slash tmp slash logs" → "/tmp/logs"
        if p.has("files") {
            if let Some((used, path)) = spoken_path(toks, i) {
                out.wrote(path, tok, &toks[i + used - 1]);
                i += used;
                continue;
            }
        }

        // "camel case user id" → "userId"
        if let Some((used, name)) = naming(toks, i, p) {
            out.wrote(name, tok, &toks[i + used - 1]);
            i += used;
            continue;
        }

        // ".env", ".gitignore": a dot and a known name with nothing before it.
        if p.has("files") && low == "dot" && tok.trail.is_empty() {
            // ".env.local" is said "dot env dot local".
            let hit = p.dotfiles.iter().find(|(words, _)| {
                words.iter().enumerate().all(|(k, w)| {
                    dot(i + 2 * k) && toks.get(i + 2 * k + 1).is_some_and(|t| t.low() == *w && (k + 1 == words.len() || t.trail.is_empty()))
                })
            });
            if let Some((words, name)) = hit {
                let used = words.len() * 2;
                out.wrote(name.clone(), tok, &toks[i + used - 1]);
                i += used;
                continue;
            }
        }

        if p.has("domain") || p.has("files") {
            if let Some((used, name)) = dotted(i, &is_ending) {
                out.wrote(name, tok, &toks[i + used - 1]);
                i += used;
                continue;
            }
        }

        if let Some((used, flag)) = long_flag(toks, i, p) {
            out.wrote(flag, tok, &toks[i + used - 1]);
            i += used;
            continue;
        }

        // "dash m": one letter, and not one that's a word.
        if let Some((n, symbol)) = said_any(toks, i, &short) {
            let letter = toks.get(i + n).filter(|t| {
                toks[i + n - 1].trail.is_empty()
                    && t.word.chars().count() == 1
                    && t.is_alphabetic()
                    && !matches!(t.low().as_str(), "a" | "i")
            });
            if let Some(letter) = letter {
                out.wrote(format!("{}{}", symbol.write, letter.word), tok, letter);
                i += n + 1;
                continue;
            }
        }

        // "parse underscore config": a word, the symbol, a word.
        if tok.trail.is_empty() && tok.is_alphanumeric() && !DETERMINERS.contains(&low.as_str()) && !tok.is_stop() {
            let mut name = tok.word.clone();
            let mut j = i + 1;
            while let Some((n, symbol)) = said_any(toks, j, &join) {
                let Some(next) = toks.get(j + n).filter(|t| toks[j + n - 1].trail.is_empty() && t.is_alphanumeric() && !t.is_stop()) else {
                    break;
                };
                if matches!(next.low().as_str(), "character" | "characters" | "instead" | "sign" | "symbol" | "key" | "prefix") {
                    break;
                }
                name.push_str(&symbol.write);
                name.push_str(&next.word);
                j += n + 1;
                if !next.trail.is_empty() {
                    break;
                }
            }
            if j > i + 1 {
                out.wrote(name, tok, &toks[j - 1]);
                i = j;
                continue;
            }
        }

        // "ENG dash 123"
        if p.has("issue_key")
            && tok.trail.is_empty()
            && (2..=6).contains(&tok.word.len())
            && tok.word.chars().all(|c| c.is_ascii_uppercase())
        {
            let dash = toks.get(i + 1).is_some_and(|t| t.trail.is_empty() && matches!(t.low().as_str(), "dash" | "hyphen"));
            if let Some(n) = toks.get(i + 2).filter(|t| dash && t.word.chars().all(|c| c.is_ascii_digit()) && !t.word.is_empty()) {
                out.wrote(format!("{}-{}", tok.word, n.word), tok, n);
                i += 3;
                continue;
            }
        }

        // "At Priya, can you look": a sentence that opens by addressing someone.
        if let Some((n, symbol)) = said_any(toks, i, &mention).filter(|(n, _)| sentence_start(i) && toks[i + n - 1].trail.is_empty()) {
            if let Some(next) = toks.get(i + n) {
                let special = p.mentions.contains(&next.low());
                let name = next.is_alphabetic()
                    && looks_like_name(&next.word)
                    && !is_common_phrase(&next.word)
                    && !CALENDAR.contains(&next.low().as_str());
                if special || name {
                    let who = if special { next.low() } else { next.word.clone() };
                    out.wrote(format!("{}{who}", symbol.write), tok, next);
                    i += n + 1;
                    continue;
                }
            }
        }

        // "at sign Priya", "at mention Priya": said outright, anywhere.
        if let Some((n, symbol)) = said_any(toks, i, &prefix) {
            if let Some(next) = toks.get(i + n).filter(|t| toks[i + n - 1].trail.is_empty() && t.is_alphanumeric() && !t.is_stop()) {
                out.wrote(format!("{}{}", symbol.write, next.word), tok, next);
                i += n + 1;
                continue;
            }
        }

        // "hashtag launch", but not "the hashtag" or "what hashtag should".
        if let Some((n, symbol)) = said_any(toks, i, &tag).filter(|_| !DETERMINERS.contains(&prev_low(i).as_str())) {
            if let Some(next) = toks.get(i + n).filter(|t| toks[i + n - 1].trail.is_empty() && t.is_alphanumeric() && !t.is_stop()) {
                out.wrote(format!("{}{}", symbol.write, next.word), tok, next);
                i += n + 1;
                continue;
            }
        }

        // "pound 123"
        if let Some((n, symbol)) = said_any(toks, i, &numbered) {
            if let Some(next) = toks
                .get(i + n)
                .filter(|t| toks[i + n - 1].trail.is_empty() && !t.word.is_empty() && t.word.chars().all(|c| c.is_ascii_digit()))
            {
                out.wrote(format!("{}{}", symbol.write, next.word), tok, next);
                i += n + 1;
                continue;
            }
        }

        // "hash FF5733", "hex F F 5 7 3 3"
        if let Some((n, symbol)) = said_any(toks, i, &hex).filter(|(n, _)| toks[i + n - 1].trail.is_empty()) {
            let mut digits = String::new();
            let mut best = None;
            for (k, t) in toks[i + n..].iter().take(8).enumerate() {
                if t.word.is_empty() || !t.word.chars().all(|c| c.is_ascii_hexdigit()) || (k > 0 && t.word.len() > 2 && digits.len() > 2) {
                    break;
                }
                digits.push_str(&t.word);
                let spelled = k > 0 || digits.len() >= 6 || digits.chars().any(|c| c.is_ascii_digit());
                if matches!(digits.len(), 3 | 6 | 8) && spelled {
                    best = Some((k + 1, digits.to_uppercase()));
                }
                if !t.trail.is_empty() {
                    break;
                }
            }
            if let Some((used, code)) = best {
                out.wrote(format!("{}{code}", symbol.write), tok, &toks[i + n + used - 1]);
                i += n + used;
                continue;
            }
        }

        // "pound general": a channel people have, or one named after "in".
        if let Some((n, symbol)) = said_any(toks, i, &channel) {
            if let Some(next) = toks.get(i + n).filter(|t| toks[i + n - 1].trail.is_empty() && !t.is_stop()) {
                let name: String = next.word.to_lowercase();
                let shaped = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '-');
                let led_in = matches!(prev_low(i).as_str(), "in" | "into" | "to" | "join" | "channel" | "see" | "check")
                    && name.chars().count() >= 3
                    && !matches!(name.as_str(), "sterling" | "sign" | "key" | "symbol" | "cake");
                if shaped && (p.channels.contains(&name) || led_in) {
                    out.wrote(format!("{}{name}", symbol.write), tok, next);
                    i += n + 1;
                    continue;
                }
            }
        }

        // "backtick foo backtick"
        if let Some((n, symbol)) = said_any(toks, i, &wrap).filter(|(n, _)| toks[i + n - 1].trail.is_empty()) {
            let close = (i + n + 1..toks.len().min(i + n + 9)).find(|&j| said_any(toks, j, &wrap).is_some());
            if let Some(j) = close {
                let inner = toks[i + n..j].iter().map(Tok::raw).collect::<Vec<_>>().join(" ");
                out.wrote(format!("{}{inner}{}", symbol.write, symbol.write), tok, &toks[j]);
                i = j + 1;
                continue;
            }
        }

        // "cell b two", "cells B2 through B10"
        if p.has("cell") && matches!(low.as_str(), "cell" | "cells") && tok.trail.is_empty() {
            if let Some((used, range)) = cell_range(toks, i + 1) {
                out.word(tok);
                out.wrote(range, &Tok { lead: String::new(), ..toks[i + 1].clone() }, &toks[i + used]);
                i += 1 + used;
                continue;
            }
        }

        // "16 pixels"
        if p.has("units")
            && tok.trail.is_empty()
            && tok.word.chars().next().is_some_and(|c| c.is_ascii_digit())
            && tok.word.chars().all(|c| c.is_ascii_digit() || c == '.')
        {
            if let Some((next, unit)) = toks.get(i + 1).and_then(|t| p.units.get(&t.low()).map(|u| (t, u))) {
                out.wrote(format!("{}{unit}", tok.word), tok, next);
                i += 2;
                continue;
            }
        }

        out.word(tok);
        i += 1;
    }

    if !out.changed {
        return None;
    }
    let mut text = String::new();
    let mut protected = Vec::new();
    for (piece, wrote) in out.pieces {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(&piece);
        if wrote {
            protected.push(start..text.len());
        }
    }
    Some(Applied { text, protected, verbatim: false })
}
