// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! fnspeak-bench: score dictation systems on the things FnSpeak claims
//! to do better — your own vocabulary, filler removal, and self-correction
//! repair — using clips you recorded yourself.
//!
//! Each manifest line is one clip. A clip has either `audio` (a WAV file,
//! run through the speech engines) or `transcript` (a raw transcript, for
//! testing cleanup on its own). `external` holds what other tools produced
//! for the same clip, e.g. `{"other": "..."}`, so they're scored alongside.

mod metrics;

use anyhow::{bail, Context as _, Result};
use clap::Parser;
use fnspeak_core::cleanup::{AnthropicCleaner, Cleaner, LocalCleaner, LocalConfig, OpenAiCompatCleaner};
use fnspeak_core::stt::{FixedTranscript, SttEngine, SttHints, SAMPLE_RATE};
use fnspeak_core::vocab::{projects::index_projects, Source, VocabIndex};
use fnspeak_core::{CleanupMode, DictationContext, DictationResult, Pipeline};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(about = "Score dictation systems on your vocabulary, filler removal and repairs")]
struct Args {
    /// JSONL manifest of clips.
    #[arg(long, default_value = "bench/manifest.jsonl")]
    manifest: PathBuf,
    /// Plain-text file of vocabulary terms, one per line.
    #[arg(long)]
    vocab: Option<PathBuf>,
    /// Also index this projects folder for vocabulary.
    #[arg(long)]
    projects: Option<PathBuf>,
    /// Whisper ggml model (needs the `whisper` feature).
    #[arg(long)]
    whisper: Option<PathBuf>,
    /// Whisper beam size; 1 is greedy decoding. Defaults to the app's setting.
    #[arg(long)]
    beam: Option<i32>,
    /// Turn Whisper's flash attention off, to compare against it.
    #[arg(long)]
    no_flash_attn: bool,
    /// Parakeet sherpa-onnx model folder (needs the `parakeet` feature).
    #[arg(long)]
    parakeet: Option<PathBuf>,
    /// llama-server binary and GGUF model for local cleanup.
    #[arg(long, requires = "local_model")]
    llama_server: Option<PathBuf>,
    #[arg(long)]
    local_model: Option<PathBuf>,
    /// Claude model for cleanup; reads ANTHROPIC_API_KEY.
    #[arg(long)]
    anthropic_model: Option<String>,
    /// Model on an OpenAI-compatible endpoint; reads OPENAI_COMPAT_API_KEY.
    #[arg(long, requires = "compat_url")]
    compat_model: Option<String>,
    #[arg(long)]
    compat_url: Option<String>,
    /// Also run the audio clips the way the app does: transcribed at pauses
    /// while the audio comes in, so the row's latency is only what's left
    /// to do once the speaker stops. Uses the last cleanup model given.
    #[arg(long)]
    live: bool,
    /// With --live: feed the audio at real speed on a worker thread, in
    /// the quarter-second pieces the Mac app records in, and time each clip
    /// from handing over the last piece (the key coming up) to the text.
    /// Work still running from before release is then waited for, as in
    /// the app.
    #[arg(long, requires = "live")]
    realtime: bool,
    /// Cut each clip's trailing quiet to this many ms after its last loud
    /// 20 ms frame, as if the key came up that soon after the last word.
    #[arg(long)]
    release_tail_ms: Option<u64>,
    /// Only the --live rows: skip transcribing whole clips.
    #[arg(long, requires = "live")]
    live_only: bool,
    /// With --live and a local model: clean each finished sentence while
    /// the clip is still coming in, as the app's "Clean up while I talk".
    #[arg(long, requires = "live")]
    clean_while_talking: bool,
    /// With --live: transcribe during unbroken speech for the live words
    /// too, as the app does when it shows them. With --realtime, each clip
    /// also records how long after its first speech the first words showed.
    #[arg(long, requires = "live")]
    show_while_talking: bool,
    /// Leave out what FnSpeak knows about each app (its commands, symbols
    /// and vocabulary), to see what that layer adds.
    #[arg(long)]
    no_app_knowledge: bool,
    /// After the main table, break each cleaner's results down by writing style.
    #[arg(long)]
    by_style: bool,
    /// Write per-clip outputs here as JSONL.
    #[arg(long)]
    details: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Clip {
    id: String,
    #[serde(default)]
    category: String,
    reference: String,
    audio: Option<PathBuf>,
    transcript: Option<String>,
    #[serde(default)]
    terms: Vec<String>,
    /// Strings that must not appear in the output.
    #[serde(default)]
    avoid: Vec<String>,
    #[serde(default)]
    context: DictationContext,
    #[serde(default)]
    external: BTreeMap<String, String>,
}

/// The clip's writing style as its lowercase name (works for any variant).
fn style_name(clip: &Clip) -> String {
    match serde_json::to_value(clip.context.style()) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".into(),
    }
}

