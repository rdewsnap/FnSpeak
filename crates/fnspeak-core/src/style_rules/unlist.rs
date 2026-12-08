// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! With "Automatic lists" off, a list the cleanup model or FnSpeak Cloud laid
//! out goes back to running text. The speaker's own words say how: what they
//! said between two items ("and", "Second,", a comma) goes back between them.

use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-*•]\s+(?:\[[ xX]\]\s+)?(\S.*)$").unwrap());
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\d{1,2})[.)]\s+(\S.*)$").unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+(?:['’][\p{L}\p{N}]+)*").unwrap());
static GREETING_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?i:hi|hello|hey|dear|good (?:morning|afternoon|evening))\b.*,$").unwrap());

/// Said between items and left out when a model makes a list of them.
const BETWEEN: &[&str] = &[
    "and", "or", "then", "next", "also", "finally", "lastly", "number", "of", "all", "off", "firstly", "secondly", "thirdly", "first",
    "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "one", "two", "three", "four", "five", "six",
    "seven", "eight", "nine", "ten", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10",
];
/// What a count of items starts with.
const FIRST: &[&str] = &["first", "firstly", "number", "one", "1"];
/// Layout the speaker asked for. A list made from these stays.
const ASKED_FOR: &[&str] = &["bullet", "bullets", "dash", "hyphen", "asterisk", "line", "paragraph"];
/// Those of them that only break the line.
const BREAKS: &[&str] = &["line", "paragraph"];
/// Words a model writes as one number: "two hundred" as 200.
const NUMBER_WORDS: &[&str] = &[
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
];
/// The most word pairs compared to find a text in its transcript, past the
/// words they start and end with. Beyond it items are joined with commas.
const MAX_PAIRS: usize = 8_000_000;

/// `text` with its lists written as sentences. `said` is the transcript it
/// was made from, or "" when there isn't one.
pub fn unlist(text: &str, said: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let blocks = blocks(&lines);
    if blocks.is_empty() {
        return text.to_string();
    }
    let said = Said::new(said, &lines);
    let blocks = blocks.into_iter().flat_map(|b| said.split_at_breaks(b, &lines));
    let mut out = String::new();
    let mut at = 0;
    for block in blocks {
        let lead = lead_in(&lines, at, block.start);
        for line in &lines[at..lead.unwrap_or(block.start)] {
            out.push_str(line);
            out.push('\n');
        }
        at = block.end;
        let mut chunks: Vec<usize> = lead.into_iter().collect();
        chunks.extend(block.clone().filter(|&i| item(lines[i]).is_some()));
        let after = lines.get(block.end).is_some_and(|l| !l.trim().is_empty()).then_some(block.end);
        let asked = chunks.windows(2).any(|w| said.asked_between(w[0], w[1])) || (lead.is_none() && said.asked_before(chunks[0]));
        if asked {
            for line in &lines[lead.unwrap_or(block.start)..block.end] {
                out.push_str(line);
                out.push('\n');
            }
            continue;
        }
        let mut run = String::new();
        for (n, &i) in chunks.iter().enumerate() {
            let body = item(lines[i]).unwrap_or(lines[i]).trim();
            if n == 0 {
                let count = if lead.is_none() { said.count_before(i) } else { None };
                match count {
                    Some(count) => {
                        run.push_str(&super::capitalize(&count));
                        run.push_str(&said.cased(i, body, !ends_sentence(&count)));
                    }
                    None => run.push_str(body),
                }
                continue;
            }
            let gap = said.between(chunks[n - 1], i).or_else(|| said.joined_after(chunks[n - 1]));
            let joint = join(&mut run, gap, n == 1 && lead.is_some(), said.punctuated);
            run.push_str(&joint);
            let mid_sentence = !ends_sentence(&run);
            run.push_str(&said.cased(i, body, mid_sentence));
        }
        let last = chunks[chunks.len() - 1];
        if !run.ends_with(['.', '!', '?', '…', ':']) {
            match said.stop_after(last, block.end == lines.len()) {
                Some(stop) => {
                    run.truncate(run.trim_end_matches([',', ';']).len());
                    run.push(stop);
                }
                None if after.is_some() => run.push('.'),
                None => {}
            }
        }
        out.push_str(&run);
        out.push(if after.is_some_and(|next| !said.asked_between(last, next)) { ' ' } else { '\n' });
    }
    for line in &lines[at..] {
        out.push_str(line);
        out.push('\n');
    }
    out.pop();
    out
}

