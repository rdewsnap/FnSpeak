// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The numbers in a dictation have to come out of cleanup as they went in.
//!
//! A wrong number reads as well as a right one, so nobody catches it: "25
//! invoices" for "35", "chairs" for "12 chairs". Word comparison can't help,
//! since "twenty five" is meant to come back as "25". So both texts are read
//! for their values, in digits and in words, and the values compared.

use super::CleanupError;
use std::ops::Range;

/// One number in a text.
#[derive(Debug)]
struct Number {
    /// Its value in digits: "25" for "twenty five". "half" and "quarter"
    /// stand for themselves.
    digits: String,
    /// The other thing it may mean: 5000 for "5K", 20 in "a twenty second
    /// timer".
    or: Option<String>,
    at: Range<usize>,
    /// Numbers said in one breath share this, and may be written as one:
    /// "two thirty" → "2:30", "five five five" → "555".
    run: usize,
    /// A word that is often no number at all: "this one", "give me a second".
    weak: bool,
    /// Counts things off rather than saying how many: "third", "number two".
    order: bool,
    /// The number of a list item, "2." at the start of its line.
    marker: bool,
}

impl Number {
    fn is(&self, other: &Number) -> bool {
        self.digits == other.digits || self.or.as_ref() == Some(&other.digits) || other.or.as_ref() == Some(&self.digits)
    }