#[derive(Default)]
struct StyleScore {
    clips: usize,
    word_errors: usize,
    ref_words: usize,
    checks_passed: usize,
    checks_total: usize,
    exact: usize,
}

impl StyleScore {
    fn add(&mut self, clip: &Clip, text: &str) {
        let (errors, words) = metrics::word_errors(&clip.reference, text);
        let (passed, total) = metrics::checks_passed(text, &clip.terms, &clip.avoid);
        self.clips += 1;
        self.word_errors += errors;
        self.ref_words += words;
        self.checks_passed += passed;
        self.checks_total += total;
        self.exact += usize::from(metrics::exact(&clip.reference, text));
    }
}

const STYLE_ORDER: &[&str] = &["casual", "professional", "email", "code", "notes"];

fn style_rank(name: &str) -> (usize, String) {
    (STYLE_ORDER.iter().position(|s| *s == name).unwrap_or(STYLE_ORDER.len()), name.to_string())
}

fn print_by_style(tables: &[(String, BTreeMap<String, StyleScore>)]) {
    let pct = |n: usize, d: usize| if d == 0 { "—".to_string() } else { format!("{:.1}%", 100.0 * n as f64 / d as f64) };
    for (label, styles) in tables {
        println!("\n**{label}**\n");
        println!("| Style | Clips | WER | Checks | Exact |");
        println!("|---|---|---|---|---|");
        let mut names: Vec<&String> = styles.keys().collect();
        names.sort_by_key(|n| style_rank(n));
        for name in names {
            let s = &styles[name];
            println!(
                "| {name} | {} | {} | {} | {} |",
                s.clips,
                pct(s.word_errors, s.ref_words),
                pct(s.checks_passed, s.checks_total),
                pct(s.exact, s.clips),
            );
        }
    }
}

#[derive(Default)]
struct Score {
    clips: usize,
    word_errors: usize,
    ref_words: usize,
    terms_right: usize,
    terms_total: usize,
    fillers: usize,
    repair_errors: usize,
    repair_words: usize,
    stt_ms: u64,
    cleanup_ms: u64,
    fallbacks: usize,
}

impl Score {
    fn add(&mut self, clip: &Clip, text: &str, stt_ms: u64, cleanup_ms: u64, fell_back: bool) {
        let (errors, words) = metrics::word_errors(&clip.reference, text);
        self.clips += 1;
        self.word_errors += errors;
        self.ref_words += words;
        self.terms_right += metrics::terms_correct(text, &clip.terms);
        self.terms_total += clip.terms.len();
        self.fillers += metrics::fillers_left(&clip.reference, text);
        if clip.category == "repair" {
            self.repair_errors += errors;
            self.repair_words += words;
        }
        self.stt_ms += stt_ms;
        self.cleanup_ms += cleanup_ms;
        self.fallbacks += usize::from(fell_back);
    }

