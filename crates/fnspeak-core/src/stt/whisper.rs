// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::{sound_check, words_match, SoundCheck, SttEngine, SttError, SttHints, TimedWord};
use std::path::PathBuf;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

/// Whisper's prompt window is 224 tokens; stay well inside it.
const PROMPT_CHAR_BUDGET: usize = 600;

/// How much of the text before a chunk goes into its prompt. Enough for a
/// sentence or two of context; the rest of the budget stays for vocabulary.
const PRECEDING_CHAR_BUDGET: usize = 200;
/// Encoder positions for clips of up to 20 s; 1500 covers the full 30 s.
const SHORT_AUDIO_CTX: i32 = 1024;
const SHORT_AUDIO_SAMPLES: usize = 20 * 16_000;
/// A clip with fewer frames of sound than this (0.6 s) is thin: a silent
/// press with a click or the start sound in it, or a word or two. Whisper
/// makes things up on these, and the vocabulary in the prompt and its
/// retries at higher temperature give it the material.
const THIN_FRAMES: usize = 30;
/// On a thin clip, a no-speech probability over this means nothing was
/// said. whisper.cpp's own default line.
const NO_SPEECH_LINE: f32 = 0.6;

#[derive(Clone, Debug)]
pub struct WhisperConfig {
    /// Path to a ggml model, e.g. `ggml-large-v3-turbo-q5_0.bin`.
    pub model_path: PathBuf,
    pub threads: i32,
    /// Greedy decoding. On our clips beam search was no more accurate and
    /// cost about 60 ms per dictation; set this above 1 to turn it back on.
    pub beam_size: i32,
    pub use_gpu: bool,
    /// Flash attention on the GPU. Same output, less time in the encoder.
    pub flash_attn: bool,
}

impl WhisperConfig {
    pub fn new(model_path: impl Into<PathBuf>) -> Self {
        WhisperConfig {
            model_path: model_path.into(),
            threads: std::thread::available_parallelism().map(|n| n.get().min(8) as i32).unwrap_or(4),
            beam_size: 1,
            use_gpu: true,
            flash_attn: true,
        }
    }
}

pub struct WhisperEngine {
    config: WhisperConfig,
    // Keeps the model alive for the state.
    _ctx: WhisperContext,
    state: WhisperState,
    /// The highest no-speech probability among the last run's segments.
    last_no_speech: Option<f32>,
}

impl WhisperEngine {
    pub fn load(config: WhisperConfig) -> Result<Self, SttError> {
        let mut params = WhisperContextParameters::default();
        params.use_gpu(config.use_gpu);
        params.flash_attn(config.use_gpu && config.flash_attn);
        let ctx = WhisperContext::new_with_params(&config.model_path, params)
            .map_err(|e| SttError::Load(format!("{}: {e}", config.model_path.display())))?;
        let state = ctx.create_state().map_err(|e| SttError::Load(e.to_string()))?;
        let mut engine = WhisperEngine { config, _ctx: ctx, state, last_no_speech: None };
        // The first run compiles the Metal pipelines, which costs a few
        // hundred ms. Pay that now, on a second of silence, rather than on
        // the first thing the user says.
        let _ = engine.transcribe(&vec![0.0; super::SAMPLE_RATE as usize], &SttHints { vocabulary: Vec::new() });
        Ok(engine)
    }
}

/// Whether a clip is thin enough to be transcribed with care.
pub(crate) fn is_thin(sound: &SoundCheck) -> bool {
    sound.sound_frames < THIN_FRAMES
}

/// The vocabulary to prompt with: none on a thin clip, where Whisper
/// would only write the terms back as if they had been said.
pub(crate) fn prompt_vocabulary(vocabulary: &[String], thin: bool) -> &[String] {
    if thin {
        &[]
    } else {
        vocabulary
    }
}

/// Whether Whisper itself says nothing was said. Only trusted on a thin
/// clip, alongside the low sound; a normal clip's text always stands.
pub(crate) fn heard_nothing(thin: bool, no_speech: Option<f32>) -> bool {
    thin && no_speech.is_some_and(|p| p > NO_SPEECH_LINE)
}