    fn lone_fraction(&self) -> bool {
        matches!(self.digits.as_str(), "half" | "quarter")
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Unit,
    Teen,
    Tens,
    Hundred,
    Scale,
}

/// What a number word is worth: its kind, its value, and whether it's an
/// ordinal.
fn spoken(word: &str) -> Option<(Kind, u64, bool)> {
    // Lowercase without allocating; the longest is "seventeenth".
    let mut buffer = [0u8; 11];
    let lower = buffer.get_mut(..word.len())?;
    lower.copy_from_slice(word.as_bytes());
    lower.make_ascii_lowercase();
    let word = std::str::from_utf8(lower).ok()?;
    let (kind, value) = match word {
        "zero" => (Kind::Unit, 0),
        "one" | "first" => (Kind::Unit, 1),
        "two" | "second" => (Kind::Unit, 2),
        "three" | "third" => (Kind::Unit, 3),
        "four" | "fourth" => (Kind::Unit, 4),
        "five" | "fifth" => (Kind::Unit, 5),
        "six" | "sixth" => (Kind::Unit, 6),
        "seven" | "seventh" => (Kind::Unit, 7),
        "eight" | "eighth" => (Kind::Unit, 8),
        "nine" | "ninth" => (Kind::Unit, 9),
        "ten" | "tenth" => (Kind::Teen, 10),
        "eleven" | "eleventh" => (Kind::Teen, 11),
        "twelve" | "twelfth" => (Kind::Teen, 12),
        "thirteen" | "thirteenth" => (Kind::Teen, 13),
        "fourteen" | "fourteenth" => (Kind::Teen, 14),
        "fifteen" | "fifteenth" => (Kind::Teen, 15),
        "sixteen" | "sixteenth" => (Kind::Teen, 16),
        "seventeen" | "seventeenth" => (Kind::Teen, 17),
        "eighteen" | "eighteenth" => (Kind::Teen, 18),
        "nineteen" | "nineteenth" => (Kind::Teen, 19),
        "twenty" | "twentieth" | "twenties" => (Kind::Tens, 20),
        "thirty" | "thirtieth" | "thirties" => (Kind::Tens, 30),
        "forty" | "fortieth" | "forties" => (Kind::Tens, 40),
        "fifty" | "fiftieth" | "fifties" => (Kind::Tens, 50),
        "sixty" | "sixtieth" | "sixties" => (Kind::Tens, 60),
        "seventy" | "seventieth" | "seventies" => (Kind::Tens, 70),
        "eighty" | "eightieth" | "eighties" => (Kind::Tens, 80),
        "ninety" | "ninetieth" | "nineties" => (Kind::Tens, 90),
        "hundred" | "hundredth" | "hundreds" => (Kind::Hundred, 100),
        "thousand" | "thousandth" => (Kind::Scale, 1_000),
        "million" | "millionth" => (Kind::Scale, 1_000_000),
        "billion" | "billionth" => (Kind::Scale, 1_000_000_000),
        "trillion" => (Kind::Scale, 1_000_000_000_000),
        _ => return None,
    };
    let ordinal = word.ends_with("th") || matches!(word, "first" | "second" | "third");
    Some((kind, value, ordinal))
}

/// The word that comes right after `from`, with nothing but a space or a
/// hyphen between.
fn next_word(text: &str, from: usize) -> Option<Range<usize>> {
    let rest = &text[from..];
    let gap = rest.len() - rest.trim_start_matches([' ', '-']).len();
    let word = rest[gap..].find(|c: char| !c.is_alphabetic()).unwrap_or(rest.len() - gap);
    (gap > 0 && word > 0).then_some(from + gap..from + gap + word)
}

/// "1.5" and 6 → "1500000".
fn scaled(number: &str, zeros: usize) -> String {
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    let moved = part.len().min(zeros);
    let mut out = format!("{}{}{}", whole.trim_start_matches('0'), &part[..moved], "0".repeat(zeros - moved));
    if moved < part.len() {
        out.push('.');
        out.push_str(&part[moved..]);
    }
    out
}

/// A number said in words, starting with the word at `first`: "two hundred
/// and forty", "twenty-fifth". Returns its value, where it ends, whether
/// it's an ordinal, and the other thing it may mean.
fn in_words(text: &str, first: Range<usize>) -> (u64, usize, bool, Option<String>) {
    let (mut total, mut group, mut end) = (0u64, 0u64, first.end);
    let (mut last, mut smallest) = (None, u64::MAX);
    let mut or = None;
    let mut word = Some(first);
    while let Some(at) = word {
        let Some((kind, value, ordinal)) = spoken(&text[at.clone()]) else { break };
        let carries_on = match kind {
            Kind::Unit if last == Some(Kind::Tens) => value > 0,
            Kind::Unit | Kind::Teen | Kind::Tens => value > 0 && matches!(last, Some(Kind::Hundred | Kind::Scale)),
            Kind::Hundred => last != Some(Kind::Hundred) && (1..100).contains(&group),
            Kind::Scale => value < smallest && group > 0,
        };
        if last.is_some() && !carries_on {
            break;
        }
        if text[at.clone()].eq_ignore_ascii_case("second") && last.is_some() {
            or = Some((total + group).to_string());
        }
        match kind {
            Kind::Unit | Kind::Teen | Kind::Tens => group += value,
            Kind::Hundred => group = group.max(1) * 100,
            Kind::Scale => {
                total = total.saturating_add(group.max(1).saturating_mul(value));
                (group, smallest) = (0, value);
            }
        }
        (last, end) = (Some(kind), at.end);
        if ordinal {
            return (total + group, end, true, or);
        }
        word = next_word(text, end);
        // "two hundred and forty", but not "one hundred and two hundred".
        if let Some(and) = word.clone().filter(|w| text[w.clone()].eq_ignore_ascii_case("and")) {
            word = next_word(text, and.end).filter(|w| match (last, in_words(text, w.clone()).0) {
                (Some(Kind::Hundred), more) => (1..100).contains(&more) || more >= 1000,
                (Some(Kind::Scale), more) => (1..1000).contains(&more),
                _ => false,
            });
        }
    }
    (total + group, end, false, or)
}

/// A number in digits starting at `from`: "1,200", "2.5", "10:00". Returns
/// its value and where it ends.
fn in_digits(text: &str, from: usize) -> (String, usize) {
    let bytes = text.as_bytes();
    let digits = |at: usize| bytes[at.min(bytes.len())..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut end = from + digits(from);
    let mut out = text[from..end].to_string();
    while out.len() <= 3 * 5 && bytes.get(end) == Some(&b',') && digits(end + 1) == 3 {
        out.push_str(&text[end + 1..end + 4]);
        end += 4;
    }
    while bytes.get(end) == Some(&b'.') && digits(end + 1) > 0 {
        let upto = end + 1 + digits(end + 1);
        out.push_str(&text[end..upto]);
        end = upto;
    }
    // "3.00" is 3, and "10:00" is ten o'clock.
    if let Some((whole, part)) = out.split_once('.') {
        if part.bytes().all(|b| b == b'0') {
            out.truncate(whole.len());
        }
    }
    if text[end..].starts_with(":00") && digits(end + 1) == 2 {
        end += 3;
    }
    (out, end)
}

/// What follows a number and belongs to it: "point five", "and a half",
/// "million". Returns where it now ends.
fn carry_on(text: &str, number: &mut String, mut end: usize) -> usize {
    let is = |at: &Range<usize>, word: &str| text[at.clone()].eq_ignore_ascii_case(word);
    let mut whole = false;
    if let Some(point) = next_word(text, end).filter(|w| is(w, "point")) {
        let mut at = point.end;
        let mut part = String::new();
        while let Some(w) = next_word(text, at) {
            match spoken(&text[w.clone()]) {
                Some((Kind::Unit, value, false)) => part.push_str(&value.to_string()),
                Some((Kind::Teen | Kind::Tens, ..)) if part.is_empty() => {
                    let (value, to, ..) = in_words(text, w);
                    part = value.to_string();
                    at = to;
                    break;
                }
                None if is(&w, "oh") || is(&w, "o") => part.push('0'),
                _ => break,
            }
            at = w.end;
        }
        if !part.is_empty() {
            if !part.bytes().all(|b| b == b'0') {
                number.push('.');
                number.push_str(&part);
            }
            (end, whole) = (at, true);
        }
    } else if let Some(and) = next_word(text, end).filter(|w| is(w, "and")) {
        let part = next_word(text, and.end).filter(|w| is(w, "a")).and_then(|w| next_word(text, w.end));
        let part = part.and_then(|w| match () {
            _ if is(&w, "half") => Some((w.end, ".5")),
            _ if is(&w, "quarter") => Some((w.end, ".25")),
            _ => None,
        });
        if let Some((to, part)) = part.filter(|_| !number.contains('.')) {
            number.push_str(part);
            (end, whole) = (to, true);
        }
    }
    let digits = text[..end].ends_with(|c: char| c.is_ascii_digit());
    while let Some(w) = next_word(text, end).filter(|_| digits || whole) {
        let Some((Kind::Hundred | Kind::Scale, value, false)) = spoken(&text[w.clone()]) else { break };
        *number = scaled(number, value.ilog10() as usize);
        end = w.end;
    }
    end
}

/// Is this "one" a pronoun ("this one", "one of them"), not a count?
fn pronoun_one(before: &str, text: &str, end: usize) -> bool {
    const BEFORE: &[&str] = &[
        "this", "that", "which", "no", "the", "each", "every", "any", "some", "another", "other", "good", "new", "old", "next", "last",
        "right", "wrong", "only", "big", "a", "an", "these", "those",
    ];
    const AFTER: &[&str] = &["of", "thing", "day", "more", "another", "or", "that", "who", "is", "was", "time", "with", "for", "and", "by"];
    BEFORE.iter().any(|w| before.eq_ignore_ascii_case(w))
        || next_word(text, end).is_none_or(|w| AFTER.iter().any(|a| text[w.clone()].eq_ignore_ascii_case(a)))
}

/// Every number in a text, in order.
fn numbers(text: &str) -> Vec<Number> {
    let mut out: Vec<Number> = Vec::new();
    let (mut run, mut pos, mut before) = (0, 0, "");
    while let Some(c) = text[pos..].chars().next() {
        let at = pos;
        let is_before = |words: &[&str]| words.iter().any(|w| before.eq_ignore_ascii_case(w));
        let (mut digits, mut or, mut weak, mut order, mut marker) = (String::new(), None, false, false, false);
        if c.is_ascii_digit() {
            let (value, end) = in_digits(text, pos);
            (digits, pos) = (value, end);
            // ".5" is 0.5, and "06:15" is 6:15.
            if text[..at].ends_with('.') && !text[..at - 1].ends_with(char::is_alphanumeric) {
                digits.insert_str(0, "0.");
            } else if !digits.contains('.') {
                let zeros = digits.len() - digits.trim_start_matches('0').len();
                digits.drain(..zeros.min(digits.len() - 1));
            }
            let rest = &text[pos..];
            order = ["st", "nd", "rd", "th"].iter().any(|s| rest.starts_with(s));
            let line = text[..at].rsplit('\n').next().unwrap_or_default();
            marker = line.trim().is_empty() && (rest.starts_with(". ") || rest.starts_with(") "));
            pos = carry_on(text, &mut digits, pos);
            if text[pos..].starts_with(['½']) {
                digits.push_str(".5");
                pos += '½'.len_utf8();
            }
        } else if c.is_alphabetic() {
            let end = pos + text[pos..].find(|c: char| !c.is_alphabetic()).unwrap_or(text.len() - pos);
            let word = &text[pos..end];
            // "hundreds of people" is no number; "the eighteen hundreds" is.
            let vague = word.eq_ignore_ascii_case("hundreds");
            let glued = text[..pos].ends_with(|c: char| c.is_ascii_digit());
            pos = end;
            if !glued && !vague && spoken(word).is_some() {
                let (value, to, ordinal, other) = in_words(text, at..end);
                (digits, or, order) = (value.to_string(), other, ordinal);
                pos = if ordinal { to } else { carry_on(text, &mut digits, to) };
                let alone = to == end && pos == end;
                weak =
                    alone && (word.eq_ignore_ascii_case("second") || (word.eq_ignore_ascii_case("one") && pronoun_one(before, text, end)));
            } else if word.eq_ignore_ascii_case("half") || word.eq_ignore_ascii_case("quarter") {
                (digits, weak) = (word.to_ascii_lowercase(), true);
            } else if word.eq_ignore_ascii_case("dollar") && before.eq_ignore_ascii_case("a") {
                // "a dollar fifty"
                if next_word(text, end).is_some_and(|w| spoken(&text[w]).is_some()) {
                    digits.push('1');
                }
            } else if word.eq_ignore_ascii_case("point") {
                // "point seven eight"; "at this point five people" is 5.
                let mut part = "0".to_string();
                let to = if text[..at].ends_with(' ') { carry_on(text, &mut part, at - 1) } else { at };
                if part.len() > 3 {
                    (digits, pos) = (part, to);
                }
            } else if word.eq_ignore_ascii_case("oh") || word.eq_ignore_ascii_case("o") {
                // "seven oh five"
                let after = next_word(text, end).is_some_and(|w| matches!(spoken(&text[w]), Some((Kind::Unit, ..))));
                if after && out.last().is_some_and(|n| text[n.at.end..at].trim().is_empty()) {
                    digits.push('0');
                }
            }
            if digits.is_empty() {
                // Words a number can be said around, which don't end it.
                const WITHIN: &[&str] = &["and", "dollar", "dollars", "point", "dot", "dash", "hyphen", "colon", "comma"];
                if !glued && !WITHIN.iter().any(|w| word.eq_ignore_ascii_case(w)) {
                    run += 1;
                }
                before = word;
                continue;
            }
        } else if c == '½' {
            pos += c.len_utf8();
            (digits, weak) = ("half".into(), true);
        } else {
            pos += c.len_utf8();
            continue;
        }
        // "fifteen cents" is $0.15, as well as "5K", "five k" and "$2M".
        let letter = text[pos..].trim_start_matches(' ');
        let zeros = match letter.as_bytes().first().map(u8::to_ascii_lowercase) {
            Some(b'k') => 3,
            Some(b'm') => 6,
            Some(b'b') => 9,
            _ => 0,
        };
        if zeros > 0 && !letter[1..].starts_with(char::is_alphanumeric) && digits.as_bytes()[0].is_ascii_digit() {
            or = Some(scaled(&digits, zeros));
        } else if digits.len() < 3 && letter.starts_with("cent") && !digits.contains('.') {
            or = Some(format!("0.{digits:0>2}"));
        } else if is_before(&["point"]) && or.is_none() {
            or = Some(format!("0.{digits}"));
        }
        order |= marker || is_before(&["number", "bullet", "item", "step"]);
        before = &text[at..pos];
        out.push(Number { digits, or, at: at..pos, run, weak, order, marker });
    }
    // "five to ten thousand" may be 5,000 to 10,000.
    for i in 1..out.len() {
        let between = text[out[i - 1].at.end..out[i].at.start].trim();
        let big = &out[i].digits;
        let zeros = if big.contains('.') { 0 } else { (big.len() - big.trim_end_matches('0').len()) / 3 * 3 };
        if zeros > 0 && out[i - 1].or.is_none() && ["to", "and", "or", "-", "–"].contains(&between) && !out[i - 1].lone_fraction() {
            out[i - 1].or = Some(scaled(&out[i - 1].digits, zeros));
        }
    }
    out
}

/// Do these say the same, written apart or together? "2" and "30" are
/// "230"; so is "2:30". One on one, the decimal point counts too.
fn same(said: &[Number], written: &[Number]) -> bool {
    if let ([a], [b]) = (said, written) {
        return a.is(b);
    }
    let one_run = |list: &[Number]| list.iter().all(|n| n.run == list[0].run);
    fn bytes(list: &[Number]) -> impl Iterator<Item = u8> + '_ {
        list.iter().flat_map(|n| n.digits.bytes()).filter(|b| *b != b'.').skip_while(|b| *b == b'0')
    }
    one_run(said) && one_run(written) && bytes(said).eq(bytes(written))
}

/// The numbers left over on each side once everything that came through has
/// been paired up: those lost, and those gained.
fn unpaired<'a>(mut said: &'a [Number], mut written: &'a [Number]) -> (Vec<&'a Number>, Vec<&'a Number>) {
    while let (Some(a), Some(b)) = (said.first(), written.first()) {
        if !a.is(b) {
            break;
        }
        (said, written) = (&said[1..], &written[1..]);
    }
    let (n, m) = (said.len(), written.len());
    let (mut lost, mut gained): (Vec<&Number>, Vec<&Number>) = (Vec::new(), Vec::new());
    // The most numbers that pair up in order, one with one or several with
    // one. Far more numbers than anyone dictates are only compared as a set.
    let blocks = |i: usize, j: usize| {
        (1..=12.min(n - i))
            .map(|a| (a, 1))
            .chain((2..=6.min(m - j)).map(|b| (1, b)))
            .filter(move |&(a, b)| same(&said[i..i + a], &written[j..j + b]))
    };
    if n * m > 0 && n * m <= 4096 {
        let mut best = vec![0usize; (n + 1) * (m + 1)];
        let cell = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                let skip = best[cell(i + 1, j)].max(best[cell(i, j + 1)]);
                best[cell(i, j)] = blocks(i, j).map(|(a, b)| a + b + best[cell(i + a, j + b)]).fold(skip, usize::max);
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            let here = best[cell(i, j)];
            if let Some((a, b)) = blocks(i, j).find(|&(a, b)| a + b + best[cell(i + a, j + b)] == here) {
                (i, j) = (i + a, j + b);
            } else if best[cell(i + 1, j)] == here {
                lost.push(&said[i]);
                i += 1;
            } else {
                gained.push(&written[j]);
                j += 1;
            }
        }
        lost.extend(&said[i..]);
        gained.extend(&written[j..]);
    } else {
        lost.extend(said);
        gained.extend(written);
    }
    // Said in one place and written in another.
    gained.retain(|g| match lost.iter().position(|l| l.is(g)) {
        Some(at) => {
            lost.remove(at);
            false
        }
        None => true,
    });
    (lost, gained)
}