    fn row(&self, name: &str, timed: bool) -> String {
        let pct = |n: usize, d: usize| if d == 0 { "—".to_string() } else { format!("{:.1}%", 100.0 * n as f64 / d as f64) };
        let avg = |ms: u64| if timed && self.clips > 0 { format!("{} ms", ms / self.clips as u64) } else { "—".into() };
        format!(
            "| {name} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            self.clips,
            pct(self.word_errors, self.ref_words),
            pct(self.terms_right, self.terms_total),
            self.fillers,
            pct(self.repair_errors, self.repair_words),
            avg(self.stt_ms),
            avg(self.cleanup_ms),
            avg(self.stt_ms + self.cleanup_ms),
            self.fallbacks,
        )
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let clips = load_manifest(&args.manifest)?;
    let base = args.manifest.parent().unwrap_or(Path::new("."));
    let vocab_terms = load_vocab(&args)?;
    eprintln!("{} clips, {} vocabulary terms", clips.len(), vocab_terms.len());

    let mut rows: Vec<String> = Vec::new();
    let mut details: Vec<serde_json::Value> = Vec::new();
    let mut style_tables: Vec<(String, BTreeMap<String, StyleScore>)> = Vec::new();

    // Other tools' output, scored as-is.
    let external: Vec<String> =
        clips.iter().flat_map(|c| c.external.keys().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    for name in &external {
        let mut score = Score::default();
        for clip in clips.iter() {
            if let Some(text) = clip.external.get(name) {
                score.add(clip, text, 0, 0, false);
                details.push(serde_json::json!({ "system": name, "id": clip.id, "output": text, "reference": clip.reference }));
            }
        }
        rows.push(score.row(name, false));
    }

    // Speech sources: real engines for audio clips, the given transcript otherwise.
    let mut sources: Vec<(String, Option<Box<dyn SttEngine>>)> = vec![("transcript".into(), None)];
    for engine in speech_engines(&args)? {
        sources.push((engine.name().to_string(), Some(engine)));
    }

    let cleaners = cleaner_specs(&args);
    let sources = if args.live_only { Vec::new() } else { sources };
    for (source_name, mut engine) in sources {
        let usable: Vec<&Clip> =
            clips.iter().filter(|c| if engine.is_some() { c.audio.is_some() } else { c.transcript.is_some() }).collect();
        if usable.is_empty() {
            continue;
        }

        // Transcribe once per engine; every cleanup mode reuses it. Like the
        // app, the engine gets the vocabulary up front (Whisper uses it as its
        // starting prompt).
        let hints = SttHints { vocabulary: vocab_terms.iter().take(40).cloned().collect() };
        let mut raws: Vec<(String, u64)> = Vec::new();
        for clip in &usable {
            match (&mut engine, &clip.audio, &clip.transcript) {
                (Some(stt), Some(audio), _) => {
                    let samples = trim_tail(load_wav(&base.join(audio))?, args.release_tail_ms);
                    let started = std::time::Instant::now();
                    let raw = stt.transcribe(&samples, &hints)?;
                    raws.push((raw, started.elapsed().as_millis() as u64));
                }
                (None, _, Some(t)) => raws.push((t.clone(), 0)),
                _ => unreachable!(),
            }
        }

        // Raw output, with no cleanup at all.
        let mut score = Score::default();
        for (clip, (raw, ms)) in usable.iter().zip(&raws) {
            score.add(clip, raw, *ms, 0, false);
            details.push(serde_json::json!({
                "system": format!("{source_name} (raw)"), "id": clip.id, "style": style_name(clip), "raw": raw, "output": raw,
                "reference": clip.reference,
            }));
        }
        rows.push(score.row(&format!("{source_name} (raw)"), engine.is_some()));

        for spec in &cleaners {
            let cleaner = match spec.build() {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping {}: {e}", spec.label());
                    continue;
                }
            };
            let mut vocab = VocabIndex::in_memory()?;
            vocab.add_terms(Source::User, &vocab_terms)?;
            let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), vocab, spec.mode());
            pipeline.apps.enabled = !args.no_app_knowledge;
            pipeline.set_cleaner(cleaner);

            let label = format!("{source_name} → {}", spec.label());
            let mut score = Score::default();
            let mut by_style: BTreeMap<String, StyleScore> = BTreeMap::new();
            for (clip, (raw, stt_ms)) in usable.iter().zip(&raws) {
                let r = pipeline.clean(raw, &clip.context)?;
                score.add(clip, &r.text, *stt_ms, r.timings.cleanup_ms, r.fallback_reason.is_some());
                let style = style_name(clip);
                by_style.entry(style.clone()).or_default().add(clip, &r.text);
                details.push(serde_json::json!({
                    "system": label, "id": clip.id, "style": style, "raw": raw, "output": r.text,
                    "reference": clip.reference, "fallback": r.fallback_reason, "skipped_cleanup": r.skipped_cleanup, "cleaner": r.cleaner,
                }));
            }
            rows.push(score.row(&label, true));
            style_tables.push((label, by_style));
        }
    }

    if args.live {
        let spec = cleaners.last().expect("filter only is always there");
        for engine in speech_engines(&args)? {
            let cleaner = match spec.build() {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping live {}: {e}", spec.label());
                    continue;
                }
            };
            let pace = if args.realtime { " (realtime)" } else { "" };
            let parts = if args.clean_while_talking { ", cleaned while talking" } else { "" };
            let label = format!("{} live{pace} → {}{parts}", engine.name(), spec.label());
            let mut vocab = VocabIndex::in_memory()?;
            vocab.add_terms(Source::User, &vocab_terms)?;
            let mut pipeline = Pipeline::new(engine, vocab, spec.mode());
            pipeline.apps.enabled = !args.no_app_knowledge;
            pipeline.set_cleaner(cleaner);
            pipeline.clean_while_talking = args.clean_while_talking;
            pipeline.show_while_talking = args.show_while_talking;

            let mut score = Score::default();
            for clip in clips.iter() {
                let Some(audio) = &clip.audio else { continue };
                let samples = trim_tail(load_wav(&base.join(audio))?, args.release_tail_ms);
                let (r, release_ms, first_words_ms) = if args.realtime {
                    run_realtime(&mut pipeline, &clip.context, &samples)?
                } else {
                    let mut session = pipeline.begin_dictation(&clip.context)?;
                    // A tenth of a second at a time, like the microphone tap,
                    // each heard by the watch first as the app's recorder does.
                    let watch = session.watch();
                    let mut heard = 0;
                    for chunk in samples.chunks(SAMPLE_RATE as usize / 10) {
                        watch.hear(heard, chunk);
                        heard += chunk.len();
                        session.push(&mut pipeline, chunk)?;
                    }
                    watch.let_go();
                    let started = Instant::now();
                    let r = session.finish(&mut pipeline)?;
                    (r, started.elapsed().as_secs_f64() * 1000.0, None)
                };
                score.add(clip, &r.text, r.timings.stt_ms, r.timings.cleanup_ms, r.fallback_reason.is_some());
                details.push(serde_json::json!({
                    "system": label, "id": clip.id, "raw": r.raw, "output": r.text,
                    "reference": clip.reference, "fallback": r.fallback_reason,
                    "after_release_ms": r.timings.total_ms, "while_talking_ms": r.timings.stt_live_ms,
                    "release_to_text_ms": release_ms, "first_words_ms": first_words_ms, "stt_ms": r.timings.stt_ms, "cleanup_ms": r.timings.cleanup_ms,
                    "audio_ms": samples.len() as u64 * 1000 / SAMPLE_RATE as u64,
                    "skipped_cleanup": r.skipped_cleanup, "cleaner": r.cleaner, "parts_reused": r.timings.parts_reused,
                }));
            }
            if score.clips > 0 {
                rows.push(score.row(&label, true));
            }
        }
    }

    println!("| System | Clips | WER | Terms right | Fillers left | Repair WER | STT | Cleanup | Total | Fallbacks |");
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for row in rows {
        println!("{row}");
    }
    if args.by_style {
        print_by_style(&style_tables);
    }
    if let Some(path) = &args.details {
        let lines: Vec<String> = details.iter().map(|d| d.to_string()).collect();
        fs::write(path, lines.join("\n") + "\n")?;
        eprintln!("per-clip output written to {}", path.display());
    }
    Ok(())
}

