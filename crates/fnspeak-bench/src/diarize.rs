//! fnspeak-diarize: score how well a meeting's far-side voices are told
//! apart, from recordings where who spoke when is already known.
//!
//! Each recording goes through the same steps as a live meeting's system
//! audio: cut into utterances at pauses, each utterance fingerprinted and
//! grouped by the speaker labeller. The labels are then compared with the
//! reference. Speech-to-text is left out unless `--parakeet` is given, so
//! every utterance counts as speech (the app skips the ones that transcribe
//! to nothing).
//!
//! The manifest is tab-separated, one recording per line:
//!
//!   <id>  <16 kHz WAV>  <reference>
//!
//! and a reference has one line per stretch of speech:
//!
//!   <start seconds>  <end seconds>  <speaker>  [what was said]
//!
//! Scores, per recording and overall:
//!   DER      diarization error rate: missed speech + false alarm + wrong
//!            speaker, over the reference's speech time. Overlapping speech
//!            counts once per speaker, so talking over each other is a miss.
//!   wrong    the wrong-speaker part alone, which is what the labeller owns.
//!   floor    the wrong-speaker part if every utterance had gone to whoever
//!            spoke most of it: what cutting at pauses costs by itself.
//!   voices   how many speakers were found, against how many there were.
//!   split    people who ended up as two or more voices.
//!   merged   people with no voice of their own, folded into someone else's.

#[allow(dead_code)]
mod metrics;

use anyhow::{bail, Context as _, Result};
use clap::Parser;
use fnspeak_core::meeting::{Segmenter, VadConfig};
use fnspeak_core::speakers::{
    cosine, LabellerConfig, SherpaEmbedder, SpeakerLabeller, VoiceEmbedder, VoiceLabeller, MAX_SPEAKERS, MIN_FINGERPRINT_MS,
    NEW_VOICE_MS, SPEAKER_MATCH_THRESHOLD,
};
use fnspeak_core::stt::{is_silent, sanitize, ParakeetConfig, ParakeetEngine, SttEngine, SttHints, SAMPLE_RATE};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(about = "Score meeting speaker labelling on recordings with known speakers")]
struct Args {
    /// Tab-separated list of recordings: id, WAV, reference.
    #[arg(long)]
    manifest: PathBuf,
    /// The sherpa-onnx speaker-embedding model the app uses.
    #[arg(long)]
    model: PathBuf,
    /// Keep utterance fingerprints here, so later runs skip the model.
    #[arg(long)]
    cache: Option<PathBuf>,
    #[arg(long, default_value_t = SPEAKER_MATCH_THRESHOLD)]
    threshold: f32,
    #[arg(long, default_value_t = MIN_FINGERPRINT_MS)]
    min_fingerprint_ms: u32,
    #[arg(long, default_value_t = NEW_VOICE_MS)]
    new_voice_ms: u32,
    #[arg(long, default_value_t = MAX_SPEAKERS)]
    max_speakers: usize,
    /// Try each of these thresholds (comma-separated) and print one line each.
    #[arg(long, value_delimiter = ',')]
    sweep_threshold: Vec<f32>,
    /// Try each of these fingerprint minimums too.
    #[arg(long, value_delimiter = ',')]
    sweep_min_ms: Vec<u32>,
    /// The pause that ends a far-side utterance, if not the app's.
    #[arg(long)]
    end_silence_ms: Option<u32>,
    /// The longest far-side utterance, if not the app's.
    #[arg(long)]
    max_utterance_ms: Option<u32>,
    /// Scale each recording first so its loud speech sits at this level
    /// (the RMS of its 95th-percentile 20 ms frame; call audio is around
    /// 0.1). 0 leaves the recording as it is.
    #[arg(long, default_value_t = 0.0)]
    level: f32,
    /// Parakeet model folder. With it each utterance is transcribed too:
    /// the ones that come out empty are dropped the way the app drops them,
    /// and the words are scored if the reference has them.
    #[arg(long)]
    parakeet: Option<PathBuf>,
    /// Seconds either side of each reference boundary left unscored.
    #[arg(long, default_value_t = 0.25)]
    collar: f32,
    /// Also print how same-speaker and different-speaker utterances score
    /// against each other, which is what the threshold has to separate.
    #[arg(long)]
    pairs: bool,
    /// Write per-utterance labels and the labeller's diagnostics here.
    #[arg(long)]
    details: Option<PathBuf>,
}

