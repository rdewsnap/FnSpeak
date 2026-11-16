//! The second cleanup layer: a language model that removes judgment-call
//! fillers and repairs self-corrections across the whole dictation.
//!
//! Every backend gets the same prompt, and every result passes through [`guardrail`] before it's
//! trusted. Anything that fails falls back to the rule-based filter output.

mod cloud;
mod fnspeak;
mod local;
mod prompt;
mod route;
mod skip;

pub use cloud::{AnthropicCleaner, OpenAiCompatCleaner};
pub use fnspeak::FnSpeakCleaner;
pub use local::{LlamaServer, LocalCleaner, LocalConfig};
pub use prompt::{build_user_message, SYSTEM_PROMPT};
pub use route::{needs_repair, RoutedCleaner};
pub use skip::needs_model;

use crate::context::DictationContext;
use crate::vocab::Suggestion;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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
}

pub trait Cleaner: Send {
    fn name(&self) -> String;
    fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError>;

    /// The model behind this cleaner, for longer free-form jobs like meeting
    /// summaries. None for cleaners that can't take arbitrary prompts.
    fn llm(&self) -> Option<Box<dyn Llm>> {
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
    "a", "an", "the", "and", "or", "but", "to", "of", "in", "on", "for", "with", "is", "are", "was", "were",
    "be", "it", "that", "this", "i", "we", "you", "he", "she", "they", "s", "t", "m", "re", "ve", "ll", "d",
    "not", "do", "does", "am", "will", "would", "can", "as", "at", "by", "so", "if", "then", "also",
];

/// Words a cleanup model may drop without being asked: fillers, the words
/// that open a spoken sentence, and words that become a symbol or an
/// abbreviation once written down.
const DROPPABLE_WORDS: &[&str] = &[
    "um", "uh", "er", "erm", "hmm", "mm", "ah", "oh", "like", "you", "know", "mean", "sort", "kind", "kinda", "sorta",
    "basically", "literally", "something", "whatever", "anyway", "anyways", "so", "well", "okay", "ok", "yeah", "yep",
    "yes", "alright", "right", "now", "look", "hey", "just", "percent", "dollar", "dollars", "degree", "degrees",
    "plus", "minus", "point", "clock", "mister", "missus", "doctor", "versus", "et", "cetera", "etcetera",
];

/// Spoken numbers, which come back as digits.
const NUMBER_WORDS: &[&str] = &[
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty", "thirty", "forty",
    "fifty", "sixty", "seventy", "eighty", "ninety", "hundred", "thousand", "million", "billion", "first", "second",
    "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh", "twelfth", "twentieth",
    "thirtieth", "half", "quarter",
];

/// Words the speaker said that are missing from the output, leaving out the
/// ones any cleanup may drop. A word counts as kept if the output has it,
/// has a respelling of it ("Rahman" → "Raman") or has it merged into a
/// longer word ("kin ju" → "Corvane").
fn dropped_words(input_words: &[String], output_words: &[String]) -> Vec<String> {
    let output: HashSet<&str> = output_words.iter().map(String::as_str).collect();
    let joined: String = output_words.concat();
    let has_digits = joined.chars().any(|c| c.is_ascii_digit());
    let mut dropped: Vec<String> = Vec::new();
    for word in input_words {
        let w = word.as_str();
        let free = w.chars().count() < 2
            || GLUE_WORDS.contains(&w)
            || DROPPABLE_WORDS.contains(&w)
            || (has_digits && (NUMBER_WORDS.contains(&w) || w.chars().all(|c| c.is_ascii_digit())));
        let kept = || output.contains(w) || joined.contains(w) || output.iter().any(|o| strsim::jaro_winkler(o, w) >= 0.85);
        if !free && !kept() && !dropped.contains(word) {
            dropped.push(word.clone());
        }
    }
    dropped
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
pub fn guardrail(input: &str, output: &str, vocabulary: &[String]) -> Result<(), CleanupError> {
    let output = output.trim();
    let input_words = words(input);
    let output_words = words(output);

    if output.is_empty() {
        return if input_words.len() <= 3 {
            Ok(())
        } else {
            Err(CleanupError::Rejected("empty output for a non-trivial dictation".into()))
        };
    }
    if output.chars().count() > input.chars().count() * 3 / 2 + 40 {
        return Err(CleanupError::Rejected("output much longer than the dictation".into()));
    }

    let known: HashSet<String> = input_words
        .iter()
        .cloned()
        .chain(vocabulary.iter().flat_map(|t| words(t)))
        .chain(GLUE_WORDS.iter().map(|w| w.to_string()))
        .collect();
    // Vocabulary fixes can merge spoken pieces ("kin ju" → "Corvane").
    let joined_input: String = input_words.concat();

    let novel: Vec<&String> = output_words
        .iter()
        .filter(|w| !known.contains(*w) && !w.chars().all(|c| c.is_ascii_digit()) && !joined_input.contains(w.as_str()))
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

    // Spoken punctuation and symbols ("new line", "underscore") turn into
    // characters, so their words are expected to go.
    let may_cut = needs_repair(input) || skip::FORMAT_CUES.is_match(input) || skip::CODE_CUES.is_match(input);
    if !may_cut {
        let dropped = dropped_words(&input_words, &output_words);
        // A misheard word swapped for the vocabulary term it was ("Tori" →
        // "Tauri") leaves the output one word the speaker "said" short.
        let said: HashSet<&String> = input_words.iter().collect();
        let terms: HashSet<String> = vocabulary.iter().flat_map(|t| words(t)).collect();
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
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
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
    fn guardrail_accepts_vocab_merges() {
        assert!(guardrail("push the kin ju build", "Push the Corvane build.", &[]).is_ok());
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
        let fixed = "I moved the Tessaly landing page off of Tauri.";
        assert!(guardrail("I moved the varescent landing page off of Tori.", fixed, &["Tessaly".into(), "Tauri".into()]).is_ok());
        // Stutters.
        assert!(guardrail("I I think the the build is fine", "I think the build is fine.", &[]).is_ok());
        // Spoken formatting and, in code, spoken symbols.
        assert!(guardrail("Thanks for the help. New paragraph. See you Monday.", "Thanks for the help.\n\nSee you Monday.", &[]).is_ok());
        assert!(guardrail("rename the function to parse underscore config", "Rename the function to parse_config.", &[]).is_ok());
        // A correction: taking words out is the point.
        assert!(guardrail("Let's meet at three, no wait, four, in the big room.", "Let's meet at four in the big room.", &[]).is_ok());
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
        let vocab = vec!["Priya Raman".to_string(), "Brindle Ashdown".to_string()];
        assert_eq!(trim_expanded_terms("send it to priya", "Send it to Priya Raman.", &vocab), "Send it to Priya.");
        assert_eq!(trim_expanded_terms("ask priya raman", "Ask Priya Raman.", &vocab), "Ask Priya Raman.");
        assert_eq!(trim_expanded_terms("ask Priya Rahman", "Ask Priya Raman.", &vocab), "Ask Priya Raman.");
        assert_eq!(trim_expanded_terms("the brindle ashdown repo", "The Brindle Ashdown repo.", &vocab), "The Brindle Ashdown repo.");
    }

    #[test]
    fn tidy_strips_wrappers() {
        assert_eq!(tidy_output("<output>Hi there.</output>"), "Hi there.");
        assert_eq!(tidy_output("\"Hi there.\""), "Hi there.");
        assert_eq!(tidy_output("He said \"hi\" twice"), "He said \"hi\" twice");
        assert_eq!(tidy_output("<think>hmm</think>\nHello."), "Hello.");
    }
}
