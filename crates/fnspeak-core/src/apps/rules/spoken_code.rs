// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Code said symbol by symbol in an editor: "def main open paren close
//! paren colon new line tab" is typed `def main():` and a new indented line.
//! Whisper puts a comma or a full stop after nearly every word of it; those
//! are its punctuation, not the speaker's, and go.

use super::{naming, number, Profile, Tok};

/// How a symbol sits against its neighbours.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// Spaces on both sides: `=`, `+`, `{`.
    Spaced,
    /// Against what's before it, a space after: `:`, `,`, `)`.
    After,
    /// Against both sides: `.`, `_`.
    Joined,
    /// An opening bracket: against what follows, and against a name or a
    /// closing bracket before it (`f(`, `a[`), spaced otherwise.
    Open,
    /// A quote: opens, then closes, in turn.
    Quote,
    /// A newline or a tab: nothing added around it.
    Layout,
}

/// Spoken symbols. A longer form comes before any shorter form it starts
/// with ("equals sign" before "equals").
const SYMBOLS: &[(&str, &str, Fit)] = &[
    ("open parenthesis", "(", Fit::Open),
    ("open parentheses", "(", Fit::Open),
    ("open paren", "(", Fit::Open),
    ("open paran", "(", Fit::Open),
    ("open parens", "(", Fit::Open),
    ("left paren", "(", Fit::Open),
    ("close parenthesis", ")", Fit::After),
    ("close parentheses", ")", Fit::After),
    ("close paren", ")", Fit::After),
    ("close paran", ")", Fit::After),
    ("close parens", ")", Fit::After),
    ("right paren", ")", Fit::After),
    ("open square bracket", "[", Fit::Open),
    ("open bracket", "[", Fit::Open),
    ("left bracket", "[", Fit::Open),
    ("close square bracket", "]", Fit::After),
    ("close bracket", "]", Fit::After),
    ("right bracket", "]", Fit::After),
    ("open curly brace", "{", Fit::Spaced),
    ("open curly", "{", Fit::Spaced),
    ("open brace", "{", Fit::Spaced),
    ("left brace", "{", Fit::Spaced),
    ("close curly brace", "}", Fit::Spaced),
    ("close curly", "}", Fit::Spaced),
    ("close brace", "}", Fit::Spaced),
    ("right brace", "}", Fit::Spaced),
    ("semicolon", ";", Fit::After),
    ("semi colon", ";", Fit::After),
    ("colon", ":", Fit::After),
    ("comma", ",", Fit::After),
    ("dot", ".", Fit::Joined),
    ("underscore", "_", Fit::Joined),
    ("triple equals", "===", Fit::Spaced),
    ("double equals", "==", Fit::Spaced),
    ("equals equals", "==", Fit::Spaced),
    ("not equals", "!=", Fit::Spaced),
    ("not equal", "!=", Fit::Spaced),
    ("plus equals", "+=", Fit::Spaced),
    ("minus equals", "-=", Fit::Spaced),
    ("equals sign", "=", Fit::Spaced),
    ("equal sign", "=", Fit::Spaced),
    ("equals", "=", Fit::Spaced),
    ("equal", "=", Fit::Spaced),
    ("plus", "+", Fit::Spaced),
    ("minus", "-", Fit::Spaced),
    ("times", "*", Fit::Spaced),
    ("divided by", "/", Fit::Spaced),
    ("greater than or equal to", ">=", Fit::Spaced),
    ("greater than or equals", ">=", Fit::Spaced),
    ("greater than", ">", Fit::Spaced),
    ("less than or equal to", "<=", Fit::Spaced),
    ("less than or equals", "<=", Fit::Spaced),
    ("less than", "<", Fit::Spaced),
    ("fat arrow", "=>", Fit::Spaced),
    ("arrow", "->", Fit::Spaced),
    ("double ampersand", "&&", Fit::Spaced),
    ("and and", "&&", Fit::Spaced),
    ("double pipe", "||", Fit::Spaced),
    ("or or", "||", Fit::Spaced),
    ("double quote", "\"", Fit::Quote),
    ("single quote", "'", Fit::Quote),
    ("quote", "\"", Fit::Quote),
    ("backtick", "`", Fit::Quote),
    ("back tick", "`", Fit::Quote),
    ("new line", "\n", Fit::Layout),
    ("newline", "\n", Fit::Layout),
    ("tab", "\t", Fit::Layout),
];