/// Scoring resolution.
const FRAME_MS: u64 = 10;
const FRAME_SAMPLES: u64 = SAMPLE_RATE as u64 * FRAME_MS / 1000;
/// Nothing shorter is ever fingerprinted, whatever the sweep asks for.
const EMBED_FLOOR_MS: u32 = 400;
/// A voice or a person with less than this share of the speech is a stray.
const MAIN_SHARE: f64 = 0.02;

#[derive(Serialize, Deserialize)]
struct Utt {
    start: u64,
    len: usize,
    emb: Option<Vec<f32>>,
    /// What the speech model heard, when it was asked.
    #[serde(default)]
    text: Option<String>,
}

struct Recording {
    id: String,
    utts: Vec<Utt>,
    reference: Reference,
    /// Utterances left out because they transcribed to nothing.
    wordless: usize,
    /// Word errors and reference words, when both sides have words.
    words: Option<(usize, usize)>,
}

struct Reference {
    speakers: Vec<String>,
    /// Per frame, one bit per speaker talking.
    talking: Vec<u32>,
    /// Per frame, false inside a collar.
    scored: Vec<bool>,
    /// Everything said, in order of when each stretch began, if the
    /// reference has a fourth column of words.
    words: String,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut vad = VadConfig::default().far_side();
    if let Some(ms) = args.end_silence_ms {
        vad.end_silence_ms = ms;
    }
    if let Some(ms) = args.max_utterance_ms {
        vad.max_utterance_ms = ms;
    }
    let floor = args.sweep_min_ms.iter().copied().chain([args.min_fingerprint_ms]).min().unwrap_or(0);
    if floor < EMBED_FLOOR_MS {
        bail!("fingerprint minimums under {EMBED_FLOOR_MS} ms aren't supported");
    }

    let manifest = fs::read_to_string(&args.manifest).with_context(|| format!("reading {}", args.manifest.display()))?;
    let mut embedder = SherpaEmbedder::new(&args.model);
    let mut stt = None;
    let mut recordings = Vec::new();
    for line in manifest.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [id, wav, reference] = fields[..] else { bail!("manifest line needs id, wav, reference: {line}") };
        let (mut utts, samples) = utterances(id, Path::new(wav), &vad, &args, &mut embedder, &mut stt)?;
        let reference = read_reference(Path::new(reference), samples, args.collar)?;
        // The app stores nothing for an utterance with no words in it.
        let heard = utts.len();
        utts.retain(|u| u.text.as_ref().is_none_or(|t| !t.trim().is_empty()));
        let said = utts.iter().filter_map(|u| u.text.as_deref()).collect::<Vec<_>>().join(" ");
        let words = (!said.is_empty() && !reference.words.is_empty()).then(|| metrics::word_errors(&reference.words, &said));
        recordings.push(Recording { id: id.to_string(), utts, reference, wordless: heard, words });
        let r = recordings.last_mut().unwrap();
        r.wordless -= r.utts.len();
    }
    if recordings.is_empty() {
        bail!("no recordings in {}", args.manifest.display());
    }

    if args.pairs {
        print_pairs(&recordings);
    }

    let base = LabellerConfig {
        threshold: args.threshold,
        min_fingerprint_ms: args.min_fingerprint_ms,
        new_voice_ms: args.new_voice_ms,
        max_speakers: args.max_speakers,
    };
    if args.sweep_threshold.is_empty() && args.sweep_min_ms.is_empty() {
        let scores: Vec<Score> = recordings.iter().map(|r| run(r, base, args.details.as_deref())).collect::<Result<_>>()?;
        print_report(&recordings, &scores, base);
        return Ok(());
    }

    let thresholds = if args.sweep_threshold.is_empty() { vec![args.threshold] } else { args.sweep_threshold.clone() };
    let minimums = if args.sweep_min_ms.is_empty() { vec![args.min_fingerprint_ms] } else { args.sweep_min_ms.clone() };
    println!("thresh  min_ms    DER  +-sd   wrong  +-sd   floor  voices-people  |off|  split  merged  strays");
    for &min_fingerprint_ms in &minimums {
        for &threshold in &thresholds {
            let config = LabellerConfig { threshold, min_fingerprint_ms, ..base };
            let scores: Vec<Score> = recordings.iter().map(|r| run(r, config, None)).collect::<Result<_>>()?;
            let der: Vec<f64> = scores.iter().map(Score::der).collect();
            let wrong: Vec<f64> = scores.iter().map(Score::wrong).collect();
            let floor: Vec<f64> = scores.iter().map(|s| s.floor).collect();
            let off: Vec<f64> = scores.iter().map(|s| s.main_voices as f64 - s.people as f64).collect();
            let abs: Vec<f64> = off.iter().map(|o| o.abs()).collect();
            println!(
                "{threshold:>6.2}  {min_fingerprint_ms:>6}  {:>5.1}  {:>4.1}   {:>5.1}  {:>4.1}   {:>5.1}  {:>+13.2}  {:>5.2}  {:>5}  {:>6}  {:>6.1}",
                100.0 * mean(&der),
                100.0 * sd(&der),
                100.0 * mean(&wrong),
                100.0 * sd(&wrong),
                100.0 * mean(&floor),
                mean(&off),
                mean(&abs),
                scores.iter().map(|s| s.split).sum::<usize>(),
                scores.iter().map(|s| s.merged).sum::<usize>(),
                scores.iter().map(|s| (s.voices - s.main_voices.min(s.voices)) as f64).sum::<f64>() / scores.len() as f64,
            );
        }
    }
    Ok(())
}

