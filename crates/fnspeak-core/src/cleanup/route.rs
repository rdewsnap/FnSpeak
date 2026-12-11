// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Route by difficulty. Most dictations have no self-corrections at all, only
//! fillers and punctuation, so they can go to a cheaper, faster model. Only
//! dictations with correction cues or repeated sentences need the heavy one.

use super::{Cleaner, CleanupError, CleanupRequest, Llm};
use regex::Regex;
use std::sync::LazyLock;

static REPAIR_CUES: LazyLock<Regex> = LazyLock::new(|| {
    // The speech model punctuates as it hears: "no wait" usually arrives as
    // "No, wait" or "No. Wait", so those cues allow punctuation in between.
    Regex::new(
        r"(?ix)\b(
            actually | no[,.!]?\s+wait | wait[,.!]?\s+no | scratch\s+that | i\s+mean | instead |
            sorry | or[,]?\s+rather | make\s+that | let\s+me\s+rephrase | correction |
            not\s+\w+[,]?\s+but | never\s*mind | delete\s+that | change\s+that\s+to
        )\b",
    )
    .unwrap()
});

/// Cues that are everyday words in the middle of a clause ("Wait for me",
/// "I can't wait", "change it to match") and only take something back when
/// they open one: "Tuesday, wait, Wednesday", "at three. Change it to
/// four", "Sam, I meant Priya". "Oops" is a cue anywhere.
static CLAUSE_REPAIR_CUES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)
        [,.;:!?] \s* (?: wait [,.!] | change \s+ (?:it|that) \s+ to \b )
        | \b (?: oops | whoops ) \b",
    )
    .unwrap()
});

/// "I meant" opening a clause, and the word after it. "I meant to call"
/// opens plenty of sentences that correct nothing.
static I_MEANT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[,.;:!?]\s*i\s+meant\b(?:\s+(\w+))?").unwrap());

/// "Oh wait", with or without its comma, and the word after it. "Oh wait
/// for me" asks someone to.
static OH_WAIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\boh[,.]*\s+wait\b(?:\s+(\w+))?").unwrap());

const STAY: &[&str] = &["for", "until", "till", "to", "here", "there", "on"];

/// Does this dictation need whole-utterance repair?
pub fn needs_repair(text: &str) -> bool {
    REPAIR_CUES.is_match(text)
        || CLAUSE_REPAIR_CUES.is_match(text)
        || I_MEANT.captures_iter(text).any(|c| !c.get(1).is_some_and(|w| w.as_str().eq_ignore_ascii_case("to")))
        || OH_WAIT.captures_iter(text).any(|c| !c.get(1).is_some_and(|w| STAY.contains(&w.as_str().to_lowercase().as_str())))
        || has_repeated_sentence(text)
}

/// Where a text's correction cues are.
pub(super) fn correction_cues(text: &str) -> Vec<std::ops::Range<usize>> {
    let plain = REPAIR_CUES.find_iter(text).chain(CLAUSE_REPAIR_CUES.find_iter(text)).map(|m| m.range());
    // These two have the word after them in the match.
    let cut = |c: regex::Captures<'_>| {
        let all = c.get(0)?.range();
        Some((all.start..c.get(1).map_or(all.end, |w| w.start()), c.get(1).map_or(String::new(), |w| w.as_str().to_lowercase())))
    };
    let meant = I_MEANT.captures_iter(text).filter_map(cut).filter(|(_, next)| next != "to").map(|(at, _)| at);
    let oh_wait = OH_WAIT.captures_iter(text).filter_map(cut).filter(|(_, next)| !STAY.contains(&next.as_str())).map(|(at, _)| at);
    plain.chain(meant).chain(oh_wait).collect()
}