/// Words that are code wherever they're said. They lower-case, and count
/// toward an utterance being code.
const KEYWORDS: &[&str] = &[
    "def",
    "elif",
    "const",
    "let",
    "var",
    "fn",
    "func",
    "function",
    "pub",
    "struct",
    "enum",
    "impl",
    "async",
    "await",
    "lambda",
    "null",
    "nil",
    "none",
    "true",
    "false",
    "self",
    "return",
    "import",
    "print",
    "println",
    "printf",
    "class",
    "int",
    "str",
    "bool",
    "void",
    "string",
    "float",
    "char",
    "usize",
    "mut",
    "typeof",
    "instanceof",
];

/// Keywords that are also everyday words. They count as code too; the
/// articles check keeps prose out.
const PLAIN_KEYWORDS: &[&str] = &[
    "if", "else", "for", "while", "in", "not", "and", "or", "is", "as", "from", "with", "new", "try", "catch", "break", "continue", "yield",
];

/// What Whisper writes for a keyword said on its own.
const HEARD: &[(&str, &str)] = &[("deaf", "def"), ("death", "def"), ("funk", "func"), ("i'd", "id")];

/// Words that only prose has.
const ARTICLES: &[&str] = &["a", "an", "the"];

/// Share of words that must be symbols, keywords or numbers.
const CODE_SHARE: f32 = 0.6;