/// Cut a recording into utterances the way a meeting does and fingerprint
/// them, or read that back from the cache. Also returns its length.
fn utterances(
    id: &str,
    wav: &Path,
    vad: &VadConfig,
    args: &Args,
    embedder: &mut SherpaEmbedder,
    stt: &mut Option<ParakeetEngine>,
) -> Result<(Vec<Utt>, u64)> {
    #[derive(Serialize, Deserialize)]
    struct Cached {
        samples: u64,
        utts: Vec<Utt>,
    }
    let cache = args.cache.as_ref().map(|dir| {
        let model = args.model.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        dir.join(format!("{id}-{model}-s{}-u{}-l{}{}.json", vad.end_silence_ms, vad.max_utterance_ms, args.level, if args.parakeet.is_some() { "-stt" } else { "" }))
    });
    if let Some(file) = cache.as_ref().filter(|f| f.exists()) {
        let cached: Cached = serde_json::from_slice(&fs::read(file)?).with_context(|| format!("reading {}", file.display()))?;
        return Ok((cached.utts, cached.samples));
    }

    let audio = read_wav(wav, args.level)?;
    let mut segmenter = Segmenter::new(*vad);
    // A tenth of a second at a time, about what the app's audio taps deliver.
    let mut cut: Vec<_> = audio.chunks(SAMPLE_RATE as usize / 10).flat_map(|c| segmenter.push(c)).collect();
    cut.extend(segmenter.flush());
    let floor = EMBED_FLOOR_MS as usize * SAMPLE_RATE as usize / 1000;
    let utts: Vec<Utt> = cut
        .into_iter()
        .map(|u| {
            let emb = if u.audio.len() >= floor { embedder.embed(&u.audio) } else { None };
            let text = match &args.parakeet {
                Some(dir) => Some(transcribe(stt, dir, &u.audio)?),
                None => None,
            };
            Ok(Utt { start: u.start_sample, len: u.audio.len(), emb, text })
        })
        .collect::<Result<_>>()?;
    eprintln!("{id}: {} utterances from {:.0} min", utts.len(), audio.len() as f64 / SAMPLE_RATE as f64 / 60.0);
    let cached = Cached { samples: audio.len() as u64, utts };
    if let Some(file) = &cache {
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, serde_json::to_vec(&cached)?)?;
    }
    Ok((cached.utts, cached.samples))
}

/// One utterance through the speech model, as a meeting would: silence
/// isn't sent, and what comes back is tidied the same way.
fn transcribe(stt: &mut Option<ParakeetEngine>, dir: &Path, audio: &[f32]) -> Result<String> {
    if is_silent(audio) {
        return Ok(String::new());
    }
    if stt.is_none() {
        // Two threads: this runs beside other work.
        *stt = Some(ParakeetEngine::load(ParakeetConfig { threads: 2, ..ParakeetConfig::new(dir) })?);
    }
    let text = stt.as_mut().unwrap().transcribe(audio, &SttHints::default())?;
    Ok(sanitize(&text, audio.len() as f32 / SAMPLE_RATE as f32))
}