/// The Mac app's recorder hands audio on in pieces this long (250 ms).
const APP_PIECE: usize = 4_000;

/// Feed `samples` to a live session on a worker thread at real speed, the
/// way the app's engine queue gets them, then finish it. The milliseconds
/// run from handing over the last piece (the key coming up) to the text,
/// so a pass still running when the speaker stops is counted. Also returns
/// how long after the first loud frame the session's live words first had
/// something in them, the way the app asks after each piece, if they ever did.
fn run_realtime(pipeline: &mut Pipeline, ctx: &DictationContext, samples: &[f32]) -> Result<(DictationResult, f64, Option<f64>)> {
    enum Msg {
        Piece(Vec<f32>),
        Finish,
    }
    let (tx, rx) = mpsc::channel::<Msg>();
    let (done_tx, done_rx) = mpsc::channel::<Result<DictationResult>>();
    let (watch_tx, watch_rx) = mpsc::channel();
    let (words_tx, words_rx) = mpsc::channel::<Instant>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let run = || -> Result<DictationResult> {
                let mut session = pipeline.begin_dictation(ctx)?;
                let _ = watch_tx.send(session.watch());
                let mut shown = false;
                for msg in rx {
                    match msg {
                        Msg::Piece(piece) => {
                            session.push(pipeline, &piece)?;
                            let live = session.live_text();
                            if !shown && !(live.settled.trim().is_empty() && live.pending.trim().is_empty()) {
                                shown = true;
                                let _ = words_tx.send(Instant::now());
                            }
                        }
                        Msg::Finish => return Ok(session.finish(pipeline)?),
                    }
                }
                bail!("the feeder stopped without finishing")
            };
            let _ = done_tx.send(run());
        });
        // The recorder's thread hears each piece as it queues it, like the app.
        let watch = watch_rx.recv().ok();
        let start = Instant::now();
        let mut sent = 0;
        for piece in samples.chunks(APP_PIECE) {
            sent += piece.len();
            let due = start + Duration::from_secs_f64(sent as f64 / SAMPLE_RATE as f64);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if let Some(watch) = &watch {
                watch.hear(sent - piece.len(), piece);
            }
            let _ = tx.send(Msg::Piece(piece.to_vec()));
        }
        let released = Instant::now();
        // The app tells the session straight away, not behind the queue.
        if let Some(watch) = &watch {
            watch.let_go();
        }
        let _ = tx.send(Msg::Finish);
        let result = done_rx.recv()??;
        let release_ms = released.elapsed().as_secs_f64() * 1000.0;
        let first_speech_ms = first_loud_sample(samples) as f64 * 1000.0 / SAMPLE_RATE as f64;
        let first_words_ms = words_rx.try_recv().ok().map(|at| at.duration_since(start).as_secs_f64() * 1000.0 - first_speech_ms);
        Ok((result, release_ms, first_words_ms))
    })
}

