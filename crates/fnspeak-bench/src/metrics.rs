// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Scoring. Every metric works on plain text so transcripts from other
//! tools (other dictation apps, macOS dictation) can be scored the same way.

/// Lowercase words with punctuation stripped, for word error rate.
pub fn normalize_words(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '(' | ')'))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Word-level edit distance between reference and hypothesis.
pub fn word_errors(reference: &str, hypothesis: &str) -> (usize, usize) {
    let r = normalize_words(reference);
    let h = normalize_words(hypothesis);
    let mut prev: Vec<usize> = (0..=h.len()).collect();
    for i in 1..=r.len() {
        let mut cur = vec![i; h.len() + 1];
        for j in 1..=h.len() {
            let sub = prev[j - 1] + usize::from(r[i - 1] != h[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    (prev[h.len()], r.len())
}

/// Did each expected term appear spelled exactly right (case-sensitive)?
pub fn terms_correct(hypothesis: &str, terms: &[String]) -> usize {
    terms.iter().filter(|t| contains_word(hypothesis, t)).count()
}

/// (passed, total) over a clip's checks: each expected term must appear
/// exactly (whole word, case-sensitive, layout included), and each avoid
/// string must not appear anywhere.
pub fn checks_passed(hypothesis: &str, terms: &[String], avoid: &[String]) -> (usize, usize) {
    let present = terms.iter().filter(|t| contains_edge(hypothesis, t)).count();
    let passed = present + avoid.iter().filter(|a| !hypothesis.contains(a.as_str())).count();
    (passed, terms.len() + avoid.len())
}

/// Same text once runs of spaces and tabs are collapsed and the ends are
/// trimmed. Newlines are significant, so layout differences still count.
pub fn exact(reference: &str, hypothesis: &str) -> bool {
    fn squash(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut in_gap = false;
        for c in s.chars() {
            if c == ' ' || c == '\t' {
                if !in_gap {
                    out.push(' ');
                }
                in_gap = true;
            } else {
                out.push(c);
                in_gap = false;
            }
        }
        out.trim().to_string()
    }
    squash(reference) == squash(hypothesis)
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(i, _)| {
        let before = haystack[..i].chars().next_back();
        let after = haystack[i + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// Like [`contains_word`], but a boundary is only needed where the term
/// itself starts or ends with a letter or digit, so a layout term such as
/// "Hi Sam,\n\n" can sit right against the next word.
fn contains_edge(haystack: &str, needle: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    haystack.match_indices(needle).any(|(i, _)| {
        let before = haystack[..i].chars().next_back();
        let after = haystack[i + needle.len()..].chars().next();
        !(edge(needle.chars().next()) && edge(before)) && !(edge(needle.chars().next_back()) && edge(after))
    })
}

const FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "uhm", "er", "erm", "ah", "hmm", "mm"];
const FILLER_PHRASES: &[&str] = &["you know", "i mean", "sort of", "kind of"];

/// Filler words left in the text. Phrases only count when the reference
/// doesn't use them on purpose.
pub fn fillers_left(reference: &str, hypothesis: &str) -> usize {
    let words = normalize_words(hypothesis);
    let single = words.iter().filter(|w| FILLERS.contains(&w.as_str())).count();
    let joined = words.join(" ");
    let reference = normalize_words(reference).join(" ");
    let phrases: usize = FILLER_PHRASES.iter().map(|p| joined.matches(p).count().saturating_sub(reference.matches(p).count())).sum();
    single + phrases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wer() {
        assert_eq!(word_errors("Send it to Priya.", "send it to priya"), (0, 4));
        assert_eq!(word_errors("Send it to Priya.", "send it to Sam"), (1, 4));
        assert_eq!(word_errors("a b c", ""), (3, 3));
        assert_eq!(word_errors("a b", "a x b"), (1, 2));
    }

    #[test]
    fn terms_are_case_sensitive_whole_words() {
        let terms = vec!["Corvane".to_string(), "Priya Raman".to_string()];
        assert_eq!(terms_correct("ship Corvane to Priya Raman", &terms), 2);
        assert_eq!(terms_correct("ship corvane to Priya Ramanujan", &terms), 0);
    }

    #[test]
    fn checks_count_terms_and_avoids() {
        assert_eq!(checks_passed("a\nb", &["a\nb".into()], &["x".into()]), (2, 2));
        assert_eq!(checks_passed("ab.", &["ab".into()], &["ab.".into()]), (1, 2));
        assert_eq!(checks_passed("zz", &["ab".into()], &[]), (0, 1));
        assert_eq!(checks_passed("anything", &[], &[]), (0, 0));
    }

    #[test]
    fn exact_ignores_space_runs_but_not_newlines() {
        assert!(exact("a b\nc", "  a   b\nc "));
        assert!(exact("a\tb", "a b"));
        assert!(!exact("a\nb", "a b"));
        assert!(!exact("a\n\nb", "a\nb"));
        assert!(!exact("Hello", "hello"));
    }

    #[test]
    fn counts_fillers() {
        assert_eq!(fillers_left("ship it", "um ship it uh"), 2);
        assert_eq!(fillers_left("you know the drill", "you know the drill"), 0);
        assert_eq!(fillers_left("ship it", "you know ship it"), 1);
    }

    #[test]
    fn layout_terms_can_touch_the_next_word() {
        let terms = vec!["Hi Sam,\n\n".to_string(), "Corvane".to_string()];
        assert_eq!(checks_passed("Hi Sam,\n\nThanks for Corvane", &terms, &[]), (2, 2));
        assert_eq!(checks_passed("Hi Sam,\n\nThanks for Corvanes", &terms, &[]), (1, 2));
    }
}