/// Build the starting prompt. Whisper copies the prompt's style, so a short,
/// properly punctuated sentence works better than a bare word list. Text
/// from earlier in the same dictation goes last, right before the audio,
/// which is where Whisper expects what was just said.
pub(crate) fn build_prompt(vocabulary: &[String], preceding: &str) -> String {
    let tail = preceding_tail(preceding);
    let vocab_budget = if tail.is_empty() { PROMPT_CHAR_BUDGET } else { PROMPT_CHAR_BUDGET - tail.len() - 1 };
    let mut prompt = String::new();
    if !vocabulary.is_empty() {
        prompt.push_str("Names and terms:");
        for (i, term) in vocabulary.iter().enumerate() {
            let piece = if i == 0 { format!(" {term}") } else { format!(", {term}") };
            if prompt.len() + piece.len() + 1 > vocab_budget {
                break;
            }
            prompt.push_str(&piece);
        }
        prompt.push('.');
    }
    if !tail.is_empty() {
        if !prompt.is_empty() {
            prompt.push(' ');
        }
        prompt.push_str(tail);
    }
    prompt
}

/// The last `PRECEDING_CHAR_BUDGET` bytes of `text`, starting at a word.
fn preceding_tail(text: &str) -> &str {
    let text = text.trim();
    if text.len() <= PRECEDING_CHAR_BUDGET {
        return text;
    }
    let mut start = text.len() - PRECEDING_CHAR_BUDGET;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let cut = &text[start..];
    match cut.find(char::is_whitespace) {
        Some(i) => cut[i..].trim_start(),
        None => cut,
    }
}

impl SttEngine for WhisperEngine {
    fn name(&self) -> &'static str {
        "whisper"
    }

    fn transcribe(&mut self, audio: &[f32], hints: &SttHints) -> Result<String, SttError> {
        self.transcribe_continuing(audio, hints, "")
    }

    fn transcribe_continuing(&mut self, audio: &[f32], hints: &SttHints, preceding: &str) -> Result<String, SttError> {
        Ok(self.run(audio, hints, preceding)?.0)
    }

    /// Whisper times its segments (a phrase or a sentence each), not its
    /// words, so a word's start is placed by how far into its segment's
    /// text it sits. Good to a second or so.
    fn transcribe_timed(&mut self, audio: &[f32], hints: &SttHints) -> Result<(String, Vec<TimedWord>), SttError> {
        self.run(audio, hints, "")
    }

    fn last_no_speech(&self) -> Option<f32> {
        self.last_no_speech
    }
}

impl WhisperEngine {
    fn run(&mut self, audio: &[f32], hints: &SttHints, preceding: &str) -> Result<(String, Vec<TimedWord>), SttError> {
        self.last_no_speech = None;
        let thin = is_thin(&sound_check(audio));
        let strategy = if self.config.beam_size > 1 {
            SamplingStrategy::BeamSearch { beam_size: self.config.beam_size, patience: -1.0 }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        };
        let mut params = FullParams::new(strategy);
        params.set_language(Some("en"));
        params.set_n_threads(self.config.threads);
        // Whisper's encoder always works on a 30 s window; shrinking it to
        // the 20 s that SHORT_AUDIO_CTX covers saves about a third of the
        // time with no change on our test clips. Below 1024 accuracy drops.
        if audio.len() <= SHORT_AUDIO_SAMPLES {
            params.set_audio_ctx(SHORT_AUDIO_CTX);
        }
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        if thin {
            // Retrying at a higher temperature is how a guess at noise
            // turns into a fluent sentence.
            params.set_temperature_inc(0.0);
        }

        let prompt = Some(build_prompt(prompt_vocabulary(&hints.vocabulary, thin), preceding)).filter(|p| !p.is_empty());
        if let Some(prompt) = &prompt {
            params.set_initial_prompt(prompt);
        }

        self.state.full(params, audio).map_err(|e| SttError::Transcribe(e.to_string()))?;

        let mut text = String::new();
        let mut words = Vec::new();
        let mut no_speech: Option<f32> = None;
        for segment in self.state.as_iter() {
            let p = segment.no_speech_probability();
            no_speech = Some(no_speech.map_or(p, |n| n.max(p)));
            let piece = segment.to_str_lossy().map_err(|e| SttError::Transcribe(e.to_string()))?;
            // Segment times are in hundredths of a second.
            let (from, to) = (segment.start_timestamp() as f32 / 100.0, segment.end_timestamp() as f32 / 100.0);
            let mut at = 0;
            for word in piece.split_whitespace() {
                at += piece[at..].find(word).unwrap_or(0);
                words
                    .push(TimedWord { word: word.to_string(), start: from + (to - from).max(0.0) * at as f32 / piece.len().max(1) as f32 });
                at += word.len();
            }
            text.push_str(&piece);
        }
        self.last_no_speech = no_speech;
        if heard_nothing(thin, no_speech) {
            return Ok((String::new(), Vec::new()));
        }
        let text = text.trim().to_string();
        let words = Some(words).filter(|w| words_match(&text, w)).unwrap_or_default();

        // Whisper sometimes repeats its prompt back when it hears nothing useful.
        let echoed = prompt.as_deref().is_some_and(|p| text == p || text.starts_with("Names and terms:"));
        if echoed || (!preceding.is_empty() && text == preceding_tail(preceding)) {
            return Ok((String::new(), Vec::new()));
        }
        Ok((text, words))
    }
}