/// Where the first loud 20 ms frame starts, judged as `last_loud_sample` does.
fn first_loud_sample(samples: &[f32]) -> usize {
    let frame = SAMPLE_RATE as usize / 50;
    let rms = |a: &[f32]| (a.iter().map(|s| s * s).sum::<f32>() / a.len().max(1) as f32).sqrt();
    let line = (samples.chunks(frame).map(rms).fold(0.0f32, f32::max) / 10.0).clamp(0.002, 0.008);
    samples.chunks(frame).position(|f| rms(f) >= line).map_or(0, |i| i * frame)
}

/// Where the last loud 20 ms frame ends, judged the way a dictation session
/// listens for pauses: a tenth of the loudest frame, kept within 0.002..0.008.
fn last_loud_sample(samples: &[f32]) -> usize {
    let frame = SAMPLE_RATE as usize / 50;
    let rms = |a: &[f32]| (a.iter().map(|s| s * s).sum::<f32>() / a.len().max(1) as f32).sqrt();
    let line = (samples.chunks(frame).map(rms).fold(0.0f32, f32::max) / 10.0).clamp(0.002, 0.008);
    samples.chunks(frame).enumerate().rev().find(|(_, f)| rms(f) >= line).map(|(i, _)| ((i + 1) * frame).min(samples.len())).unwrap_or(0)
}

fn trim_tail(samples: Vec<f32>, tail_ms: Option<u64>) -> Vec<f32> {
    let Some(ms) = tail_ms else { return samples };
    let end = (last_loud_sample(&samples) + ms as usize * SAMPLE_RATE as usize / 1000).min(samples.len());
    samples[..end].to_vec()
}

enum CleanerSpec {
    FilterOnly,
    Local { server: PathBuf, model: PathBuf },
    Anthropic { model: String },
    Compat { url: String, model: String },
}