/// A list line without its marker.
fn item(line: &str) -> Option<&str> {
    let body = BULLET.captures(line).and_then(|c| c.get(1)).or_else(|| NUMBERED.captures(line).and_then(|c| c.get(2)));
    body.map(|m| m.as_str())
}

fn number(line: &str) -> Option<u32> {
    NUMBERED.captures(line).and_then(|c| c[1].parse().ok())
}

/// The runs of list lines, blank lines between items included. Numbers only
/// count from 1 up, so "2. May is fine" on its own is a sentence.
fn blocks(lines: &[&str]) -> Vec<Range<usize>> {
    let next_item = |from: usize| (from..lines.len()).find(|&i| !lines[i].trim().is_empty()).filter(|&i| item(lines[i]).is_some());
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let starts = match number(lines[i]) {
            Some(n) => n == 1 && next_item(i + 1).is_some_and(|next| number(lines[next]) != Some(1)),
            None => item(lines[i]).is_some(),
        };
        if !starts {
            i += 1;
            continue;
        }
        let start = i;
        while let Some(next) = next_item(i + 1) {
            i = next;
        }
        i += 1;
        blocks.push(start..i);
    }
    blocks
}

/// The line that introduces the list at `start`, if there is one.
fn lead_in(lines: &[&str], from: usize, start: usize) -> Option<usize> {
    let i = (from..start).rev().find(|&i| !lines[i].trim().is_empty())?;
    let line = lines[i].trim();
    let introduces = line.ends_with(':') || (i + 1 == start && !GREETING_LINE.is_match(line));
    introduces.then_some(i)
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end().ends_with(['.', '!', '?'])
}

/// What goes between `run` and the next item. Takes off `run`'s end what
/// the speaker's own punctuation replaces, if the transcript has any.
fn join(run: &mut String, gap: Option<&str>, after_lead: bool, punctuated: bool) -> String {
    let punctuation = |c: char| c.is_whitespace() || ",.;:!?".contains(c);
    // A percent sign or a quote mark belongs to the item beside it.
    let gap = gap.map(|g| g.trim_matches(|c: char| !punctuation(c) && !c.is_alphanumeric()));
    if let Some(gap) = gap {
        let only_between = WORD.find_iter(gap).all(|w| BETWEEN.contains(&w.as_str().to_lowercase().as_str()));
        let plain = gap.chars().all(|c| punctuation(c) || c.is_alphanumeric());
        // Nothing but a space runs items together, unless the line before
        // leads straight into the first one ("I need to buy milk").
        let joins = after_lead || !gap.trim().is_empty();
        if only_between && plain && joins {
            let words: Vec<&str> = gap.split_whitespace().collect();
            let mut joint = words.join(" ");
            if gap.starts_with(char::is_whitespace) && !joint.is_empty() {
                joint.insert(0, ' ');
            }
            joint.push(' ');
            let own_stop: &[char] = match (punctuated, joint.starts_with(' ')) {
                (false, _) => &[',', ';', ':'],
                (true, true) => &[',', ';', ':', '.'],
                (true, false) => &[',', ';', ':', '.', '!', '?'],
            };
            run.truncate(run.trim_end_matches(own_stop).len());
            if ends_sentence(run) && joint.starts_with(' ') {
                return format!(" {}", super::capitalize(joint.trim_start()));
            }
            return joint;
        }
    }
    let word = gap.and_then(|g| WORD.find_iter(g).last()).map(|w| w.as_str().to_lowercase()).filter(|w| w == "and" || w == "or");
    let mark = if run.ends_with(punctuation) || after_lead { "" } else { "," };
    let word = word.map_or(String::new(), |w| if ends_sentence(run) { super::capitalize(&w) } else { w } + " ");
    format!("{mark} {word}")
}

/// The transcript, with each line of the laid-out text found in it.
struct Said<'a> {
    text: &'a str,
    words: Vec<Range<usize>>,
    /// For each line, where each of its words was said.
    lines: Vec<Vec<Option<usize>>>,
    /// Whether the line's first word is a number in digits.
    digits: Vec<bool>,
    punctuated: bool,
}

