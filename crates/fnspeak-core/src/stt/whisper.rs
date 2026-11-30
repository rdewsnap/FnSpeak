// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::{sound_check, words_match, Abort, SoundCheck, SttEngine, SttError, SttHints, TimedWord};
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
    /// Asked during each run whether to stop; see `SttEngine::set_abort`.
    abort: Option<Abort>,
}

/// whisper.cpp's abort callback. `data` points at the engine's `Abort`,
/// which outlives the run it's passed to.
unsafe extern "C" fn should_abort(data: *mut std::ffi::c_void) -> bool {
    // SAFETY: `run` passes a pointer to `self.abort`'s Arc and holds `self`
    // mutably for the whole of `state.full`, so it can't move or drop.
    let abort = unsafe { &*(data as *const Abort) };
    abort()
}

impl WhisperEngine {
    pub fn load(config: WhisperConfig) -> Result<Self, SttError> {
        let mut params = WhisperContextParameters::default();
        params.use_gpu(config.use_gpu);
        params.flash_attn(config.use_gpu && config.flash_attn);
        let ctx = WhisperContext::new_with_params(&config.model_path, params)
            .map_err(|e| SttError::Load(format!("{}: {e}", config.model_path.display())))?;
        let state = ctx.create_state().map_err(|e| SttError::Load(e.to_string()))?;
        let mut engine = WhisperEngine { config, _ctx: ctx, state, last_no_speech: None, abort: None };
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

/// A clip shorter than this whose text looks like the prompt's list of
/// terms is heard again without the list.
const HINT_COPY_SECONDS: f32 = 2.0;

/// Whether `text` reads like the prompt's "Names and terms: A, B, C." list
/// rather than speech: a colon straight after a word ("G: Claude"), which
/// no one-word reply has, or a comma and two or more of the terms. On a
/// short clip Whisper copies the list's style. A time ("3:30") or a link
/// isn't a colon after a word.
pub(crate) fn copies_hint(text: &str, vocabulary: &[String]) -> bool {
    let colon = text.match_indices(':').any(|(i, _)| {
        text[..i].chars().next_back().is_some_and(char::is_alphabetic) && text[i + 1..].chars().next().is_none_or(char::is_whitespace)
    });
    if colon {
        return true;
    }
    text.contains(',') && term_hits(&text.to_lowercase(), vocabulary) >= 2
}

/// How many times the terms stand on their own in `text` (lowercase), a
/// longer term first so "Claude" inside "CLAUDE.md" isn't counted again.
fn term_hits(text: &str, vocabulary: &[String]) -> usize {
    let mut terms: Vec<String> = vocabulary.iter().map(|t| t.to_lowercase()).filter(|t| !t.is_empty()).collect();
    terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
    let mut taken: Vec<std::ops::Range<usize>> = Vec::new();
    for term in &terms {
        for (i, _) in text.match_indices(term.as_str()) {
            let alone = !text[..i].chars().next_back().is_some_and(char::is_alphanumeric)
                && !text[i + term.len()..].chars().next().is_some_and(char::is_alphanumeric);
            let span = i..i + term.len();
            if alone && !taken.iter().any(|t| t.start < span.end && span.start < t.end) {
                taken.push(span);
            }
        }
    }
    taken.len()
}

/// Whether a clip `seconds` long, prompted with `vocabulary`, should be
/// transcribed again without it because `text` copies the prompt.
pub(crate) fn needs_plain_retry(seconds: f32, vocabulary: &[String], text: &str) -> bool {
    seconds < HINT_COPY_SECONDS && !vocabulary.is_empty() && copies_hint(text, vocabulary)
}

/// Words any segment may hold however short Whisper timed it: a short
/// reply at the very end of a clip can be squeezed into a few hundredths
/// of a second.
const SEGMENT_FREE_WORDS: f32 = 3.0;

/// Whether a segment holds far more words than its time could carry, at the
/// same ten words a second as [`super::WORDS_PER_FRAME`]. When Whisper loops
/// over silence it crams each copied sentence into a segment of 0.0 to
/// 0.2 s, while its log-probability and no-speech score look normal. Set
/// from the bench: across longpause, dev-mic, quiet-whisper and the six
/// clips Whisper loops on, every segment over this line was a looped copy
/// (or, once, a made-up sentence at -1.7 log-probability), the tightest
/// loop four words in 0.0 s; the densest real one was three words in 0.1 s.
/// Times that run backwards say nothing, so they never drop a segment.
pub(crate) fn crammed(text: &str, seconds: f32) -> bool {
    let frames = seconds * super::SAMPLE_RATE as f32 / super::FRAME_SAMPLES as f32;
    seconds >= 0.0 && text.split_whitespace().count() as f32 > SEGMENT_FREE_WORDS + frames * super::WORDS_PER_FRAME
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

    fn set_abort(&mut self, abort: Option<Abort>) {
        self.abort = abort;
    }
}

impl WhisperEngine {
    fn run(&mut self, audio: &[f32], hints: &SttHints, preceding: &str) -> Result<(String, Vec<TimedWord>), SttError> {
        let thin = is_thin(&sound_check(audio));
        let vocabulary = prompt_vocabulary(&hints.vocabulary, thin);
        let heard = self.decode(audio, vocabulary, preceding, thin)?;
        let seconds = audio.len() as f32 / super::SAMPLE_RATE as f32;
        if needs_plain_retry(seconds, vocabulary, &heard.0) {
            // "Claude" came back "Claude.md, G: Claude.": the list, not
            // what was said. Once more with only what came before.
            let started = std::time::Instant::now();
            let plain = self.decode(audio, &[], preceding, thin)?;
            log::info!("whisper: short clip copied the vocabulary hint, heard again without it in {} ms", started.elapsed().as_millis());
            return Ok(plain);
        }
        Ok(heard)
    }

    fn decode(&mut self, audio: &[f32], vocabulary: &[String], preceding: &str, thin: bool) -> Result<(String, Vec<TimedWord>), SttError> {
        self.last_no_speech = None;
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

        let prompt = Some(build_prompt(vocabulary, preceding)).filter(|p| !p.is_empty());
        if let Some(prompt) = &prompt {
            params.set_initial_prompt(prompt);
        }

        if let Some(abort) = &self.abort {
            // SAFETY: see `should_abort`.
            unsafe {
                params.set_abort_callback(Some(should_abort));
                params.set_abort_callback_user_data(abort as *const Abort as *mut std::ffi::c_void);
            }
        }
        self.state.full(params, audio).map_err(|e| SttError::Transcribe(e.to_string()))?;

        let mut text = String::new();
        let mut words = Vec::new();
        let mut no_speech: Option<f32> = None;
        let mut dropped = 0;
        for segment in self.state.as_iter() {
            let p = segment.no_speech_probability();
            no_speech = Some(no_speech.map_or(p, |n| n.max(p)));
            let piece = segment.to_str_lossy().map_err(|e| SttError::Transcribe(e.to_string()))?;
            // Segment times are in hundredths of a second.
            let (from, to) = (segment.start_timestamp() as f32 / 100.0, segment.end_timestamp() as f32 / 100.0);
            if crammed(&piece, to - from) {
                dropped += 1;
                continue;
            }
            let mut at = 0;
            for word in piece.split_whitespace() {
                at += piece[at..].find(word).unwrap_or(0);
                words
                    .push(TimedWord { word: word.to_string(), start: from + (to - from).max(0.0) * at as f32 / piece.len().max(1) as f32 });
                at += word.len();
            }
            text.push_str(&piece);
        }
        if dropped > 0 {
            log::info!("whisper: dropped {dropped} segment(s) with more words than their time could carry");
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
    use super::{
        build_prompt, copies_hint, crammed, heard_nothing, is_thin, needs_plain_retry, prompt_vocabulary, PRECEDING_CHAR_BUDGET,
        PROMPT_CHAR_BUDGET,
    };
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

    fn vocab(terms: &[&str]) -> Vec<String> {
        terms.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn a_short_clip_that_copies_the_hint_is_heard_again() {
        let terms = vocab(&["Claude", "CLAUDE.md", "Corvane", "pgvector", "GitHub"]);
        // From the history: 0.9 s of "Claude".
        assert!(copies_hint("Claude.md, G: Claude.", &terms));
        assert!(copies_hint("Corvane, pgvector, GitHub.", &terms));
        assert!(copies_hint("Terms: Claude.", &terms));
        assert!(needs_plain_retry(0.9, &terms, "Claude.md, G: Claude."));
        // Not on a longer clip, or with no vocabulary in the prompt.
        assert!(!needs_plain_retry(2.5, &terms, "Claude.md, G: Claude."));
        assert!(!needs_plain_retry(0.9, &[], "Claude.md, G: Claude."));
    }

    #[test]
    fn short_clips_that_sound_said_are_kept() {
        let terms = vocab(&["Claude", "CLAUDE.md", "Corvane", "pgvector", "GitHub", "Sarah"]);
        for said in [
            "Claude.",
            "Corvane",
            "Yes.",
            "Ship it.",
            "Ask Claude about Corvane.",
            "Sarah, yes.",
            "CLAUDE.md, yes.",
            "At 3:30.",
            "See https://x.io",
            "",
        ] {
            assert!(!copies_hint(said, &terms), "{said}");
        }
    }

    #[test]
    fn a_sentence_crammed_into_a_blink_is_a_loop() {
        // From the bench, the looped copy Whisper writes over the end of a
        // clip: a whole sentence in 0.0 to 0.2 s.
        assert!(crammed("It's 70 degrees here in the sunshine.", 0.2));
        assert!(crammed("It's always had its own unique look.", 0.1));
        assert!(crammed("Have you seen those?", 0.0));
        assert!(crammed("So we were always together at their meets.", 0.2));
        // A dev-mic loop with a second to itself, still far too many words.
        assert!(crammed("Yeah, and I didn't really start getting into music until I went to college and then I got into it.", 1.0));
    }

    #[test]
    fn real_speech_fits_its_segment() {
        // The densest real segments on longpause, dev-mic and quiet-whisper.
        assert!(!crammed("I've never driven.", 0.1));
        assert!(!crammed("We'll see you in four years.", 1.0));
        assert!(!crammed("They're trying to get the trees planted and everything.", 1.6));
        assert!(!crammed("Yes.", 0.0));
        assert!(!crammed("Send it.", 0.0));
        // Times can come out backwards; that is never a reason to drop.
        assert!(!crammed("Ship it now please.", -0.5));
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