enum Piece {
    Word(String),
    Symbol(&'static str, Fit),
}

/// The utterance as code, when it is code: in an editor (not a coding
/// agent's chat), at least one spoken symbol, and most of its words
/// symbols, keywords or numbers.
pub(super) fn spoken_code(toks: &[Tok], p: &Profile) -> Option<String> {
    // Terminals include the agents family and code hosts include editors:
    // a coding agent's pane, or a comment on a code host, is one where that
    // family is the most specific match. Both are prose.
    let prose_first = p.ids.first().is_some_and(|id| id == "agents" || id == "code_hosts");
    if !p.has("spoken_code") || prose_first || toks.is_empty() {
        return None;
    }
    // A lowercase "a" with nothing after it is an article; "A," is a name.
    if toks.iter().any(|t| ARTICLES.contains(&t.word.as_str()) && t.trail.is_empty()) {
        return None;
    }

    let mut pieces = Vec::new();
    let mut code_words = 0usize;
    let mut symbol_words = 0usize;
    let mut i = 0;
    while i < toks.len() {
        if let Some((used, name)) = naming(toks, i, p) {
            pieces.push(Piece::Word(name));
            code_words += used;
            i += used;
            continue;
        }
        if let Some((used, write, fit)) = symbol_at(toks, i) {
            pieces.push(Piece::Symbol(write, fit));
            code_words += used;
            symbol_words += used;
            i += used;
            continue;
        }
        let low = toks[i].low();
        let heard = HEARD.iter().find(|(heard, _)| *heard == low).map(|(_, meant)| meant.to_string());
        let low = heard.clone().unwrap_or(low);
        if let Some(meant) = heard.filter(|m| !KEYWORDS.contains(&m.as_str())) {
            pieces.push(Piece::Word(meant));
        } else if KEYWORDS.contains(&low.as_str()) || PLAIN_KEYWORDS.contains(&low.as_str()) {
            pieces.push(Piece::Word(low));
            code_words += 1;
        } else if let Some(n) = number(&toks[i]) {
            pieces.push(Piece::Word(n));
            code_words += 1;
        } else {
            pieces.push(Piece::Word(as_written(&toks[i])));
        }
        i += 1;
    }
    if symbol_words == 0 || (code_words as f32) < CODE_SHARE * toks.len() as f32 {
        return None;
    }
    Some(join(&pieces))
}

/// The spoken symbol at `i`, ignoring Whisper's punctuation between its
/// words. Returns the words used.
fn symbol_at(toks: &[Tok], i: usize) -> Option<(usize, &'static str, Fit)> {
    if toks.get(i + 1).is_some_and(|t| t.lead.is_empty() && sounds_like_paren(&t.low())) {
        match toks[i].low().as_str() {
            "open" | "left" => return Some((2, "(", Fit::Open)),
            "close" | "right" => return Some((2, ")", Fit::After)),
            _ => {}
        }
    }
    SYMBOLS.iter().find_map(|(said, write, fit)| {
        let words: Vec<&str> = said.split(' ').collect();
        let here = words.iter().enumerate().all(|(k, w)| toks.get(i + k).is_some_and(|t| t.lead.is_empty() && t.low() == *w));
        here.then_some((words.len(), *write, *fit))
    })
}

/// How Whisper spells "paren" after "open" or "close": paran, paron,
/// parran, parent, parens, parenthesis, even paranoid. Not "part" or
/// "parse".
fn sounds_like_paren(word: &str) -> bool {
    // "par", any more r's, a vowel, then "n".
    let Some(rest) = word.strip_prefix("par") else { return false };
    let rest = rest.trim_start_matches('r');
    rest.starts_with(['a', 'e', 'o']) && rest[1..].starts_with('n')
}

/// A word Whisper wrote, as code: its own brackets and quotes kept, its
/// sentence punctuation dropped.
fn as_written(tok: &Tok) -> String {
    let trail = tok.trail.trim_end_matches([',', '.', '!', '?', ';', ':', '…']);
    format!("{}{}{}", tok.lead, as_identifier(&tok.word), trail)
}

/// A word as a name in code: Whisper's sentence capital and short all-caps
/// words ("ID", "X") lower-cased; a name with capitals inside (useState,
/// MyView) or a longer constant (MAX_SIZE) kept.
fn as_identifier(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else { return String::new() };
    let capitalized = first.is_uppercase() && chars.all(|c| !c.is_alphabetic() || c.is_lowercase());
    let short_caps = word.chars().count() <= 3 && word.chars().all(|c| !c.is_alphabetic() || c.is_uppercase());
    if capitalized || short_caps {
        word.to_lowercase()
    } else {
        word.to_string()
    }
}

fn join(pieces: &[Piece]) -> String {
    let mut out = String::new();
    // Double, single and back quotes: open or not.
    let mut quote_open = [false; 3];
    // The last piece wants nothing after it.
    let mut glue_next = true;
    // The last piece was a name or a closing bracket, for `f(` and `a[`.
    let mut after_name = false;
    for piece in pieces {
        let (text, glue_before, glue_after, is_name) = match piece {
            Piece::Word(w) => (w.as_str(), false, false, true),
            Piece::Symbol(s, fit) => match fit {
                Fit::Spaced => (*s, false, false, false),
                Fit::After => (*s, true, false, matches!(*s, ")" | "]")),
                Fit::Joined | Fit::Layout => (*s, true, true, false),
                Fit::Open => (*s, after_name, true, false),
                Fit::Quote => {
                    let slot = match *s {
                        "\"" => 0,
                        "'" => 1,
                        _ => 2,
                    };
                    quote_open[slot] = !quote_open[slot];
                    if quote_open[slot] {
                        (*s, false, true, false)
                    } else {
                        (*s, true, false, true)
                    }
                }
            },
        };
        if !out.is_empty() && !glue_next && !glue_before {
            out.push(' ');
        }
        out.push_str(text);
        glue_next = glue_after;
        after_name = is_name;
    }
    out
}