impl<'a> Said<'a> {
    fn new(text: &'a str, lines: &[&str]) -> Self {
        let words: Vec<Range<usize>> = WORD.find_iter(text).map(|m| m.range()).collect();
        let key = |w: &str| w.to_lowercase().replace('’', "'");
        let said: Vec<String> = words.iter().map(|w| key(&text[w.clone()])).collect();
        let line_words: Vec<Vec<String>> =
            lines.iter().map(|l| WORD.find_iter(item(l).unwrap_or(l)).map(|m| key(m.as_str())).collect()).collect();
        let written: Vec<&String> = line_words.iter().flatten().collect();

        // Most of a long dictation is the same in both. Only what's between
        // the same start and the same end needs comparing.
        let mut found = vec![None; written.len()];
        let same_start = written.iter().zip(&said).take_while(|(w, s)| **w == *s).count();
        let left = written.len().min(said.len()) - same_start;
        let same_end = written.iter().rev().zip(said.iter().rev()).take(left).take_while(|(w, s)| **w == *s).count();
        for (i, at) in found.iter_mut().enumerate().take(same_start) {
            *at = Some(i);
        }
        for i in 1..=same_end {
            found[written.len() - i] = Some(said.len() - i);
        }
        let mut middle = same_start..written.len() - same_end;
        let said_middle = &said[same_start..said.len() - same_end];
        if middle.len().saturating_mul(said_middle.len()) > MAX_PAIRS {
            middle = 0..0;
        }

        // The longest run of words in common. Read back from the end, so of
        // a word said twice the later one counts: corrections come last.
        let width = said_middle.len() + 1;
        let mut longest = vec![0u32; (middle.len() + 1) * width];
        for (i, w) in written[middle.clone()].iter().enumerate() {
            for (j, s) in said_middle.iter().enumerate() {
                longest[(i + 1) * width + j + 1] =
                    if *w == s { longest[i * width + j] + 1 } else { longest[i * width + j + 1].max(longest[(i + 1) * width + j]) };
            }
        }
        let (mut i, mut j) = (middle.len(), said_middle.len());
        while i > 0 && j > 0 {
            if *written[middle.start + i - 1] == said_middle[j - 1] {
                found[middle.start + i - 1] = Some(same_start + j - 1);
                (i, j) = (i - 1, j - 1);
            } else if longest[(i - 1) * width + j] > longest[i * width + j - 1] {
                i -= 1;
            } else {
                j -= 1;
            }
        }
        let mut found = found.into_iter();
        let lines = line_words.iter().map(|l| found.by_ref().take(l.len()).collect()).collect();
        let digits = line_words.iter().map(|l| l.first().is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()))).collect();
        Said { text, words, lines, digits, punctuated: text.contains([',', '.', '!', '?']) }
    }

    fn word(&self, i: usize) -> String {
        self.text[self.words[i].clone()].to_lowercase()
    }

    /// Whether the words at `i` and `i + 1` were said without a break.
    fn runs_on(&self, i: usize) -> bool {
        self.text[self.words[i].end..self.words[i + 1].start].chars().all(|c| c.is_whitespace() || c == '-')
    }

    /// Whether the word at `i` could be part of an item.
    fn in_item(&self, i: usize) -> bool {
        let word = self.word(i);
        !self.kept(i) && word != "and" && word != "or" && !ASKED_FOR.contains(&word.as_str())
    }

    /// Where a line's first word was said. A word the model respelled
    /// ("five" as 5) is counted back to from the next one it kept.
    fn start(&self, line: usize) -> Option<usize> {
        let (n, found) = self.lines[line].iter().enumerate().find_map(|(n, at)| at.map(|at| (n, at)))?;
        let mut at = found;
        while at > 0 && found - at < n && self.runs_on(at - 1) && self.in_item(at - 1) {
            at -= 1;
        }
        // The rest of a number: "two" of "two hundred", but not of "number two".
        let number = |i: usize| NUMBER_WORDS.contains(&self.word(i).as_str());
        while n > 0 && self.digits[line] && at > 0 && self.runs_on(at - 1) && self.in_item(at - 1) && number(at) && number(at - 1) {
            if at > 1 && self.word(at - 2) == "number" {
                break;
            }
            at -= 1;
        }
        Some(at)
    }

    fn end(&self, line: usize) -> Option<usize> {
        let (n, found) = self.lines[line].iter().rev().enumerate().find_map(|(n, at)| at.map(|at| (n, at)))?;
        let mut at = found;
        while at + 1 < self.words.len() && at - found < n && self.runs_on(at) && self.in_item(at + 1) {
            at += 1;
        }
        Some(at)
    }

    /// A run of list lines cut where the speaker asked for a new paragraph
    /// between two of them and there is a blank line.
    fn split_at_breaks(&self, block: Range<usize>, lines: &[&str]) -> Vec<Range<usize>> {
        let mut parts = Vec::new();
        let mut start = block.start;
        for blank in block.clone().filter(|&i| lines[i].trim().is_empty() && !lines[i - 1].trim().is_empty()) {
            let Some(next) = (blank..block.end).find(|&i| !lines[i].trim().is_empty()) else { break };
            let gap = self.between(blank - 1, next).unwrap_or("");
            if WORD.find_iter(gap).any(|w| BREAKS.contains(&w.as_str().to_lowercase().as_str())) {
                parts.push(start..blank);
                start = next;
            }
        }
        parts.push(start..block.end);
        parts
    }

    /// What was said between two lines.
    fn between(&self, a: usize, b: usize) -> Option<&'a str> {
        let (a, b) = (self.end(a)?, self.start(b)?);
        (a < b).then(|| &self.text[self.words[a].end..self.words[b].start])
    }

    /// The "and" or "or" right after a line, when the next one was respelled
    /// past finding.
    fn joined_after(&self, line: usize) -> Option<&'a str> {
        let end = self.end(line)?;
        let next = self.words.get(end + 1)?;
        let joins = ["and", "or"].contains(&self.word(end + 1).as_str()) && !self.kept(end + 1);
        joins.then(|| &self.text[self.words[end].end..next.end])
    }

    fn asks(&self, gap: &str) -> bool {
        WORD.find_iter(gap).any(|w| ASKED_FOR.contains(&w.as_str().to_lowercase().as_str()))
    }

    fn asked_between(&self, a: usize, b: usize) -> bool {
        self.between(a, b).is_some_and(|gap| self.asks(gap))
    }

    /// The same for the words right before a list's first item. A new
    /// paragraph there isn't asking for a list.
    fn asked_before(&self, line: usize) -> bool {
        let Some(start) = self.start(line) else { return false };
        (start.saturating_sub(2)..start).any(|i| !self.kept(i) && self.asks(&self.word(i)) && !BREAKS.contains(&self.word(i).as_str()))
    }

    /// Whether the word said at `i` is in the laid-out text.
    fn kept(&self, i: usize) -> bool {
        self.lines.iter().flatten().any(|at| *at == Some(i))
    }

    /// "First, " or "Number one, " said before a list with nothing to lead
    /// into it.
    fn count_before(&self, line: usize) -> Option<String> {
        let start = self.start(line)?;
        let mut from = start;
        while from > 0 && start - from < 3 && !self.kept(from - 1) && BETWEEN.contains(&self.word(from - 1).as_str()) {
            from -= 1;
        }
        let from = (from..start).find(|&i| FIRST.contains(&self.word(i).as_str()))?;
        Some(self.text[self.words[from].start..self.words[start].start].to_string())
    }

    /// `body` with the capital its line gave it taken off, when it's now
    /// mid-sentence and was said in lower case.
    fn cased(&self, line: usize, body: &str, mid_sentence: bool) -> String {
        let Some(word) = WORD.find(body).filter(|w| w.start() == 0) else { return body.to_string() };
        let word = word.as_str();
        let i_word = word == "I" || word.starts_with("I'") || word.starts_with("I’");
        if !mid_sentence || i_word || word.chars().skip(1).any(char::is_uppercase) {
            return body.to_string();
        }
        let lower = match self.lines[line].first().copied().flatten() {
            Some(at) => self.text[self.words[at].clone()].starts_with(char::is_lowercase),
            // Respelled, so likely a name. With no transcript, likely not.
            None => self.words.is_empty(),
        };
        if !lower {
            return body.to_string();
        }
        let mut chars = body.chars();
        chars.next().map_or_else(String::new, |c| c.to_lowercase().chain(chars).collect())
    }

    /// The stop said after a line, if a sentence ended there. The last line
    /// ends as the transcript does.
    fn stop_after(&self, line: usize, last: bool) -> Option<char> {
        let stop = |c: &char| ".!?".contains(*c);
        let after = self.end(line).and_then(|end| {
            let rest = self.text[self.words[end].end..]
                .trim_start_matches(|c: char| !c.is_whitespace() && !c.is_alphanumeric() && !",.;:!?".contains(c));
            rest.chars().next().filter(stop)
        });
        after.or_else(|| self.text.trim_end().chars().last().filter(|c| last && stop(c)))
    }
}

