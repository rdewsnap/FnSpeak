// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::{raise_quiet, words_match, SttEngine, SttError, SttHints, TimedWord, SAMPLE_RATE};
use sherpa_rs::sherpa_rs_sys as sys;
use sherpa_rs::transducer::TransducerConfig;
use std::ffi::{CStr, CString};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct ParakeetConfig {
    /// Folder with the sherpa-onnx export of Parakeet TDT
    /// (`encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt`).
    pub model_dir: PathBuf,
    pub threads: i32,
    /// Experimental: boost vocabulary terms during decoding. Needs
    /// `bpe.vocab` in the model folder and modified beam search; the
    /// benchmark should confirm it helps before it's turned on by default.
    pub hotwords: bool,
    pub hotwords_score: f32,
    /// e.g. "cuda" on Windows with an NVIDIA GPU; defaults to CPU.
    pub provider: Option<String>,
}

impl ParakeetConfig {
    pub fn new(model_dir: impl Into<PathBuf>) -> Self {
        ParakeetConfig {
            model_dir: model_dir.into(),
            threads: std::thread::available_parallelism().map(|n| n.get().min(8) as i32).unwrap_or(4),
            hotwords: false,
            hotwords_score: 1.5,
            provider: None,
        }
    }
}

pub struct ParakeetEngine {
    config: ParakeetConfig,
    recognizer: Recognizer,
    /// Vocabulary the recognizer was last built with (hotwords are fixed at load).
    loaded_hotwords: Vec<String>,
}

// The recognizer is a raw pointer to a sherpa-onnx object that isn't tied to
// a thread; the pipeline only ever uses it from one thread at a time.
unsafe impl Send for ParakeetEngine {}

impl ParakeetEngine {
    pub fn load(config: ParakeetConfig) -> Result<Self, SttError> {
        let recognizer = build(&config, &[])?;
        Ok(ParakeetEngine { config, recognizer, loaded_hotwords: Vec::new() })
    }
}

fn find(dir: &Path, stem: &str) -> Result<String, SttError> {
    for name in [format!("{stem}.int8.onnx"), format!("{stem}.onnx")] {
        let path = dir.join(&name);
        if path.exists() {
            return Ok(path.to_string_lossy().into_owned());
        }
    }
    Err(SttError::Load(format!("no {stem}.onnx in {}", dir.display())))
}

/// sherpa-onnx's offline recognizer, held directly rather than through
/// sherpa-rs's wrapper: that one returns only the text, and telling meeting
/// speakers apart inside an utterance needs to know when each word was said.
struct Recognizer(*const sys::SherpaOnnxOfflineRecognizer);

impl Recognizer {
    fn new(config: TransducerConfig) -> Result<Self, String> {
        let text = |s: &str| CString::new(s).map_err(|e| e.to_string());
        let provider = text(&config.provider.clone().unwrap_or_else(sherpa_rs::get_default_provider))?;
        let (encoder, decoder, joiner) = (text(&config.encoder)?, text(&config.decoder)?, text(&config.joiner)?);
        let (tokens, model_type) = (text(&config.tokens)?, text(&config.model_type)?);
        let (modeling_unit, bpe_vocab) = (text(&config.modeling_unit)?, text(&config.bpe_vocab)?);
        let (hotwords_file, decoding_method) = (text(&config.hotwords_file)?, text(&config.decoding_method)?);
        // Everything not set here is zero, which sherpa-onnx reads as "unused".
        let recognizer = unsafe {
            let model_config = sys::SherpaOnnxOfflineModelConfig {
                transducer: sys::SherpaOnnxOfflineTransducerModelConfig {
                    encoder: encoder.as_ptr(),
                    decoder: decoder.as_ptr(),
                    joiner: joiner.as_ptr(),
                },
                tokens: tokens.as_ptr(),
                num_threads: config.num_threads,
                debug: config.debug.into(),
                provider: provider.as_ptr(),
                model_type: model_type.as_ptr(),
                modeling_unit: modeling_unit.as_ptr(),
                bpe_vocab: bpe_vocab.as_ptr(),
                ..std::mem::zeroed()
            };
            let recognizer_config = sys::SherpaOnnxOfflineRecognizerConfig {
                model_config,
                feat_config: sys::SherpaOnnxFeatureConfig { sample_rate: config.sample_rate, feature_dim: config.feature_dim },
                hotwords_file: hotwords_file.as_ptr(),
                blank_penalty: config.blank_penalty,
                decoding_method: decoding_method.as_ptr(),
                hotwords_score: config.hotwords_score,
                ..std::mem::zeroed()
            };
            sys::SherpaOnnxCreateOfflineRecognizer(&recognizer_config)
        };
        if recognizer.is_null() {
            return Err("the speech model wouldn't load".into());
        }
        Ok(Recognizer(recognizer))
    }