/// What "half" and "quarter" may be written as: "1/2", "0.5", "half past
/// two" as "2:30".
fn written_fraction(fraction: &str, digits: &str) -> bool {
    match fraction {
        "half" => matches!(digits, "1" | "2" | "0.5" | "5" | "50" | "30"),
        _ => matches!(digits, "1" | "4" | "0.25" | "25" | "15" | "45"),
    }
}

/// Is a word on one side that sounds like this number short on the other?
/// "to files" → "two files".
fn misheard(number: &Number, has: &str, lacks: &str, alike: &dyn Fn(&str, &str) -> bool) -> bool {
    let name = match number.digits.as_str() {
        "1" => "one",
        "2" => "two",
        "4" => "four",
        "8" => "eight",
        _ => return false,
    };
    let times = |text: &str, word: &str| super::words(text).iter().filter(|w| *w == word).count();
    super::words(has).iter().any(|w| alike(w, name) && times(has, w) > times(lacks, w))
}

/// Is this number in a phrase said twice in a row: "the top 10, the top 10"?
fn said_again(text: &str, at: &Range<usize>) -> bool {
    let words = super::words(text);
    let here = super::words(&text[..at.start]).len();
    // The whole number is in both, with at least a word to tell it's a
    // phrase: "five five" may be part of a phone number.
    let long = super::words(&text[at.clone()]).len();
    (long + 1..=8).any(|n| {
        let starts = (here + long).saturating_sub(2 * n)..=here.min(words.len().saturating_sub(2 * n));
        starts.into_iter().any(|i| {
            let whole = here + long <= i + n || here >= i + n;
            whole && here + long <= i + 2 * n && i + 2 * n <= words.len() && words[i..i + n] == words[i + n..i + 2 * n]
        })
    })
}