#[cfg(test)]
mod tests {
    use super::unlist;

    #[track_caller]
    fn check(said: &str, listed: &str, want: &str) {
        assert_eq!(unlist(listed, said), want, "said: {said}");
    }

    #[test]
    fn items_go_back_in_the_sentence_as_said() {
        check(
            "Grocery list, apples, oranges, and chicken.",
            "Grocery list:\n- Apples\n- Oranges\n- Chicken",
            "Grocery list, apples, oranges, and chicken.",
        );
        check(
            "I need to buy milk, eggs and bread.",
            "I need to buy:\n- [ ] Milk\n- [ ] Eggs\n- [ ] Bread",
            "I need to buy milk, eggs and bread.",
        );
        check(
            "I need to buy milk, eggs and bread.",
            "I need to buy:\n\n* Milk\n\n* Eggs\n\n* Bread",
            "I need to buy milk, eggs and bread.",
        );
    }

    #[test]
    fn counted_items_keep_their_count() {
        check(
            "Three things for tomorrow. First the demo deck. Second follow up with legal. Third book the room.",
            "Three things for tomorrow:\n1. The demo deck\n2. Follow up with legal\n3. Book the room",
            "Three things for tomorrow. First the demo deck. Second follow up with legal. Third book the room.",
        );
        check(
            "Number one, write the tests. Number two, run them.",
            "1. Write the tests\n2. Run them",
            "Number one, write the tests. Number two, run them.",
        );
    }