    /// The text, and each token with the second it starts.
    fn transcribe(&mut self, samples: &[f32]) -> (String, Vec<(String, f32)>) {
        unsafe {
            let stream = sys::SherpaOnnxCreateOfflineStream(self.0);
            sys::SherpaOnnxAcceptWaveformOffline(stream, SAMPLE_RATE as i32, samples.as_ptr(), samples.len() as i32);
            sys::SherpaOnnxDecodeOfflineStream(self.0, stream);
            let result = sys::SherpaOnnxGetOfflineStreamResult(stream);
            let mut text = String::new();
            let mut tokens = Vec::new();
            if !result.is_null() {
                let r = &*result;
                if !r.text.is_null() {
                    text = CStr::from_ptr(r.text).to_string_lossy().into_owned();
                }
                if !r.timestamps.is_null() && !r.tokens_arr.is_null() {
                    for i in 0..r.count.max(0) as usize {
                        let token = *r.tokens_arr.add(i);
                        if !token.is_null() {
                            tokens.push((CStr::from_ptr(token).to_string_lossy().into_owned(), *r.timestamps.add(i)));
                        }
                    }
                }
                sys::SherpaOnnxDestroyOfflineRecognizerResult(result);
            }
            sys::SherpaOnnxDestroyOfflineStream(stream);
            (text, tokens)
        }
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe { sys::SherpaOnnxDestroyOfflineRecognizer(self.0) }
    }
}