/// Reject an answer that changes, drops or adds a number.
///
/// A number may go when the speaker took it back, which takes a correction
/// cue nearby: one at the other end of a long dictation, or a mere pause, is
/// no reason to lose an amount. It may also go with words broken off at a
/// dash, or when it only numbered the items of what is now a list.
pub(super) fn check_numbers(
    input: &str,
    output: &str,
    vocabulary: &[String],
    broken_off: &[String],
    alike: &dyn Fn(&str, &str) -> bool,
) -> Result<(), CleanupError> {
    let (said, written) = (numbers(input), numbers(output));
    if said.is_empty() && written.is_empty() {
        return Ok(());
    }
    let listed = written.iter().any(|n| n.marker) || output.lines().filter(|l| l.trim_start().starts_with(['-', '•', '*'])).count() > 1;

    let (lost, gained) = unpaired(&said, &written);
    // The model lays out lists, and numbers them 1, 2, 3.
    let mut items = 0;
    let numbering: Vec<usize> = written
        .iter()
        .filter(|n| n.marker)
        .filter(|n| {
            items = if n.digits == "1" { 1 } else { items + 1 };
            n.digits == items.to_string()
        })
        .map(|n| n.at.start)
        .collect();
    let terms = || vocabulary.iter().filter(|t| output.contains(t.as_str()) && !input.contains(t.as_str()));
    for number in gained.iter().filter(|n| !numbering.contains(&n.at.start)) {
        // "second" for "one" is a change; on their own they're just words.
        let word = number.weak && !lost.iter().any(|l| l.weak && !l.lone_fraction());
        let fraction = lost.iter().any(|l| l.lone_fraction() && written_fraction(&l.digits, &number.digits));
        let term = || terms().any(|t| numbers(t).iter().any(|n| n.is(number)));
        if !word && !fraction && !term() && !misheard(number, input, output, alike) {
            return Err(CleanupError::Rejected(format!("added or changed a number: {}", &output[number.at.clone()])));
        }
    }
    if lost.iter().all(|n| n.weak) {
        return Ok(());
    }
    let kept = numbers(&crate::filter::without_abandoned_openers(input));
    let times = |list: &[Number], n: &Number| list.iter().filter(|x| x.is(n)).count();
    for number in lost.iter().filter(|n| !n.weak) {
        let twice = || {
            let mut run = said.iter().filter(|n| n.run == number.run);
            matches!((run.next(), run.next(), run.next()), (Some(a), Some(b), None) if a.is(b))
        };
        let excused = (listed && number.order)
            || (written.iter().any(|w| w.is(number)) && (twice() || said_again(input, &number.at)))
            || times(&kept, number) < times(&said, number)
            || broken_off.iter().any(|b| numbers(b).iter().any(|n| n.is(number)))
            || misheard(number, output, input, alike)
            || super::taken_back_near(input, number.at.clone(), output);
        if !excused {
            return Err(CleanupError::Rejected(format!("dropped or changed a number: {}", &input[number.at.clone()])));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<String> {
        numbers(text).into_iter().map(|n| n.digits).collect()
    }

    #[test]
    fn reads_numbers_in_words_and_digits() {
        assert_eq!(values("two hundred and forty chairs"), ["240"]);
        assert_eq!(values("two hundred thousand and five"), ["200005"]);
        assert_eq!(values("twenty-first of June"), ["21"]);
        assert_eq!(values("eighteen thirty eight"), ["18", "38"]);
        assert_eq!(values("one point five million"), ["1500000"]);
        assert_eq!(values("3 hundred thousand"), ["300000"]);
        assert_eq!(values("$1,200.50 at 10:00"), ["1200.50", "10"]);
        assert_eq!(values("B2 and v2.5.1"), ["2", "2.5.1"]);
        assert_eq!(values("seven oh five"), ["7", "0", "5"]);
        assert_eq!(values("oh five of them"), ["5"]);
        assert_eq!(values("four hundred and twenty thousand"), ["420000"]);
        assert_eq!(values("one hundred and two hundred"), ["100", "200"]);
        assert_eq!(values("the eighteen hundreds and the nineteen nineties"), ["1800", "19", "90"]);
        assert_eq!(values("hundreds of people at this point"), Vec::<String>::new());
        assert_eq!(values("a ratio of point seven eight"), ["0.78"]);
        assert_eq!(values("café naïve ½ 5½ x"), ["half", "5.5"]);
        assert_eq!(
            values("one million million billion trillion ninety nine"),
            ["1000000", "1000000", "1000000000", "1000000000099"].map(String::from).to_vec()
        );
    }
}