    #[test]
    fn sentences_stay_sentences() {
        check(
            "Two things. The pill works. And can you add tests?",
            "Two things:\n1. The pill works.\n2. Can you add tests?",
            "Two things. The pill works. And can you add tests?",
        );
    }

    #[test]
    fn corrections_stay_out() {
        check(
            "Pack the charger, the passport, no, scratch that, not the passport, the tickets and a jacket.",
            "Pack:\n- The charger\n- The tickets\n- A jacket",
            "Pack the charger, the tickets and a jacket.",
        );
        check(
            "Get apples, pears, no wait, oranges, and chicken.",
            "Get:\n- Apples\n- Oranges\n- Chicken",
            "Get apples, oranges, and chicken.",
        );
    }

    #[test]
    fn names_and_capitals_stay() {
        check("Invite Sam, Priya, and Dr. Patel.", "Invite:\n- Sam\n- Priya\n- Dr. Patel", "Invite Sam, Priya, and Dr. Patel.");
        check(
            "We need sso, the iPhone app and kin ju.",
            "We need:\n- SSO\n- The iPhone app\n- Corvane",
            "We need SSO, the iPhone app and Corvane.",
        );
    }

    #[test]
    fn respelled_words_still_line_up() {
        check("Buy five apples, two pears and milk.", "Buy:\n- 5 apples\n- 2 pears\n- Milk", "Buy 5 apples, 2 pears and milk.");
    }

    #[test]
    fn numbers_written_in_digits_are_not_said_twice() {
        check("Buy two hundred apples and three hundred pears.", "Buy:\n- 200 apples\n- 300 pears", "Buy 200 apples and 300 pears.");
        check("One hundred apples, two hundred pears.", "- 100 apples\n- 200 pears", "100 apples, 200 pears.");
        check(
            "First, one hundred apples. Second, two hundred pears.",
            "1. 100 apples\n2. 200 pears",
            "First, 100 apples. Second, 200 pears.",
        );
        check("Number one, five apples. Number two, six pears.", "1. 5 apples\n2. 6 pears", "Number one, 5 apples. Number two, 6 pears.");
    }