fn read_wav(path: &Path, level: f32) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE {
        bail!("{} is {} Hz, not {SAMPLE_RATE}", path.display(), spec.sample_rate);
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels as usize;
    let mut audio: Vec<f32> = samples.chunks(channels).map(|c| c.iter().sum::<f32>() / channels as f32).collect();
    if level > 0.0 {
        let mut loudness: Vec<f32> =
            audio.chunks(SAMPLE_RATE as usize / 50).map(|f| (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt()).collect();
        loudness.sort_by(f32::total_cmp);
        let loud = loudness.get(loudness.len() * 95 / 100).copied().unwrap_or(0.0);
        if loud > 0.0 {
            let gain = level / loud;
            audio.iter_mut().for_each(|s| *s = (*s * gain).clamp(-1.0, 1.0));
        }
    }
    Ok(audio)
}

fn read_reference(path: &Path, samples: u64, collar: f32) -> Result<Reference> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut speakers: Vec<String> = Vec::new();
    let mut turns = Vec::new();
    let mut said: Vec<(f64, &str)> = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut fields = line.splitn(4, '\t');
        let (Some(start), Some(end), Some(who)) = (fields.next(), fields.next(), fields.next()) else {
            bail!("reference line needs start, end, speaker: {line}")
        };
        let (start, end): (f64, f64) = (start.trim().parse()?, end.trim().parse()?);
        said.push((start, fields.next().unwrap_or("")));
        let index = speakers.iter().position(|s| s == who).unwrap_or_else(|| {
            speakers.push(who.to_string());
            speakers.len() - 1
        });
        if index >= 32 {
            bail!("more than 32 speakers in {}", path.display());
        }
        turns.push((start, end, index));
    }
    let frame = |seconds: f64| (seconds * 1000.0 / FRAME_MS as f64).round().max(0.0) as usize;
    let frames = (samples / FRAME_SAMPLES) as usize;
    let frames = frames.max(turns.iter().map(|t| frame(t.1)).max().unwrap_or(0));
    let mut talking = vec![0u32; frames];
    let mut scored = vec![true; frames];
    for &(start, end, who) in &turns {
        talking[frame(start)..frame(end)].iter_mut().for_each(|t| *t |= 1 << who);
        for edge in [start, end] {
            let (from, to) = (frame(edge - collar as f64), frame(edge + collar as f64).min(frames));
            scored[from..to].iter_mut().for_each(|s| *s = false);
        }
    }
    said.sort_by(|a, b| a.0.total_cmp(&b.0));
    let words = said.iter().map(|s| s.1.trim()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    Ok(Reference { speakers, talking, scored, words })
}

/// Hands the labeller the fingerprint the bench already has.
struct Replay(Arc<Mutex<Option<Vec<f32>>>>);

impl VoiceEmbedder for Replay {
    fn embed(&mut self, _audio: &[f32]) -> Option<Vec<f32>> {
        self.0.lock().unwrap().take()
    }
}

#[derive(Default)]
struct Score {
    /// Reference speech, in speaker-frames.
    speech: u64,
    miss: u64,
    false_alarm: u64,
    wrong: u64,
    /// The wrong-speaker rate with every utterance given to whoever spoke most of it.
    floor: f64,
    people: usize,
    voices: usize,
    main_voices: usize,
    split: usize,
    merged: usize,
    utterances: usize,
    /// Utterances too short to fingerprint.
    short: usize,
    /// Share of utterance time in utterances where a second person has over a second.
    shared: f64,
}

impl Score {
    fn der(&self) -> f64 {
        (self.miss + self.false_alarm + self.wrong) as f64 / self.speech.max(1) as f64
    }
    fn wrong(&self) -> f64 {
        self.wrong as f64 / self.speech.max(1) as f64
    }
}