#[cfg(test)]
mod tests {
    use super::{build_prompt, heard_nothing, is_thin, prompt_vocabulary, PRECEDING_CHAR_BUDGET, PROMPT_CHAR_BUDGET};
    use crate::stt::SoundCheck;

    fn measured(sound_frames: usize) -> SoundCheck {
        SoundCheck { frames: 200, sound_frames, voice_frames: sound_frames, room: 0.0012, threshold: 0.0036, loudest: 0.03 }
    }

    #[test]
    fn thin_clips_are_under_thirty_frames_of_sound() {
        assert!(is_thin(&measured(9)));
        assert!(is_thin(&measured(29)));
        assert!(!is_thin(&measured(30)));
        assert!(!is_thin(&measured(221)));
    }

    #[test]
    fn thin_clips_get_no_vocabulary() {
        let vocab: Vec<String> = vec!["Corvane".into(), "PR".into()];
        assert!(prompt_vocabulary(&vocab, true).is_empty());
        assert_eq!(prompt_vocabulary(&vocab, false), &vocab[..]);
        // The text before a chunk still goes in: it is what was said.
        assert_eq!(build_prompt(prompt_vocabulary(&vocab, true), "Ship it."), "Ship it.");
    }

    #[test]
    fn no_speech_only_counts_on_thin_clips() {
        assert!(heard_nothing(true, Some(0.9)));
        assert!(!heard_nothing(true, Some(0.3)));
        assert!(!heard_nothing(true, None));
        // A normal clip is transcribed exactly as before, whatever Whisper's guess.
        assert!(!heard_nothing(false, Some(0.99)));
    }

    #[test]
    fn prompt_fits_budget() {
        let vocab: Vec<String> = (0..500).map(|i| format!("Term{i}")).collect();
        let p = build_prompt(&vocab, "");
        assert!(p.len() <= PROMPT_CHAR_BUDGET);
        assert!(p.starts_with("Names and terms: Term0, Term1"));
        assert!(p.ends_with('.'));
    }

    #[test]
    fn prompt_ends_with_preceding_text() {
        let vocab: Vec<String> = (0..500).map(|i| format!("Term{i}")).collect();
        let preceding = "word ".repeat(100) + "and then we shipped it.";
        let p = build_prompt(&vocab, &preceding);
        assert!(p.len() <= PROMPT_CHAR_BUDGET);
        assert!(p.starts_with("Names and terms: Term0"));
        assert!(p.ends_with(" word and then we shipped it."));
        let tail = p.rsplit_once(". ").unwrap().1;
        assert!(tail.len() <= PRECEDING_CHAR_BUDGET && tail.starts_with("word"));

        assert_eq!(build_prompt(&[], "Hello there."), "Hello there.");
        assert_eq!(build_prompt(&[], ""), "");
    }
}