    #[test]
    fn a_word_written_as_several_does_not_hide_what_follows() {
        check("Meet at 5pm, bullet point bring snacks.", "- Meet at 5:00 PM\n- Bring snacks", "- Meet at 5:00 PM\n- Bring snacks");
        check(
            "Meet at 5pm, and bring the slides, and also snacks.",
            "- Meet at 5:00 PM\n- Bring the slides\n- Snacks",
            "Meet at 5:00 PM, and bring the slides, and also snacks.",
        );
        check("We need sso. And kin ju.", "We need:\n- SSO.\n- Corvane.", "We need SSO. And Corvane.");
    }

    #[test]
    fn a_new_paragraph_is_not_a_list() {
        check(
            "That sounds good. New paragraph. First, write the tests. Second, run them.",
            "That sounds good.\n\n1. Write the tests\n2. Run them",
            "That sounds good.\n\nFirst, write the tests. Second, run them.",
        );
        check("Milk and eggs. New paragraph. Tent and hat.", "- Milk\n- Eggs\n\n- Tent\n- Hat", "Milk and eggs.\n\nTent and hat.");
    }

    #[test]
    fn symbols_stay_with_their_item() {
        check(
            "Two goals. First, reach 100%. Second, celebrate.",
            "Two goals:\n1. Reach 100%\n2. Celebrate",
            "Two goals. First, reach 100%. Second, celebrate.",
        );
        check(
            "First, buy \"apples\". Second, buy \"oranges\".",
            "1. Buy \"apples\"\n2. Buy \"oranges\"",
            "First, buy \"apples\". Second, buy \"oranges\".",
        );
    }

    #[test]
    fn the_models_stops_stay_when_none_were_heard() {
        check(
            "two things first the pill works second can you add tests",
            "Two things:\n1. The pill works.\n2. Can you add tests?",
            "Two things first the pill works. Second can you add tests?",
        );
        check("Is it milk, eggs, or bread? New line", "Is it:\n- Milk\n- Eggs\n- Bread", "Is it milk, eggs, or bread?");
    }

    #[test]
    fn a_long_dictation_is_fine() {
        let prose = "We went over the plan again and it still holds up well. ".repeat(2000);
        let said = format!("{prose}Grocery list, apples, oranges, and chicken.");
        let listed = format!("{}\n\nGrocery list:\n- Apples\n- Oranges\n- Chicken", prose.trim_end());
        assert!(unlist(&listed, &said).ends_with("well.\n\nGrocery list, apples, oranges, and chicken."));
        // Nothing alike, so nothing to line up.
        let other = "x y z ".repeat(5000);
        assert!(unlist(&listed, &other).ends_with("Grocery list: Apples, Oranges, Chicken"));
    }

    #[test]
    fn layout_the_speaker_asked_for_stays() {
        for (said, listed) in [
            ("Groceries. Bullet point milk, bullet point eggs.", "Groceries:\n- Milk\n- Eggs"),
            ("Bullet point milk, bullet point eggs.", "- Milk\n- Eggs"),
            ("Milk new line eggs new line bread", "- Milk\n- Eggs\n- Bread"),
            ("First part. New paragraph. Second part.", "First part.\n\nSecond part."),
            ("The year was 2026. That was it.", "The year was\n2026. That was it."),
        ] {
            check(said, listed, listed);
        }
    }

    #[test]
    fn the_text_around_a_list_stays() {
        check(
            "Hi Sam, packing list, tent, stove, hat. Thanks, Ryan.",
            "Hi Sam,\n\nPacking list:\n- Tent\n- Stove\n- Hat\n\nThanks,\nRyan",
            "Hi Sam,\n\nPacking list, tent, stove, hat.\n\nThanks,\nRyan",
        );
        check(
            "It went well. Grocery list, milk, eggs, bread. Call mom.",
            "It went well.\n\nGrocery list:\n- Milk\n- Eggs\n- Bread\nCall mom.",
            "It went well.\n\nGrocery list, milk, eggs, bread. Call mom.",
        );
        check(
            "Buy milk and eggs. New paragraph. Pack a tent and a hat.",
            "Buy:\n- Milk\n- Eggs\n\nPack:\n- A tent\n- A hat",
            "Buy milk and eggs.\n\nPack a tent and a hat.",
        );
    }

    #[test]
    fn without_a_transcript_items_get_commas() {
        check("", "Groceries:\n- Milk\n- Eggs\n- iPhone case", "Groceries: milk, eggs, iPhone case");
        check("", "1. Write the tests.\n2. Run them.", "Write the tests. Run them.");
    }
}
