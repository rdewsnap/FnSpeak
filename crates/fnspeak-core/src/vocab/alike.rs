// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Words that sound the same and are both real: "wood" and "would", "mic"
//! and "Mike". A recogniser picks between them by guesswork, so swapping
//! one for the other is a fix to what was heard, not a change of words.

use rphonetic::DoubleMetaphone;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Word → the set it belongs to. A hand-kept list: a wrong entry lets a
/// cleanup model swap two words that don't sound alike, so it only holds
/// pairs nobody would argue with, plus a few a recogniser mixes up all
/// the time ("then" and "than").
fn sets() -> &'static HashMap<&'static str, usize> {
    static SETS: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    SETS.get_or_init(|| {
        let mut out = HashMap::new();
        for (i, line) in include_str!("homophones.txt").lines().enumerate() {
            for word in line.split_whitespace() {
                out.insert(word, i);
            }
        }
        out
    })
}

/// Both words are in the list, in the same set. Takes lowercase words.
pub fn listed(a: &str, b: &str) -> bool {
    a != b && sets().get(a).is_some_and(|set| sets().get(b) == Some(set))
}

/// The word is in the list at all, so it is a real word or name.
pub fn is_listed(word: &str) -> bool {
    sets().contains_key(word)
}

/// Looser than the list, for a fix the user made themselves: the same
/// consonants in the same order, and spelled much alike. "ship" and "shop"
/// pass, which is too loose to let a model swap unasked.
pub fn close(a: &str, b: &str) -> bool {
    if a == b || a.chars().count() < 2 || b.chars().count() < 2 {
        return false;
    }
    if listed(a, b) {
        return true;
    }
    let (al, bl) = (a.chars().count() as f64, b.chars().count() as f64);
    if al.min(bl) / al.max(bl) < 0.6 || strsim::jaro_winkler(a, b) < 0.75 {
        return false;
    }
    let dm = DoubleMetaphone::new(None);
    let (ac, bc) = (dm.double_metaphone(&super::for_sound(a)), dm.double_metaphone(&super::for_sound(b)));
    !ac.primary().is_empty() && ac.primary() == bc.primary()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_pairs_words_within_a_set() {
        assert!(listed("wood", "would"));
        assert!(listed("mike", "mic"));
        assert!(listed("too", "two"));
        assert!(!listed("wood", "wood"));
        assert!(!listed("wood", "weather"));
        assert!(!listed("ship", "shop"));
    }

    #[test]
    fn a_word_is_in_one_set_only() {
        let mut seen = std::collections::HashSet::new();
        for word in include_str!("homophones.txt").split_whitespace() {
            assert!(seen.insert(word), "{word} is listed twice");
            assert_eq!(word, word.to_lowercase());
        }
    }

    #[test]
    fn close_is_for_the_users_own_fixes() {
        assert!(close("ship", "shop"));
        assert!(close("mike", "mic"));
        assert!(!close("ship", "boat"));
        assert!(!close("friday", "monday"));
    }
}