/// Put word pieces back together into words. A piece that begins a word
/// carries a leading space (or the "\u{2581}" marker); the rest continue the
/// word before them. Each word starts when its first piece does.
fn words(tokens: &[(String, f32)]) -> Vec<TimedWord> {
    let mut words: Vec<TimedWord> = Vec::new();
    for (token, start) in tokens {
        let begins = token.starts_with([' ', '\u{2581}']);
        let piece = token.trim_start_matches([' ', '\u{2581}']);
        match words.last_mut() {
            Some(word) if !begins => word.word.push_str(piece),
            _ if piece.is_empty() => {}
            _ => words.push(TimedWord { word: piece.to_string(), start: *start }),
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_pieces_join_into_words_with_their_start() {
        let tokens: Vec<(String, f32)> =
            [(" The", 0.24), (" lau", 0.48), ("n", 0.56), ("ch", 0.64), (" is", 0.88), (" Fri", 1.04), ("day", 1.2), (".", 1.36)]
                .map(|(t, s)| (t.to_string(), s))
                .into();
        let words = words(&tokens);
        assert_eq!(
            words.iter().map(|w| (w.word.as_str(), w.start)).collect::<Vec<_>>(),
            [("The", 0.24), ("launch", 0.48), ("is", 0.88), ("Friday.", 1.04)]
        );
        assert!(words_match("The launch is Friday.", &words));
        // The other marker for the start of a word, and a first piece with none.
        let marked: Vec<(String, f32)> = [("ok", 0.1), ("\u{2581}so", 0.5)].map(|(t, s)| (t.to_string(), s)).into();
        assert_eq!(super::words(&marked).iter().map(|w| w.word.as_str()).collect::<Vec<_>>(), ["ok", "so"]);
        assert!(!words_match("ok then so", &super::words(&marked)));
    }
}

fn build(config: &ParakeetConfig, hotwords: &[String]) -> Result<Recognizer, SttError> {
    let dir = &config.model_dir;
    let tokens = dir.join("tokens.txt");
    if !tokens.exists() {
        return Err(SttError::Load(format!("no tokens.txt in {}", dir.display())));
    }
    let mut cfg = TransducerConfig {
        encoder: find(dir, "encoder")?,
        decoder: find(dir, "decoder")?,
        joiner: find(dir, "joiner")?,
        tokens: tokens.to_string_lossy().into_owned(),
        num_threads: config.threads,
        sample_rate: SAMPLE_RATE as i32,
        feature_dim: 80,
        model_type: "nemo_transducer".into(),
        decoding_method: "greedy_search".into(),
        provider: config.provider.clone(),
        ..Default::default()
    };

    let bpe_vocab = dir.join("bpe.vocab");
    if config.hotwords && !hotwords.is_empty() && bpe_vocab.exists() {
        let path = std::env::temp_dir().join("fnspeak-hotwords.txt");
        let mut f = std::fs::File::create(&path).map_err(|e| SttError::Load(e.to_string()))?;
        for word in hotwords {
            writeln!(f, "{}", word.to_uppercase()).map_err(|e| SttError::Load(e.to_string()))?;
        }
        cfg.hotwords_file = path.to_string_lossy().into_owned();
        cfg.hotwords_score = config.hotwords_score;
        cfg.decoding_method = "modified_beam_search".into();
        cfg.modeling_unit = "bpe".into();
        cfg.bpe_vocab = bpe_vocab.to_string_lossy().into_owned();
    }

    Recognizer::new(cfg).map_err(SttError::Load)
}

impl SttEngine for ParakeetEngine {
    fn name(&self) -> &'static str {
        "parakeet"
    }

    fn transcribe(&mut self, audio: &[f32], hints: &SttHints) -> Result<String, SttError> {
        Ok(self.transcribe_timed(audio, hints)?.0)
    }

    fn transcribe_timed(&mut self, audio: &[f32], hints: &SttHints) -> Result<(String, Vec<TimedWord>), SttError> {
        if self.config.hotwords && hints.vocabulary != self.loaded_hotwords {
            self.recognizer = build(&self.config, &hints.vocabulary)?;
            self.loaded_hotwords = hints.vocabulary.clone();
        }
        // Quiet audio makes this model return nothing, so it never sees any.
        let audio = raise_quiet(audio);
        let (text, tokens) = self.recognizer.transcribe(&audio);
        let text = text.trim().to_string();
        let words = Some(words(&tokens)).filter(|w| words_match(&text, w)).unwrap_or_default();
        Ok((text, words))
    }
}

#[cfg(test)]
mod quiet_tests {
    use super::*;

    /// Needs the model, so it only runs when asked:
    /// `FNSPEAK_PARAKEET_MODEL=<model folder> FNSPEAK_TEST_CLIP=<16 kHz mono 16-bit wav>
    ///  cargo test -p fnspeak-core --features parakeet -- --ignored quiet_speech`
    #[test]
    #[ignore]
    fn quiet_speech_is_still_transcribed() {
        let model = std::env::var("FNSPEAK_PARAKEET_MODEL").expect("FNSPEAK_PARAKEET_MODEL");
        let clip = std::fs::read(std::env::var("FNSPEAK_TEST_CLIP").expect("FNSPEAK_TEST_CLIP")).expect("clip");
        let samples: Vec<f32> = clip[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut engine = ParakeetEngine::load(ParakeetConfig::new(model)).expect("model");
        let words = |text: String| text.split_whitespace().count();
        let normal = words(engine.transcribe(&samples, &SttHints::default()).unwrap());
        assert!(normal > 0);
        // From a normal voice down to one heard from across the room.
        for gain in [0.3, 0.1, 0.05, 0.02, 0.01] {
            let quiet: Vec<f32> = samples.iter().map(|s| s * gain).collect();
            let heard = words(engine.transcribe(&quiet, &SttHints::default()).unwrap());
            assert!(heard.abs_diff(normal) <= 2, "at {gain} of the level: {heard} words, not {normal}");
        }
    }
}