/// Label one recording with the app's labeller and score it.
fn run(recording: &Recording, config: LabellerConfig, details: Option<&Path>) -> Result<Score> {
    let reference = &recording.reference;
    let next = Arc::new(Mutex::new(None));
    let mut labeller = VoiceLabeller::with_config(Box::new(Replay(next.clone())), config);
    if let Some(dir) = details {
        fs::create_dir_all(dir)?;
        labeller = labeller.with_diagnostics(dir.join(format!("{}.speakers.txt", recording.id)));
    }
    let longest = recording.utts.iter().map(|u| u.len).max().unwrap_or(0);
    let silence = vec![0.0f32; longest];

    // Voice 0 is "others": far-side speech before any voice was told apart.
    let mut labels: Vec<usize> = Vec::with_capacity(recording.utts.len());
    for utt in &recording.utts {
        *next.lock().unwrap() = utt.emb.clone();
        let label = labeller.label(&silence[..utt.len], (utt.start * 1000 / SAMPLE_RATE as u64) as i64);
        labels.push(match label {
            Some(l) => l.trim_start_matches("Speaker ").parse::<usize>().context("an unexpected label")?,
            None => 0,
        });
    }
    labeller.finish();
    let voices = labeller.voices().len();

    let mut score = tally(reference, &recording.utts, &labels, voices + 1);
    score.voices = voices;
    score.utterances = recording.utts.len();
    score.short = recording.utts.iter().filter(|u| (u.len as u64 * 1000) < config.min_fingerprint_ms as u64 * SAMPLE_RATE as u64).count();

    // What each utterance holds, by the reference.
    let people = reference.speakers.len();
    let mut dominant = Vec::with_capacity(recording.utts.len());
    let (mut shared, mut total) = (0u64, 0u64);
    let mut rows = String::from("start_s\tseconds\tlabel\tmostly\tshare\tpeople_over_1s\n");
    for (utt, label) in recording.utts.iter().zip(&labels) {
        let mut each = vec![0u64; people];
        for f in frames_of(utt, reference.talking.len()) {
            (0..people).filter(|p| reference.talking[f] >> p & 1 == 1).for_each(|p| each[p] += 1);
        }
        let most = (0..people).max_by_key(|&p| each[p]).unwrap_or(0);
        let over_1s = each.iter().filter(|&&n| n * FRAME_MS >= 1000).count();
        total += utt.len as u64;
        if over_1s > 1 {
            shared += utt.len as u64;
        }
        dominant.push(if each[most] > 0 { most + 1 } else { 0 });
        let who = if each[most] > 0 { reference.speakers[most].as_str() } else { "-" };
        let share = each[most] as f64 / each.iter().sum::<u64>().max(1) as f64;
        let _ = writeln!(rows, "{:.2}\t{:.2}\t{label}\t{who}\t{share:.2}\t{over_1s}", utt.start as f64 / SAMPLE_RATE as f64, utt.len as f64 / SAMPLE_RATE as f64);
    }
    score.shared = shared as f64 / total.max(1) as f64;
    score.floor = tally(reference, &recording.utts, &dominant, people + 1).wrong();
    if let Some(dir) = details {
        fs::write(dir.join(format!("{}.utterances.tsv", recording.id)), rows)?;
    }
    Ok(score)
}

fn frames_of(utt: &Utt, frames: usize) -> std::ops::Range<usize> {
    let start = ((utt.start / FRAME_SAMPLES) as usize).min(frames);
    let end = (((utt.start + utt.len as u64) / FRAME_SAMPLES) as usize).min(frames);
    start..end
}