impl CleanerSpec {
    fn label(&self) -> String {
        match self {
            CleanerSpec::FilterOnly => "filter only".into(),
            CleanerSpec::Local { model, .. } => format!("local {}", model.file_name().unwrap_or_default().to_string_lossy()),
            CleanerSpec::Anthropic { model } => model.clone(),
            CleanerSpec::Compat { model, .. } => model.clone(),
        }
    }

    fn mode(&self) -> CleanupMode {
        match self {
            CleanerSpec::FilterOnly => CleanupMode::FilterOnly,
            CleanerSpec::Local { .. } => CleanupMode::Local,
            _ => CleanupMode::Cloud,
        }
    }

    fn build(&self) -> Result<Option<Box<dyn Cleaner>>> {
        Ok(match self {
            CleanerSpec::FilterOnly => None,
            CleanerSpec::Local { server, model } => Some(Box::new(LocalCleaner::start(LocalConfig::new(server, model))?)),
            CleanerSpec::Anthropic { model } => {
                let key = std::env::var("ANTHROPIC_API_KEY").context("ANTHROPIC_API_KEY is not set")?;
                Some(Box::new(AnthropicCleaner::new(key, Some(model.clone()))?))
            }
            CleanerSpec::Compat { url, model } => {
                let key = std::env::var("OPENAI_COMPAT_API_KEY").ok();
                Some(Box::new(OpenAiCompatCleaner::new(url.clone(), key, model.clone())?))
            }
        })
    }
}

fn cleaner_specs(args: &Args) -> Vec<CleanerSpec> {
    let mut specs = vec![CleanerSpec::FilterOnly];
    if let (Some(server), Some(model)) = (&args.llama_server, &args.local_model) {
        specs.push(CleanerSpec::Local { server: server.clone(), model: model.clone() });
    }
    if let Some(model) = &args.anthropic_model {
        specs.push(CleanerSpec::Anthropic { model: model.clone() });
    }
    if let (Some(url), Some(model)) = (&args.compat_url, &args.compat_model) {
        specs.push(CleanerSpec::Compat { url: url.clone(), model: model.clone() });
    }
    specs
}

#[allow(unused_mut)]
fn speech_engines(args: &Args) -> Result<Vec<Box<dyn SttEngine>>> {
    let mut engines: Vec<Box<dyn SttEngine>> = Vec::new();
    if let Some(_path) = &args.whisper {
        #[cfg(feature = "whisper")]
        engines.push(Box::new(fnspeak_core::stt::WhisperEngine::load({
            let mut config = fnspeak_core::stt::WhisperConfig::new(_path);
            if let Some(beam) = args.beam {
                config.beam_size = beam;
            }
            config.flash_attn = !args.no_flash_attn;
            config
        })?));
        #[cfg(not(feature = "whisper"))]
        bail!("--whisper needs a build with `--features whisper`");
    }
    if let Some(_dir) = &args.parakeet {
        #[cfg(feature = "parakeet")]
        engines.push(Box::new(fnspeak_core::stt::ParakeetEngine::load(fnspeak_core::stt::ParakeetConfig::new(_dir))?));
        #[cfg(not(feature = "parakeet"))]
        bail!("--parakeet needs a build with `--features parakeet`");
    }
    Ok(engines)
}

fn load_manifest(path: &Path) -> Result<Vec<Clip>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with("//"))
        .map(|(i, l)| serde_json::from_str(l).with_context(|| format!("{}:{}", path.display(), i + 1)))
        .collect()
}

fn load_vocab(args: &Args) -> Result<Vec<String>> {
    let mut terms = Vec::new();
    if let Some(path) = &args.vocab {
        let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        terms.extend(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from));
    }
    if let Some(root) = &args.projects {
        terms.extend(index_projects(root)?);
    }
    Ok(terms)
}

/// Read a WAV file as 16 kHz mono f32, downmixing and resampling if needed.
fn load_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels as usize;
    if channels == 0 {
        bail!("{} has no channels", path.display());
    }
    let mono: Vec<f32> = samples.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
    Ok(resample(&mono, spec.sample_rate, SAMPLE_RATE))
}

fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let len = (input.len() as f64 / ratio) as usize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;
            let a = input[idx];
            let b = *input.get(idx + 1).unwrap_or(&a);
            a + (b - a) * frac
        })
        .collect()
}