/// "The build is failing because. The build is failing because the cache…"
pub(crate) fn has_repeated_sentence(text: &str) -> bool {
    const LEAD_INS: &[&str] = &["so", "and", "but", "well", "okay", "ok", "um", "uh", "like"];
    let sentences: Vec<String> = text
        .split(['.', '?', '!', ','])
        .map(|s| {
            let words: Vec<String> = s.split_whitespace().map(str::to_lowercase).collect();
            let skip = words.iter().take_while(|w| LEAD_INS.contains(&w.as_str())).count();
            words[skip..].join(" ")
        })
        .filter(|s| s.split(' ').count() >= 3)
        .collect();
    sentences.windows(2).any(|pair| {
        let (a, b) = (&pair[0], &pair[1]);
        a.starts_with(b.as_str()) || b.starts_with(a.as_str()) || strsim::normalized_levenshtein(a, b) > 0.75
    })
}

/// Light model for easy dictations, heavy model for repairs.
pub struct RoutedCleaner {
    pub light: Box<dyn Cleaner>,
    pub heavy: Box<dyn Cleaner>,
}

impl Cleaner for RoutedCleaner {
    fn name(&self) -> String {
        format!("routed({} | {})", self.light.name(), self.heavy.name())
    }

    fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        if needs_repair(req.transcript) {
            self.heavy.clean(req)
        } else {
            self.light.clean(req)
        }
    }

    fn llm(&self) -> Option<Box<dyn Llm>> {
        self.heavy.llm()
    }

    fn fork(&self) -> Option<Box<dyn Cleaner>> {
        Some(Box::new(RoutedCleaner { light: self.light.fork()?, heavy: self.heavy.fork()? }))
    }
}

#[cfg(test)]
mod tests {
    use super::needs_repair;

    #[test]
    fn detects_correction_cues() {
        assert!(needs_repair("Send it to Sam. Actually, send it to Priya instead."));
        assert!(needs_repair("meet at 3, no wait, 4"));
        assert!(needs_repair("Let's meet on Thursday. No, wait, Friday, at the usual place."));
        assert!(needs_repair("Call it at nine. Wait, no, ten."));
        assert!(needs_repair("Buy milk. Scratch that."));
        assert!(needs_repair("it's not Tuesday, but Wednesday"));
    }

    #[test]
    fn detects_corrections_that_open_a_clause() {
        assert!(needs_repair("Send it Tuesday, wait, Wednesday."));
        assert!(needs_repair("Roll back to version 2.3. Wait, version 2.2"));
        assert!(needs_repair("The meeting is at three, change it to four."));
        assert!(needs_repair("We meet at 3 o'clock. Change it to 4 o'clock."));
        assert!(needs_repair("Tell Sam, oops, I meant Priya, about the launch."));
        assert!(needs_repair("Installed on Friday. Whoops, Saturday."));
        assert!(needs_repair("Tell Sam, I meant Priya, about the launch."));
        assert!(needs_repair("Use the overall schematic. And...oh wait, not the schematic."));
        assert!(needs_repair("send it to Sam oh wait send it to Priya"));
    }

    #[test]
    fn wait_change_and_meant_as_ordinary_words_stay_light() {
        assert!(!needs_repair("Wait for me at the door."));
        assert!(!needs_repair("We need to change it to match the spec."));
        assert!(!needs_repair("I can't wait."));
        assert!(!needs_repair("I meant to call you yesterday."));
        assert!(!needs_repair("Hi Sam. I meant to ask about the launch."));
        assert!(!needs_repair("Please wait, the build is still running."));
        assert!(!needs_repair("Oh wait for me at the door."));
        assert!(!needs_repair("Oh wait until you see it."));
        assert!(!needs_repair("Oh, wait to merge this and do not force push."));
        assert!(!needs_repair("Oh wait here."));
    }

    #[test]
    fn detects_repeated_sentences() {
        assert!(needs_repair("So the build is failing because, the build is failing because the cache key is wrong"));
    }

    #[test]
    fn easy_dictations_stay_light() {
        assert!(!needs_repair("um so I think we should ship on Friday"));
        assert!(!needs_repair("Thanks for the update, looks good to me."));
        assert!(!needs_repair("The tests pass. The build is green. The deploy is done."));
    }
}