/// Compare labels with the reference, pairing voices with people whichever
/// way gives the most agreement.
fn tally(reference: &Reference, utts: &[Utt], labels: &[usize], voices: usize) -> Score {
    let people = reference.speakers.len();
    let frames = reference.talking.len();
    let mut heard: Vec<Option<usize>> = vec![None; frames];
    for (utt, &label) in utts.iter().zip(labels) {
        heard[frames_of(utt, frames)].iter_mut().for_each(|h| *h = Some(label));
    }

    let mut score = Score { people, ..Default::default() };
    // overlap[voice][person]: frames where the voice was heard and the person was talking.
    let mut overlap = vec![vec![0u64; people]; voices];
    let mut voice_time = vec![0u64; voices];
    let mut person_time = vec![0u64; people];
    let mut matched_at_all = 0u64;
    for f in (0..frames).filter(|&f| reference.scored[f]) {
        let talking = reference.talking[f];
        let n = talking.count_ones() as u64;
        score.speech += n;
        (0..people).filter(|p| talking >> p & 1 == 1).for_each(|p| person_time[p] += 1);
        match heard[f] {
            Some(voice) => {
                voice_time[voice] += 1;
                (0..people).filter(|p| talking >> p & 1 == 1).for_each(|p| overlap[voice][p] += 1);
                score.miss += n.saturating_sub(1);
                if n == 0 {
                    score.false_alarm += 1;
                } else {
                    matched_at_all += 1;
                }
            }
            None => score.miss += n,
        }
    }

    // Best one-to-one pairing, by trying every set of people already taken.
    let sets = 1usize << people;
    let mut best = vec![vec![0u64; sets]; voices + 1];
    for voice in (0..voices).rev() {
        for taken in 0..sets {
            let mut top = best[voice + 1][taken];
            for p in (0..people).filter(|p| taken >> p & 1 == 0) {
                top = top.max(overlap[voice][p] + best[voice + 1][taken | 1 << p]);
            }
            best[voice][taken] = top;
        }
    }
    score.wrong = matched_at_all - best[0][0];

    let heard_total: u64 = voice_time.iter().sum();
    let speech_total: u64 = person_time.iter().sum();
    let main: Vec<usize> = (0..voices).filter(|&v| voice_time[v] as f64 >= MAIN_SHARE * heard_total as f64 && voice_time[v] > 0).collect();
    score.main_voices = main.len();
    // A voice belongs to whoever it mostly is.
    let mut owned = vec![0usize; people];
    for &v in &main {
        if let Some(p) = (0..people).max_by_key(|&p| overlap[v][p]).filter(|&p| overlap[v][p] > 0) {
            owned[p] += 1;
        }
    }
    for p in (0..people).filter(|&p| person_time[p] as f64 >= MAIN_SHARE * speech_total as f64) {
        match owned[p] {
            0 => score.merged += 1,
            1 => {}
            _ => score.split += 1,
        }
    }
    score
}

fn print_report(recordings: &[Recording], scores: &[Score], config: LabellerConfig) {
    println!(
        "threshold {}  min_fingerprint_ms {}  new_voice_ms {}  max_speakers {}",
        config.threshold, config.min_fingerprint_ms, config.new_voice_ms, config.max_speakers
    );
    println!("recording     DER   miss  false  wrong  floor  people  voices  (all)  split  merged  utts  short  shared");
    for (r, s) in recordings.iter().zip(scores) {
        let speech = s.speech.max(1) as f64;
        println!(
            "{:<10}  {:>5.1}  {:>5.1}  {:>5.1}  {:>5.1}  {:>5.1}  {:>6}  {:>6}  {:>5}  {:>5}  {:>6}  {:>4}  {:>4.0}%  {:>5.0}%",
            r.id,
            100.0 * s.der(),
            100.0 * s.miss as f64 / speech,
            100.0 * s.false_alarm as f64 / speech,
            100.0 * s.wrong(),
            100.0 * s.floor,
            s.people,
            s.main_voices,
            s.voices,
            s.split,
            s.merged,
            s.utterances,
            100.0 * s.short as f64 / s.utterances.max(1) as f64,
            100.0 * s.shared,
        );
    }
    let der: Vec<f64> = scores.iter().map(Score::der).collect();
    let wrong: Vec<f64> = scores.iter().map(Score::wrong).collect();
    let floor: Vec<f64> = scores.iter().map(|s| s.floor).collect();
    let off: Vec<f64> = scores.iter().map(|s| s.main_voices as f64 - s.people as f64).collect();
    let abs: Vec<f64> = off.iter().map(|o| o.abs()).collect();
    let spread = |v: &[f64]| {
        format!(
            "mean {:.1}  sd {:.1}  min {:.1}  max {:.1}",
            100.0 * mean(v),
            100.0 * sd(v),
            100.0 * v.iter().copied().fold(f64::INFINITY, f64::min),
            100.0 * v.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        )
    };
    let speech: u64 = scores.iter().map(|s| s.speech).sum();
    let errors: u64 = scores.iter().map(|s| s.miss + s.false_alarm + s.wrong).sum();
    println!("\n{} recordings", scores.len());
    println!("DER    {}  (all speech pooled: {:.1})", spread(&der), 100.0 * errors as f64 / speech.max(1) as f64);
    println!("wrong  {}", spread(&wrong));
    println!("floor  {}", spread(&floor));
    println!(
        "voices found minus people: mean {:+.2}, off by {:.2} on average; right count in {} of {}",
        mean(&off),
        mean(&abs),
        off.iter().filter(|o| **o == 0.0).count(),
        off.len()
    );
    let wordless: usize = recordings.iter().map(|r| r.wordless).sum();
    if wordless > 0 {
        println!("utterances with no words in them, left out: {wordless}");
    }
    let words: Vec<(usize, usize)> = recordings.iter().filter_map(|r| r.words).collect();
    if !words.is_empty() {
        let each: Vec<String> = words.iter().map(|w| format!("{:.1}", 100.0 * w.0 as f64 / w.1.max(1) as f64)).collect();
        let (errors, total) = words.iter().fold((0, 0), |a, w| (a.0 + w.0, a.1 + w.1));
        println!("word error rate, everything said in order: {:.1}%  (per recording: {})", 100.0 * errors as f64 / total.max(1) as f64, each.join(" "));
    }
    println!(
        "people split in two or more: {}   people merged into someone else: {}   (of {})",
        scores.iter().map(|s| s.split).sum::<usize>(),
        scores.iter().map(|s| s.merged).sum::<usize>(),
        scores.iter().map(|s| s.people).sum::<usize>()
    );
}

/// How utterances that are nearly all one person score against each other,
/// by length. The threshold has to sit between "same" and "different".
fn print_pairs(recordings: &[Recording]) {
    let bands: [(&str, f64, f64); 4] = [("under 1.5 s", 0.0, 1.5), ("1.5 to 3 s", 1.5, 3.0), ("3 to 8 s", 3.0, 8.0), ("8 s and up", 8.0, f64::INFINITY)];
    let mut same = vec![Vec::new(); bands.len()];
    let mut different = vec![Vec::new(); bands.len()];
    for recording in recordings {
        let reference = &recording.reference;
        let people = reference.speakers.len();
        // (person, band, fingerprint) for utterances at least 90% one person.
        let mut clean: Vec<(usize, usize, &Vec<f32>)> = Vec::new();
        for utt in &recording.utts {
            let Some(emb) = &utt.emb else { continue };
            let mut each = vec![0u64; people];
            for f in frames_of(utt, reference.talking.len()) {
                (0..people).filter(|p| reference.talking[f] >> p & 1 == 1).for_each(|p| each[p] += 1);
            }
            let total: u64 = each.iter().sum();
            let Some(most) = (0..people).max_by_key(|&p| each[p]) else { continue };
            if total == 0 || (each[most] as f64) < 0.9 * total as f64 {
                continue;
            }
            let seconds = utt.len as f64 / SAMPLE_RATE as f64;
            let band = bands.iter().position(|b| seconds >= b.1 && seconds < b.2).unwrap_or(0);
            clean.push((most, band, emb));
        }
        for (i, a) in clean.iter().enumerate() {
            for b in &clean[i + 1..] {
                // The shorter of the two decides the band.
                let band = a.1.min(b.1);
                let score = cosine(a.2, b.2);
                if a.0 == b.0 { same[band].push(score) } else { different[band].push(score) }
            }
        }
    }
    println!("similarity between single-speaker utterances (5th, 25th, 50th, 75th, 95th percentile)");
    for (i, band) in bands.iter().enumerate() {
        for (name, scores) in [("same", &mut same[i]), ("different", &mut different[i])] {
            scores.sort_by(f32::total_cmp);
            let at = |q: f64| scores.get(((scores.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(f32::NAN);
            println!(
                "{:<12} {name:<9}  {:>5.2} {:>5.2} {:>5.2} {:>5.2} {:>5.2}   n={}",
                band.0,
                at(0.05),
                at(0.25),
                at(0.5),
                at(0.75),
                at(0.95),
                scores.len()
            );
        }
    }
    println!();
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

fn sd(v: &[f64]) -> f64 {
    let m = mean(v);
    (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len().max(2) - 1) as f64).sqrt()
}
