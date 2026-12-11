// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Live meeting transcription.
//!
//! The app feeds two streams: the microphone (the user) and the audio the
//! computer plays (everyone else on the call). Mic speech is "me". System
//! audio is "others", or "Speaker 1", "Speaker 2" and so on when a
//! [`SpeakerLabeller`] is there to tell the far-side voices apart.
//! Each stream is cut into utterances at pauses, and each utterance goes
//! through speech-to-text and the rule-based filter (never the cleanup
//! model) and lands in the notes store as a segment.
//!
//! When the meeting ends, the far-side voices are put to names where the
//! transcript makes clear who's who (see [`crate::speaker_names`]), and a
//! name the user gave a voice while recording sticks to it. Voice
//! fingerprints stay in memory and go with the session; only names are
//! stored.
//!
//! Mic speech that is really the far side played out loud and heard again
//! is left out (see [`crate::echo`]): a mic utterance waits until the far
//! side's audio for the same moment has arrived, is compared with it, and
//! is dropped, or cut down to the user's own speech, when the far side
//! explains it. When the meeting ends, mic lines whose words are mostly
//! what the far side was saying at the time go too.
//!
//! Audio callbacks only copy samples into a channel. Cutting and
//! transcription happen on the session's own worker thread.

use crate::echo::{self, Decision, EchoCheck, Verdict};
use crate::notes::{NotesStore, Segment, SPEAKER_ME, SPEAKER_OTHERS};
use crate::pipeline::Pipeline;
use crate::speaker_names::{self, Line};
use crate::speakers::{speaker_label, split_words, Relabelling, SpeakerLabeller, UtteranceCounts, Voice};
use crate::stt::{sound_check, TimedWord, SAMPLE_RATE};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSource {
    Mic,
    System,
}

impl AudioSource {
    pub fn speaker(self) -> &'static str {
        match self {
            AudioSource::Mic => SPEAKER_ME,
            AudioSource::System => SPEAKER_OTHERS,
        }
    }
}

/// Turns one utterance into (raw, filtered) text.
pub trait Transcriber: Send {
    fn transcribe(&mut self, audio: &[f32]) -> Result<(String, String), String>;

    /// The same, plus when each word of the raw text starts, if that's
    /// known: exactly the raw text's words in order, or none.
    fn transcribe_timed(&mut self, audio: &[f32]) -> Result<(String, String, Vec<TimedWord>), String> {
        let (raw, text) = self.transcribe(audio)?;
        Ok((raw, text, Vec::new()))
    }

    /// The filtered text for part of an utterance's raw text, for when an
    /// utterance is divided between speakers after the fact.
    fn refilter(&mut self, raw: &str) -> String {
        raw.to_string()
    }
}

/// Transcribes through the engine's pipeline, sharing its speech model and
/// vocabulary with dictation. File-backed engines snapshot the pipeline
/// before running the recognizer.
pub struct PipelineTranscriber {
    pub pipeline: Arc<Mutex<Pipeline>>,
    /// Picks vocabulary hints, like the window title does for dictation:
    /// the meeting title and participant names.
    pub context: String,
}

impl Transcriber for PipelineTranscriber {
    fn transcribe(&mut self, audio: &[f32]) -> Result<(String, String), String> {
        self.transcribe_timed(audio).map(|(raw, filtered, _)| (raw, filtered))
    }

    fn transcribe_timed(&mut self, audio: &[f32]) -> Result<(String, String, Vec<TimedWord>), String> {
        let mut shared = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let mut pipeline = match shared.snapshot(false, false) {
            Ok(pipeline) => pipeline,
            // Also used with in-memory pipelines, which cannot be reopened.
            Err(_) => return shared.transcribe_verbatim_timed(audio, &self.context).map_err(|e| e.to_string()),
        };
        drop(shared);
        pipeline.transcribe_verbatim_timed(audio, &self.context).map_err(|e| e.to_string())
    }

    fn refilter(&mut self, raw: &str) -> String {
        let pipeline = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        pipeline.filter_verbatim(raw).unwrap_or_else(|_| raw.to_string())
    }
}

/// Told about each segment as it's stored, from the worker thread.
pub trait SegmentListener: Send + Sync {
    fn segment(&self, segment: &Segment);
}

#[derive(Clone, Copy, Debug)]
pub struct VadConfig {
    pub frame_ms: u32,
    /// A pause this long ends an utterance.
    pub end_silence_ms: u32,
    /// Utterances are cut at the quietest recent moment past this length.
    pub max_utterance_ms: u32,
    /// Shorter bursts (clicks, coughs, keyboard) are dropped.
    pub min_speech_ms: u32,
    /// Audio kept from just before speech starts, so first syllables survive.
    pub pre_roll_ms: u32,
    /// Frames quieter than this are never speech, whatever the noise floor.
    pub min_rms: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        VadConfig { frame_ms: 20, end_silence_ms: 700, max_utterance_ms: 30_000, min_speech_ms: 250, pre_roll_ms: 200, min_rms: 0.006 }
    }
}

/// With voices being told apart, far-side audio is cut at shorter pauses
/// and into shorter stretches. An utterance gets one speaker label, and at
/// the usual pause people who answer each other quickly land in the same
/// utterance, which then goes to whoever spoke most of it and muddies that
/// voice for later matches. Cutting finer about halves the speech given to
/// the wrong person, for slightly worse transcription of each piece.
pub const FAR_SIDE_END_SILENCE_MS: u32 = 400;
pub const FAR_SIDE_MAX_UTTERANCE_MS: u32 = 15_000;

impl VadConfig {
    /// This config, cut finer for far-side audio whose voices are labelled.
    pub fn far_side(self) -> Self {
        VadConfig {
            end_silence_ms: self.end_silence_ms.min(FAR_SIDE_END_SILENCE_MS),
            max_utterance_ms: self.max_utterance_ms.min(FAR_SIDE_MAX_UTTERANCE_MS),
            ..self
        }
    }

    fn samples(&self, ms: u32) -> usize {
        (ms as u64 * SAMPLE_RATE as u64 / 1000) as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Utterance {
    /// Offset of the first sample from the start of the stream.
    pub start_sample: u64,
    pub audio: Vec<f32>,
}

impl Utterance {
    pub fn started_ms(&self) -> i64 {
        (self.start_sample * 1000 / SAMPLE_RATE as u64) as i64
    }

    pub fn ended_ms(&self) -> i64 {
        ((self.start_sample + self.audio.len() as u64) * 1000 / SAMPLE_RATE as u64) as i64
    }
}

/// Long enough to span a pause between words, short enough that a fan
/// switching on stops counting as speech within a few seconds.
const NOISE_WINDOW_MS: u32 = 5000;

struct Current {
    start_sample: u64,
    audio: Vec<f32>,
    /// Per frame: RMS and whether it counted as speech.
    frames: Vec<(f32, bool)>,
    trailing_silence: usize,
}

/// Energy-based voice activity detection for one stream. Speech is a frame
/// well above the running noise floor; an utterance ends after a pause.
pub struct Segmenter {
    config: VadConfig,
    frame_len: usize,
    partial: Vec<f32>,
    /// Samples processed so far, in whole frames.
    position: u64,
    /// RMS of recent frames. Their minimum is the noise floor: even
    /// continuous speech dips to it between words.
    recent_rms: VecDeque<f32>,
    pre_roll: VecDeque<f32>,
    current: Option<Current>,
}

impl Segmenter {
    pub fn new(config: VadConfig) -> Self {
        let frame_len = config.samples(config.frame_ms).max(1);
        Segmenter {
            config,
            frame_len,
            partial: Vec::new(),
            position: 0,
            recent_rms: VecDeque::new(),
            pre_roll: VecDeque::new(),
            current: None,
        }
    }

    /// Take more audio; returns any utterances it completed.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Utterance> {
        let mut done = Vec::new();
        self.partial.extend_from_slice(samples);
        let whole = self.partial.len() / self.frame_len * self.frame_len;
        let frames: Vec<f32> = self.partial.drain(..whole).collect();
        for frame in frames.chunks(self.frame_len) {
            if let Some(u) = self.frame(frame) {
                done.push(u);
            }
        }
        done
    }

    /// End of stream: whatever speech is in progress becomes an utterance.
    pub fn flush(&mut self) -> Option<Utterance> {
        let partial = std::mem::take(&mut self.partial);
        let mut cur = self.current.take()?;
        cur.audio.extend_from_slice(&partial);
        self.finish(cur, 0)
    }

    fn frame(&mut self, frame: &[f32]) -> Option<Utterance> {
        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        // Until the window fills, the floor could be the speaker's own voice.
        let window = (NOISE_WINDOW_MS / self.config.frame_ms) as usize;
        let noise_floor = if self.recent_rms.len() >= window { self.recent_rms.iter().copied().fold(f32::INFINITY, f32::min) } else { 0.0 };
        let speech = rms > self.config.min_rms.max(noise_floor * 3.0);
        self.recent_rms.push_back(rms);
        if self.recent_rms.len() > window {
            self.recent_rms.pop_front();
        }
        let frame_start = self.position;
        self.position += frame.len() as u64;

        let Some(cur) = self.current.as_mut() else {
            if speech {
                let pre: Vec<f32> = self.pre_roll.drain(..).collect();
                let mut audio = pre;
                let start_sample = frame_start - audio.len() as u64;
                audio.extend_from_slice(frame);
                self.current = Some(Current { start_sample, audio, frames: vec![(rms, true)], trailing_silence: 0 });
            } else {
                self.pre_roll.extend(frame);
                let keep = self.config.samples(self.config.pre_roll_ms);
                while self.pre_roll.len() > keep {
                    self.pre_roll.pop_front();
                }
            }
            return None;
        };

        cur.audio.extend_from_slice(frame);
        cur.frames.push((rms, speech));
        cur.trailing_silence = if speech { 0 } else { cur.trailing_silence + 1 };

        if cur.trailing_silence * self.config.frame_ms as usize >= self.config.end_silence_ms as usize {
            let cur = self.current.take()?;
            let silence = cur.trailing_silence * self.frame_len;
            // Keep a little of the pause; Whisper does better with a tail.
            let trim = silence.saturating_sub(self.config.samples(self.config.pre_roll_ms));
            return self.finish(cur, trim);
        }
        if cur.audio.len() >= self.config.samples(self.config.max_utterance_ms) {
            return self.split_long();
        }
        None
    }

    /// Cut an over-long utterance at its quietest frame in the last two
    /// seconds, to avoid splitting a word, and carry the rest forward.
    fn split_long(&mut self) -> Option<Utterance> {
        let mut cur = self.current.take()?;
        let window = (2000 / self.config.frame_ms as usize).min(cur.frames.len() - 1);
        let first = cur.frames.len() - window;
        let cut_frame = (first..cur.frames.len()).min_by(|&a, &b| cur.frames[a].0.total_cmp(&cur.frames[b].0)).unwrap_or(cur.frames.len());
        // Frames line up with the audio's end, not its start (pre-roll comes first).
        let offset = cur.audio.len() - cur.frames.len() * self.frame_len;
        let cut = offset + cut_frame * self.frame_len;

        let rest_audio = cur.audio.split_off(cut);
        let rest_frames = cur.frames.split_off(cut_frame);
        if rest_frames.iter().any(|f| f.1) {
            let trailing_silence = rest_frames.iter().rev().take_while(|f| !f.1).count();
            self.current =
                Some(Current { start_sample: cur.start_sample + cut as u64, audio: rest_audio, frames: rest_frames, trailing_silence });
        } else {
            let keep = self.config.samples(self.config.pre_roll_ms);
            self.pre_roll = rest_audio[rest_audio.len().saturating_sub(keep)..].iter().copied().collect();
        }
        cur.trailing_silence = 0;
        self.finish(cur, 0)
    }

    fn finish(&self, mut cur: Current, trim: usize) -> Option<Utterance> {
        let voiced_ms = cur.frames.iter().filter(|f| f.1).count() * self.config.frame_ms as usize;
        if voiced_ms < self.config.min_speech_ms as usize {
            return None;
        }
        cur.audio.truncate(cur.audio.len().saturating_sub(trim));
        Some(Utterance { start_sample: cur.start_sample, audio: cur.audio })
    }
}

enum Msg {
    Audio(AudioSource, Vec<f32>),
    /// How many people are on the far side, learned mid-meeting.
    ExpectVoices(Option<usize>),
    Finish,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionReport {
    pub segments: usize,
    /// Utterances that couldn't be transcribed or stored.
    pub failures: usize,
    pub last_error: Option<String>,
    /// The far-side voices that were told apart, in the order they first
    /// spoke. Empty without a speaker labeller. In memory only.
    pub voices: Vec<Voice>,
    /// Segments given to a different speaker once the whole meeting had
    /// been heard.
    pub relabelled: usize,
    /// Segments divided between speakers at that point.
    pub divided: usize,
    /// Voices given a participant's name from the transcript when the
    /// meeting ended, not counting names the user chose.
    pub named: usize,
    /// Mic utterances not transcribed because they were the far side
    /// played out loud and heard again, and how long they were.
    pub echo_dropped: usize,
    pub echo_dropped_ms: i64,
    /// Mic utterances cut down to the user's own speech, with the far side
    /// heard before or after it left out, and how much was cut.
    pub echo_trimmed: usize,
    pub echo_trimmed_ms: i64,
    /// Mic segments dropped because their words were the far side's.
    pub echo_text_dropped: usize,
    /// How late the far side reached the mic, once clear echoes showed it.
    pub echo_lag_ms: Option<i32>,
}

/// One meeting being recorded. Feed it audio from any thread; call
/// [`finish`](Self::finish) to transcribe what's left and stop the worker.
///
/// Timestamps count samples per source, so each stream should be fed
/// continuously from the start of the meeting, silence included.
pub struct MeetingSession {
    meeting_id: i64,
    tx: Sender<Msg>,
    worker: Option<JoinHandle<SessionReport>>,
}

impl MeetingSession {
    pub fn start(
        meeting_id: i64,
        store: Arc<Mutex<NotesStore>>,
        transcriber: Box<dyn Transcriber>,
        labeller: Option<Box<dyn SpeakerLabeller>>,
        listener: Option<Arc<dyn SegmentListener>>,
        config: VadConfig,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name(format!("meeting-{meeting_id}"))
            .spawn(move || {
                Worker {
                    meeting_id,
                    store,
                    transcriber,
                    labeller,
                    listener,
                    labelled: Vec::new(),
                    live_labels: HashMap::new(),
                    guessed_names: BTreeSet::new(),
                    echo: EchoCheck::new(),
                    waiting_mic: VecDeque::new(),
                    mic_heard: 0,
                    far_lines: Vec::new(),
                    mic_lines: Vec::new(),
                    counts: None,
                    far_spans: Vec::new(),
                    mic_counts: HashMap::new(),
                    report: SessionReport::default(),
                }
                .run(rx, config)
            })
            .expect("spawn meeting worker");
        MeetingSession { meeting_id, tx, worker: Some(worker) }
    }

    pub fn meeting_id(&self) -> i64 {
        self.meeting_id
    }

    /// Queue 16 kHz mono samples. Never blocks.
    pub fn feed(&self, source: AudioSource, samples: Vec<f32>) {
        if !samples.is_empty() {
            let _ = self.tx.send(Msg::Audio(source, samples));
        }
    }

    /// Expect this many people on the far side when the voices are sorted
    /// out at the end (see [`SpeakerLabeller::expect_voices`]). Never blocks.
    pub fn expect_voices(&self, far_side_people: Option<usize>) {
        let _ = self.tx.send(Msg::ExpectVoices(far_side_people));
    }

    /// Transcribe everything still queued or buffered, then stop. Blocks
    /// until the backlog is done.
    pub fn finish(mut self) -> SessionReport {
        let _ = self.tx.send(Msg::Finish);
        self.worker.take().and_then(|w| w.join().ok()).unwrap_or_default()
    }
}

impl Drop for MeetingSession {
    fn drop(&mut self) {
        // Without finish(), the worker still drains and exits on its own.
        let _ = self.tx.send(Msg::Finish);
    }
}

struct Worker {
    meeting_id: i64,
    store: Arc<Mutex<NotesStore>>,
    transcriber: Box<dyn Transcriber>,
    /// Tells far-side voices apart; without one they're all "others".
    labeller: Option<Box<dyn SpeakerLabeller>>,
    listener: Option<Arc<dyn SegmentListener>>,
    /// One entry per utterance the labeller was asked about, in that order:
    /// the segment it became (unless storing failed), its word times, and
    /// the label the labeller gave it (the segment holds a name instead if
    /// the user named that voice).
    labelled: Vec<(Option<Segment>, Vec<TimedWord>, String)>,
    /// Each labelled segment's label as it was first given, by segment id.
    live_labels: HashMap<i64, String>,
    /// The names the first voice was given while recording because only one
    /// other person was invited. Not the user's doing, so the end-of-meeting
    /// pass is free to decide again.
    guessed_names: BTreeSet<String>,
    /// Compares mic utterances with the far side's audio.
    echo: EchoCheck,
    /// Mic utterances waiting for the far side's audio to catch up.
    waiting_mic: VecDeque<Utterance>,
    /// Mic samples received so far.
    mic_heard: u64,
    /// What the far side said and when: (started_ms, ended_ms, text).
    far_lines: Vec<(i64, i64, String)>,
    /// Stored mic segments: (id, started_ms, ended_ms, text).
    mic_lines: Vec<(i64, i64, i64, String)>,
    /// How each utterance went, for the labeller's diagnostics. Only kept
    /// when there's a labeller to hand them to.
    counts: Option<Vec<UtteranceCounts>>,
    /// Every far-side utterance's (started_ms, ended_ms), text or not.
    far_spans: Vec<(i64, i64)>,
    /// Stored mic segment id -> its entry in `counts`.
    mic_counts: HashMap<i64, usize>,
    report: SessionReport,
}

/// The longest phrase looked for when counting a repeated ending.
const REPEAT_MAX_WORDS: usize = 8;

/// How many words at the end of `text` say again the words just before
/// them ("... I don't know. I don't know." ends with 3), and the index (in
/// `text`'s whitespace-separated words) where that second copy starts.
/// Case and punctuation don't count. 0 and `None` when nothing repeats.
fn repeated_tail_at(text: &str) -> (usize, Option<usize>) {
    let keys: Vec<(usize, String)> = text
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| {
            (i, w.replace('\u{2019}', "'").chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>().to_lowercase())
        })
        .filter(|(_, k)| !k.is_empty())
        .collect();
    let n = keys.len();
    let same = |a: &[(usize, String)], b: &[(usize, String)]| a.iter().zip(b).all(|(x, y)| x.1 == y.1);
    match (1..=REPEAT_MAX_WORDS.min(n / 2)).rev().find(|&k| same(&keys[n - 2 * k..n - k], &keys[n - k..])) {
        Some(k) => (k, Some(keys[n - k].0)),
        None => (0, None),
    }
}

/// [`repeated_tail_at`]'s count alone.
#[cfg(test)]
fn repeated_tail(text: &str) -> usize {
    repeated_tail_at(text).0
}

/// A mic utterance waits at most this long (in mic samples past its end)
/// for the far side's audio, so a missing far side doesn't hold it up.
const MIC_WAIT_SAMPLES: u64 = SAMPLE_RATE as u64;

impl Worker {
    fn run(mut self, rx: Receiver<Msg>, config: VadConfig) -> SessionReport {
        let mut mic = Segmenter::new(config);
        let mut system = Segmenter::new(if self.labeller.is_some() { config.far_side() } else { config });
        if self.labeller.is_some() {
            self.counts = Some(Vec::new());
        }
        loop {
            let (source, samples) = match rx.recv() {
                Ok(Msg::Audio(source, samples)) => (source, samples),
                Ok(Msg::ExpectVoices(people)) => {
                    if let Some(labeller) = self.labeller.as_mut() {
                        labeller.expect_voices(people);
                    }
                    continue;
                }
                Ok(Msg::Finish) | Err(_) => break,
            };
            match source {
                AudioSource::Mic => {
                    self.echo.push_mic(&samples);
                    self.mic_heard += samples.len() as u64;
                    self.waiting_mic.extend(mic.push(&samples));
                }
                AudioSource::System => {
                    self.echo.push_system(&samples);
                    for utterance in system.push(&samples) {
                        self.handle(AudioSource::System, utterance, None);
                    }
                }
            }
            self.handle_waiting_mic(false);
        }
        self.waiting_mic.extend(mic.flush());
        if let Some(utterance) = system.flush() {
            self.handle(AudioSource::System, utterance, None);
        }
        self.handle_waiting_mic(true);
        self.drop_echoed_lines();
        if let Some(mut counts) = self.counts.take() {
            for c in counts.iter_mut().filter(|c| c.source == "mic") {
                let (from, to) = (c.started_ms, c.started_ms + c.duration_ms);
                c.far_ms = self.far_spans.iter().map(|&(a, b)| (b.min(to) - a.max(from)).max(0)).sum();
            }
            if let Some(labeller) = self.labeller.as_mut() {
                labeller.utterances(&counts);
            }
        }
        if let Some(labeller) = self.labeller.as_mut() {
            // Everything has been heard now, so say again who said what.
            let relabelling = labeller.second_pass();
            labeller.finish();
            self.report.voices = labeller.voices();
            self.restore_live_labels();
            if let Some(relabelling) = relabelling {
                self.relabel(relabelling);
            }
        }
        self.name_speakers();
        self.report
    }

    /// Mic utterances whose moment the far side's audio has reached (or
    /// all of them, at the end) are checked for echo and handled, in order.
    fn handle_waiting_mic(&mut self, all: bool) {
        while let Some(next) = self.waiting_mic.front() {
            let end = next.start_sample + next.audio.len() as u64;
            if !all && !self.echo.ready(end) && self.mic_heard < end + MIC_WAIT_SAMPLES {
                break;
            }
            let Some(utterance) = self.waiting_mic.pop_front() else { break };
            let (kept, verdict) = self.without_echo(utterance);
            if let Some(utterance) = kept {
                self.handle(AudioSource::Mic, utterance, Some(verdict));
            }
        }
    }

    /// The mic utterance with the far side heard again left out: none of it
    /// if that's all it was. Also what the echo check made of it.
    fn without_echo(&mut self, utterance: Utterance) -> (Option<Utterance>, Verdict) {
        let start = utterance.start_sample;
        let verdict = self.echo.assess(start..start + utterance.audio.len() as u64);
        let ms = |samples: usize| (samples as u64 * 1000 / SAMPLE_RATE as u64) as i64;
        let kept = match verdict.decision {
            Decision::Keep => Some(utterance),
            Decision::Drop => {
                self.report.echo_dropped += 1;
                self.report.echo_dropped_ms += ms(utterance.audio.len());
                let mut note = self.note(AudioSource::Mic, &utterance, Some(verdict.clone()));
                if let Some(note) = note.as_mut() {
                    note.outcome = "echo";
                }
                self.keep_note(note);
                None
            }
            Decision::Trim(from, to) => {
                let (a, b) = ((from - start) as usize, (to - start) as usize);
                self.report.echo_trimmed += 1;
                self.report.echo_trimmed_ms += ms(utterance.audio.len() - (b - a));
                Some(Utterance { start_sample: from, audio: utterance.audio[a..b].to_vec() })
            }
        };
        (kept, verdict)
    }

    /// The counts for an utterance about to be handled, when they're being
    /// kept: its times and levels, so far.
    fn note(&self, source: AudioSource, utterance: &Utterance, echo: Option<Verdict>) -> Option<UtteranceCounts> {
        self.counts.as_ref()?;
        let sound = sound_check(&utterance.audio);
        Some(UtteranceCounts {
            source: match source {
                AudioSource::Mic => "mic",
                AudioSource::System => "far",
            },
            started_ms: utterance.started_ms(),
            duration_ms: utterance.ended_ms() - utterance.started_ms(),
            frames: sound.frames,
            sound_frames: sound.sound_frames,
            voice_frames: sound.voice_frames,
            room: sound.room,
            loudest: sound.loudest,
            echo,
            ..Default::default()
        })
    }

    /// Keep an utterance's counts; returns where they went.
    fn keep_note(&mut self, note: Option<UtteranceCounts>) -> Option<usize> {
        let (counts, note) = (self.counts.as_mut()?, note?);
        counts.push(note);
        Some(counts.len() - 1)
    }

    fn far_lines(&self) -> Vec<(i64, i64, &str)> {
        self.far_lines.iter().map(|(a, b, t)| (*a, *b, t.as_str())).collect()
    }

    /// Now the far side's every word is in, drop mic segments that were
    /// mostly its words said at the same time.
    fn drop_echoed_lines(&mut self) {
        let far = self.far_lines();
        let echoed: Vec<i64> =
            self.mic_lines.iter().filter(|(_, from, to, text)| echo::repeats_far_side(*from, *to, text, &far)).map(|l| l.0).collect();
        drop(far);
        let mut errors = Vec::new();
        {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            for id in echoed {
                match store.delete_segment(id) {
                    Ok(true) => {
                        self.report.echo_text_dropped += 1;
                        self.report.segments = self.report.segments.saturating_sub(1);
                        if let (Some(counts), Some(&at)) = (self.counts.as_mut(), self.mic_counts.get(&id)) {
                            counts[at].outcome = "echo words later";
                        }
                    }
                    Ok(false) => {}
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        for e in errors {
            self.fail(e);
        }
        self.report.echo_lag_ms = self.echo.lag_ms();
        let r = &self.report;
        if r.echo_dropped + r.echo_trimmed + r.echo_text_dropped > 0 {
            log::info!(
                "meeting {}: far side heard by the mic: {} utterances ({:.1} s) dropped, {} trimmed ({:.1} s), {} dropped by words, lag {}",
                self.meeting_id,
                r.echo_dropped,
                r.echo_dropped_ms as f64 / 1000.0,
                r.echo_trimmed,
                r.echo_trimmed_ms as f64 / 1000.0,
                r.echo_text_dropped,
                r.echo_lag_ms.map_or("unknown".to_string(), |l| format!("{l} ms")),
            );
        }
    }

    fn handle(&mut self, source: AudioSource, utterance: Utterance, echo: Option<Verdict>) {
        let (started_ms, ended_ms) = (utterance.started_ms(), utterance.ended_ms());
        if source == AudioSource::System {
            self.far_spans.push((started_ms, ended_ms));
        }
        let mut note = self.note(source, &utterance, echo);
        let (raw, text, words) = match self.transcriber.transcribe_timed(&utterance.audio) {
            Ok(t) => t,
            Err(e) => {
                if let Some(note) = note.as_mut() {
                    note.outcome = "failed";
                }
                self.keep_note(note);
                return self.fail(e);
            }
        };
        if let Some(note) = note.as_mut() {
            note.raw_words = raw.split_whitespace().count();
            note.words = text.split_whitespace().count();
            let (repeated, at) = repeated_tail_at(&raw);
            note.repeated_tail = repeated;
            // Word times are the raw text's words, one for one, when given.
            note.repeat_at_ms = at.filter(|_| words.len() == note.raw_words).map(|i| (words[i].start.max(0.0) * 1000.0).round() as i64);
            note.outcome = "stored";
        }
        if text.trim().is_empty() {
            if let Some(note) = note.as_mut() {
                note.outcome = "empty";
            }
            self.keep_note(note);
            return;
        }
        match source {
            AudioSource::System => self.far_lines.push((started_ms, ended_ms, text.clone())),
            // What the far side has said so far may already show it's echo.
            AudioSource::Mic if echo::repeats_far_side(started_ms, ended_ms, &text, &self.far_lines()) => {
                self.report.echo_text_dropped += 1;
                if let Some(note) = note.as_mut() {
                    note.outcome = "echo words";
                }
                self.keep_note(note);
                return;
            }
            AudioSource::Mic => {}
        }
        let noted = self.keep_note(note);
        // Only speech that made it to text gets a voice: noise that
        // transcribed to nothing shouldn't count as someone speaking.
        let labelled = source == AudioSource::System && self.labeller.is_some();
        let voice = match (source, self.labeller.as_mut()) {
            (AudioSource::System, Some(labeller)) => labeller.label(&utterance.audio, utterance.started_ms()),
            _ => None,
        };
        let label = voice.as_deref().unwrap_or(source.speaker());
        let stored = {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            // A voice the user has named in this meeting keeps that name.
            let named = match source {
                AudioSource::System => store.speaker_names(self.meeting_id).ok().and_then(|mut names| {
                    names.remove(label).or_else(|| {
                        let guess = only_invitee(&store, self.meeting_id).filter(|_| label == speaker_label(0))?;
                        if names.contains_key(&guess) {
                            return renamed_guess(&names, &guess);
                        }
                        let first = |n: &str| n.split_whitespace().next().unwrap_or("").to_lowercase();
                        if names.values().any(|n| first(n) == first(&guess)) {
                            return None; // The user says another voice is them.
                        }
                        self.guessed_names.insert(guess.clone());
                        Some(guess)
                    })
                }),
                AudioSource::Mic => None,
            };
            let speaker = named.as_deref().unwrap_or(label);
            store.append_segment(self.meeting_id, utterance.started_ms(), utterance.ended_ms(), speaker, &raw, &text)
        };
        if labelled {
            if let Ok(segment) = &stored {
                self.live_labels.insert(segment.id, label.to_string());
            }
            self.labelled.push((stored.as_ref().ok().cloned(), words, label.to_string()));
        }
        match stored {
            Ok(segment) => {
                self.report.segments += 1;
                if source == AudioSource::Mic {
                    self.mic_lines.push((segment.id, segment.started_ms, segment.ended_ms, segment.text.clone()));
                    if let Some(at) = noted {
                        self.mic_counts.insert(segment.id, at);
                    }
                }
                if let Some(listener) = &self.listener {
                    listener.segment(&segment);
                }
            }
            Err(e) => {
                if let (Some(counts), Some(at)) = (self.counts.as_mut(), noted) {
                    counts[at].outcome = "failed";
                }
                self.fail(e.to_string())
            }
        }
    }

    /// Put the second pass's answer into the stored transcript: a segment
    /// goes to the voice that really spoke it, and one that two people spoke
    /// is divided at the word where the voice changes. Without word times a
    /// segment can't be divided, so it goes whole to whoever spoke most of it.
    fn relabel(&mut self, relabelling: Relabelling) {
        self.report.voices = relabelling.voices;
        let labelled = std::mem::take(&mut self.labelled);
        for ((segment, words, _), spans) in labelled.into_iter().zip(relabelling.spans) {
            let Some(segment) = segment else { continue };
            let mut parts: Vec<(i64, i64, String, String, String)> = Vec::new();
            for piece in split_words(&words, &spans) {
                let (from, to) = (segment.started_ms + piece.from_ms as i64, segment.started_ms + piece.to_ms as i64);
                let raw = words[piece.words.clone()].iter().map(|w| w.word.as_str()).collect::<Vec<_>>().join(" ");
                parts.push((from, to, speaker_label(piece.voice), raw, String::new()));
            }
            if parts.len() > 1 {
                for part in parts.iter_mut() {
                    part.4 = self.transcriber.refilter(&part.3);
                }
                // A part that filters down to nothing (all "um") stays with its neighbour.
                while let Some(at) = parts.iter().position(|p| p.4.trim().is_empty()).filter(|_| parts.len() > 1) {
                    let empty = parts.remove(at);
                    let into = at.saturating_sub(1);
                    let part = &mut parts[into];
                    if at == 0 {
                        part.0 = empty.0;
                        part.3 = format!("{} {}", empty.3, part.3);
                    } else {
                        part.1 = empty.1;
                        part.3 = format!("{} {}", part.3, empty.3);
                    }
                }
            }
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let done = match parts.as_slice() {
                [] => Ok(()),
                [one] if one.2 == segment.speaker => Ok(()),
                [one] => store.set_segment_speaker(segment.id, &one.2).map(|_| self.report.relabelled += 1),
                _ => {
                    // The pieces cover exactly what the segment did.
                    parts[0].0 = segment.started_ms;
                    if let Some(last) = parts.last_mut() {
                        last.1 = segment.ended_ms;
                    }
                    store.split_segment(segment.id, &parts).map(|added| {
                        self.report.divided += 1;
                        self.report.segments += added.len() - 1;
                    })
                }
            };
            drop(store);
            if let Err(e) = done {
                self.fail(e.to_string());
            }
        }
        log::info!(
            "meeting {}: speakers tidied after the meeting, {} voices, {} segments relabelled, {} divided",
            self.meeting_id,
            self.report.voices.len(),
            self.report.relabelled,
            self.report.divided
        );
    }

    /// Put the labeller's own labels back on segments the user renamed
    /// during the meeting, so the second pass works on voices, not names.
    /// The names come back in [`name_speakers`](Self::name_speakers).
    fn restore_live_labels(&mut self) {
        let mut errors = Vec::new();
        {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            for (segment, _, label) in self.labelled.iter_mut() {
                let Some(segment) = segment.as_mut().filter(|s| s.speaker != *label) else { continue };
                match store.set_segment_speaker(segment.id, label) {
                    Ok(()) => segment.speaker = label.clone(),
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        for e in errors {
            self.fail(e);
        }
    }

    /// Put names to voices now the whole meeting is in. A name the user gave
    /// a voice goes to whichever voice most of its speech ended up with;
    /// the rest are named from the transcript where it's clear.
    fn name_speakers(&mut self) {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let result = (|| {
            let mut manual = store.speaker_names(self.meeting_id)?;
            // A guessed name the user changed was the first voice's.
            for guess in &self.guessed_names {
                let name = renamed_guess(&manual, guess);
                manual.remove(guess);
                if let Some(name) = name {
                    manual.entry(speaker_label(0)).or_insert(name);
                }
            }
            let Some((meeting, segments)) = store.meeting(self.meeting_id)? else { return Ok((0, Vec::new())) };
            let fixed = carry_names(&segments, &self.live_labels, &manual);
            let lines: Vec<Line> = segments
                .iter()
                .map(|s| Line { speaker: &s.speaker, text: &s.text, started_ms: s.started_ms, ended_ms: s.ended_ms })
                .collect();
            let found = speaker_names::name_speakers(&lines, &meeting.participants, &fixed);
            let mut errors = Vec::new();
            for (label, name) in fixed.iter().chain(found.iter()) {
                if let Err(e) = store.rename_speaker(self.meeting_id, label, name) {
                    errors.push(e.to_string());
                }
            }
            Ok::<_, crate::notes::Error>((found.len(), errors))
        })();
        drop(store);
        match result {
            Ok((named, errors)) => {
                self.report.named = named;
                for e in errors {
                    self.fail(e);
                }
                if named > 0 {
                    log::info!("meeting {}: {named} voices named from the transcript", self.meeting_id);
                }
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    fn fail(&mut self, error: String) {
        self.report.failures += 1;
        self.report.last_error = Some(error);
    }
}

/// The name of the one other person in the meeting, when there's only one.
fn only_invitee(store: &NotesStore, meeting_id: i64) -> Option<String> {
    let meeting = store.meeting_row(meeting_id).ok()??;
    match speaker_names::candidates(&meeting.participants).as_slice() {
        [only] => Some(only.name.clone()),
        _ => None,
    }
}

/// What the user changed the first voice's guessed name to. Not when another
/// voice has the new name: that voice was called by the guess too, and it's
/// the one they put right.
fn renamed_guess(names: &BTreeMap<String, String>, guess: &str) -> Option<String> {
    let name = names.get(guess)?;
    (!names.iter().any(|(label, n)| label != guess && n == name)).then(|| name.clone())
}

/// The names the user gave, keyed by the labels the segments carry now.
/// Without a second pass that's the same labels. With one, a name follows
/// the voice that most of the named voice's segments went to; segments
/// that never had a voice of their own ("others") keep theirs as they are.
fn carry_names(segments: &[Segment], live: &HashMap<i64, String>, manual: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut fixed = BTreeMap::new();
    // final label -> live label -> segments
    let mut origins: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for s in segments {
        match live.get(&s.id) {
            Some(was) => *origins.entry(&s.speaker).or_default().entry(was).or_default() += 1,
            None => {
                if let Some(name) = manual.get(&s.speaker) {
                    fixed.insert(s.speaker.clone(), name.clone());
                }
            }
        }
    }
    for (now, from) in origins {
        let total: usize = from.values().sum();
        let Some((was, n)) = from.iter().max_by_key(|(l, n)| (**n, std::cmp::Reverse(**l))) else { continue };
        if let Some(name) = manual.get(*was).filter(|_| n * 2 > total) {
            fixed.insert(now.to_string(), name.clone());
        }
    }
    fixed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: u32) -> Vec<f32> {
        (0..ms * 16).map(|i| (i as f32 * 0.05).sin() * 0.2).collect()
    }

    fn silence(ms: u32) -> Vec<f32> {
        vec![0.0; (ms * 16) as usize]
    }

    fn concat(parts: &[Vec<f32>]) -> Vec<f32> {
        parts.concat()
    }

    fn segment_all(audio: &[f32], chunk: usize) -> Vec<Utterance> {
        let mut seg = Segmenter::new(VadConfig::default());
        let mut out: Vec<Utterance> = audio.chunks(chunk).flat_map(|c| seg.push(c)).collect();
        out.extend(seg.flush());
        out
    }

    #[test]
    fn cuts_at_pauses() {
        let audio = concat(&[silence(500), tone(1000), silence(1000), tone(1500), silence(1000)]);
        let utterances = segment_all(&audio, 1024);
        assert_eq!(utterances.len(), 2);
        // Pre-roll starts each utterance a little before the speech.
        assert_eq!(utterances[0].started_ms(), 300);
        assert_eq!(utterances[1].started_ms(), 2300);
        assert!((1400..=1500).contains(&(utterances[0].ended_ms() - utterances[0].started_ms())));
    }

    #[test]
    fn chunk_size_does_not_matter() {
        let audio = concat(&[tone(800), silence(900), tone(600), silence(200)]);
        assert_eq!(segment_all(&audio, 160), segment_all(&audio, 7_777));
        // The second utterance had no pause after it: flush emits it.
        assert_eq!(segment_all(&audio, 160).len(), 2);
    }

    #[test]
    fn ignores_short_bursts_and_quiet_noise() {
        let noise: Vec<f32> = (0..32_000).map(|i| if i % 2 == 0 { 0.003 } else { -0.003 }).collect();
        let audio = concat(&[silence(500), tone(90), silence(1000), noise]);
        assert!(segment_all(&audio, 1024).is_empty());
    }

    #[test]
    fn splits_long_monologues() {
        // Speech with short breaths every 3 s, never a long enough pause.
        let mut parts = Vec::new();
        for _ in 0..16 {
            parts.push(tone(2800));
            parts.push(silence(200));
        }
        let utterances = segment_all(&concat(&parts), 4096);
        assert!(utterances.len() >= 2);
        for u in &utterances {
            assert!(u.ended_ms() - u.started_ms() <= 30_000);
        }
        // Cut at a breath, and nothing lost or duplicated between pieces.
        assert_eq!(utterances[0].ended_ms(), utterances[1].started_ms());
        let cut = utterances[0].ended_ms() % 3000;
        assert!((2800..3000).contains(&cut), "cut mid-word at {cut}");
    }

    struct Counter(usize);
    impl Transcriber for Counter {
        fn transcribe(&mut self, audio: &[f32]) -> Result<(String, String), String> {
            self.0 += 1;
            Ok((format!("um utterance {}", self.0), format!("Utterance {} ({} ms)", self.0, audio.len() / 16)))
        }
    }

    #[derive(Default)]
    struct Collect(Mutex<Vec<Segment>>);
    impl SegmentListener for Collect {
        fn segment(&self, segment: &Segment) {
            self.0.lock().unwrap().push(segment.clone());
        }
    }

    #[test]
    fn session_stores_segments_by_speaker() {
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Standup", None, &[]).unwrap();
        let listener = Arc::new(Collect::default());
        let session =
            MeetingSession::start(meeting.id, store.clone(), Box::new(Counter(0)), None, Some(listener.clone()), VadConfig::default());

        let mic = concat(&[tone(1000), silence(3000)]);
        let system = concat(&[silence(2000), tone(1000), silence(1000)]);
        // Interleave small chunks the way two audio callbacks would.
        for (m, s) in mic.chunks(512).zip(system.chunks(512)) {
            session.feed(AudioSource::Mic, m.to_vec());
            session.feed(AudioSource::System, s.to_vec());
        }
        session.feed(AudioSource::Mic, tone(500));
        let report = session.finish();
        assert_eq!(report, SessionReport { segments: 3, ..Default::default() });

        let segments = store.lock().unwrap().segments(meeting.id).unwrap();
        let speakers: Vec<&str> = segments.iter().map(|s| s.speaker.as_str()).collect();
        assert_eq!(speakers, vec!["me", "others", "me"]);
        assert_eq!(segments[1].started_ms, 1800);
        assert_eq!(segments[0].raw, "um utterance 1");
        assert_eq!(listener.0.lock().unwrap().len(), 3);
    }

    /// Calls the first far-side utterance Speaker 1 and the next Speaker 2,
    /// then gives up, the way a labeller with nothing to go on does.
    struct Scripted(usize);
    impl SpeakerLabeller for Scripted {
        fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
            self.0 += 1;
            (self.0 <= 2).then(|| format!("Speaker {}", self.0))
        }

        fn voices(&self) -> Vec<Voice> {
            vec![Voice { label: "Speaker 1".into(), embedding: vec![1.0], utterances: 1 }]
        }
    }

    #[test]
    fn session_labels_far_side_speakers() {
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Standup", None, &[]).unwrap();
        let session =
            MeetingSession::start(meeting.id, store.clone(), Box::new(Counter(0)), Some(Box::new(Scripted(0))), None, VadConfig::default());

        let turn = concat(&[tone(1000), silence(1000)]);
        session.feed(AudioSource::System, turn.clone());
        // The mic never goes to the labeller, so it doesn't use up a turn.
        session.feed(AudioSource::Mic, turn.clone());
        session.feed(AudioSource::System, turn.clone());
        session.feed(AudioSource::System, turn);
        let report = session.finish();
        assert_eq!(report.segments, 4);
        assert_eq!(report.voices.len(), 1);

        let mut segments = store.lock().unwrap().segments(meeting.id).unwrap();
        segments.sort_by_key(|s| s.id);
        let speakers: Vec<&str> = segments.iter().map(|s| s.speaker.as_str()).collect();
        // No label for the last one: it falls back to plain "others".
        assert_eq!(speakers, vec!["Speaker 1", "me", "Speaker 2", "others"]);
    }

    #[test]
    fn expected_voices_reach_the_labeller_before_the_end() {
        /// Writes down what it's told to expect, and when the end came.
        struct Expecting(Arc<Mutex<Vec<String>>>);
        impl SpeakerLabeller for Expecting {
            fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
                None
            }
            fn expect_voices(&mut self, far_side_people: Option<usize>) {
                self.0.lock().unwrap().push(format!("{far_side_people:?}"));
            }
            fn second_pass(&mut self) -> Option<Relabelling> {
                self.0.lock().unwrap().push("second pass".into());
                None
            }
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Standup", None, &[]).unwrap();
        let session = MeetingSession::start(
            meeting.id,
            store,
            Box::new(Counter(0)),
            Some(Box::new(Expecting(log.clone()))),
            None,
            VadConfig::default(),
        );
        session.feed(AudioSource::System, concat(&[tone(1000), silence(1000)]));
        session.expect_voices(Some(1));
        session.feed(AudioSource::System, concat(&[tone(1000), silence(1000)]));
        session.expect_voices(Some(3));
        session.finish();
        assert_eq!(*log.lock().unwrap(), ["Some(1)", "Some(3)", "second pass"]);
    }

    #[test]
    fn far_side_is_cut_at_shorter_pauses_when_voices_are_labelled() {
        struct Everyone;
        impl SpeakerLabeller for Everyone {
            fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
                Some("Speaker 1".into())
            }
        }
        // Two bursts half a second apart: one utterance at the usual pause,
        // two at the far side's shorter one.
        let audio = concat(&[tone(1000), silence(500), tone(1000), silence(1000)]);
        let segments = |source: AudioSource, labelled: bool| {
            let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
            let meeting = store.lock().unwrap().start_meeting("Standup", None, &[]).unwrap();
            let labeller: Option<Box<dyn SpeakerLabeller>> = if labelled { Some(Box::new(Everyone)) } else { None };
            let session = MeetingSession::start(meeting.id, store, Box::new(Counter(0)), labeller, None, VadConfig::default());
            session.feed(source, audio.clone());
            session.finish().segments
        };
        assert_eq!(segments(AudioSource::System, true), 2);
        assert_eq!(segments(AudioSource::System, false), 1);
        assert_eq!(segments(AudioSource::Mic, true), 1);
    }

    /// Hears "one two three four" in every utterance, a word a quarter of
    /// a second, and labels everything Speaker 1 while the meeting runs.
    struct FourWords {
        timed: bool,
    }
    impl Transcriber for FourWords {
        fn transcribe(&mut self, _audio: &[f32]) -> Result<(String, String), String> {
            Ok(("um one two three four".into(), "One two three four".into()))
        }
        fn transcribe_timed(&mut self, audio: &[f32]) -> Result<(String, String, Vec<TimedWord>), String> {
            let (raw, text) = self.transcribe(audio)?;
            let words = if self.timed {
                raw.split(' ').enumerate().map(|(i, w)| TimedWord { word: w.into(), start: i as f32 * 0.25 }).collect()
            } else {
                Vec::new()
            };
            Ok((raw, text, words))
        }
        fn refilter(&mut self, raw: &str) -> String {
            raw.replace("um ", "").replace("um", "").to_uppercase()
        }
    }
    /// Afterwards: the first utterance was Speaker 2's, and the second was
    /// Speaker 1 for 0.6 s and then Speaker 2.
    struct ThinksAgain(usize);
    impl SpeakerLabeller for ThinksAgain {
        fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
            self.0 += 1;
            Some("Speaker 1".into())
        }
        fn second_pass(&mut self) -> Option<Relabelling> {
            use crate::speakers::Span;
            assert_eq!(self.0, 3, "asked once per far-side utterance");
            let voice = |label: &str| Voice { label: label.into(), embedding: Vec::new(), utterances: 1 };
            Some(Relabelling {
                spans: vec![
                    vec![Span { from_ms: 0, to_ms: 1400, voice: 1 }],
                    vec![Span { from_ms: 0, to_ms: 600, voice: 0 }, Span { from_ms: 600, to_ms: 1400, voice: 1 }],
                    vec![Span { from_ms: 0, to_ms: 1400, voice: 0 }],
                ],
                voices: vec![voice("Speaker 1"), voice("Speaker 2")],
            })
        }
    }

    fn tidied(timed: bool) -> (SessionReport, Vec<Segment>, String) {
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Standup", None, &[]).unwrap();
        let session = MeetingSession::start(
            meeting.id,
            store.clone(),
            Box::new(FourWords { timed }),
            Some(Box::new(ThinksAgain(0))),
            None,
            VadConfig::default(),
        );
        let turn = concat(&[tone(1000), silence(1000)]);
        session.feed(AudioSource::System, turn.clone());
        // The mic speaks once the far side is done: every utterance here
        // says the same words, and the same words at the same moment on both
        // streams would be the far side heard again.
        session.feed(AudioSource::Mic, concat(&[silence(7000), turn.clone()]));
        session.feed(AudioSource::System, turn.clone());
        session.feed(AudioSource::System, turn);
        let report = session.finish();
        let store = store.lock().unwrap();
        let transcript = store.finish_meeting(meeting.id).unwrap().raw_transcript_md.unwrap_or_default();
        (report, store.segments(meeting.id).unwrap(), transcript)
    }

    #[test]
    fn speakers_are_corrected_when_the_meeting_ends() {
        let (report, segments, transcript) = tidied(true);
        let lines: Vec<(&str, &str, &str)> = segments.iter().map(|s| (s.speaker.as_str(), s.raw.as_str(), s.text.as_str())).collect();
        assert_eq!(
            lines,
            [
                ("Speaker 2", "um one two three four", "One two three four"),
                // Divided where the voice changed, each part filtered again. The
                // "um" alone would have been an empty line, so it stays with "one two".
                ("Speaker 1", "um one two", "ONE TWO"),
                ("Speaker 2", "three four", "THREE FOUR"),
                ("Speaker 1", "um one two three four", "One two three four"),
                ("me", "um one two three four", "One two three four"),
            ]
        );
        // The parts cover the utterance they came from, end to end.
        assert_eq!(segments[1].ended_ms, segments[2].started_ms);
        assert_eq!(segments[2].started_ms - segments[1].started_ms, 600);
        assert_eq!((report.segments, report.relabelled, report.divided, report.failures), (5, 1, 1, 0));
        assert_eq!(report.voices.len(), 2);
        // The saved transcript is written from the corrected segments.
        assert!(transcript.contains("Speaker 2: One two three four"), "{transcript}");
        assert!(transcript.contains("Speaker 2: THREE FOUR"), "{transcript}");
    }

    #[test]
    fn without_word_times_an_utterance_keeps_one_speaker() {
        let (report, segments, _) = tidied(false);
        let speakers: Vec<&str> = segments.iter().map(|s| s.speaker.as_str()).collect();
        // The second far-side utterance was mostly Speaker 2's, so all of it is.
        assert_eq!(speakers, ["Speaker 2", "Speaker 2", "Speaker 1", "me"]);
        assert!(segments.iter().all(|s| s.text == "One two three four"));
        assert_eq!((report.segments, report.relabelled, report.divided), (4, 2, 0));
    }

    #[test]
    fn silent_utterances_are_not_given_a_voice() {
        struct Nothing;
        impl Transcriber for Nothing {
            fn transcribe(&mut self, _audio: &[f32]) -> Result<(String, String), String> {
                Ok((String::new(), "  ".into()))
            }
        }
        struct Panics;
        impl SpeakerLabeller for Panics {
            fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
                panic!("asked to label an utterance with no text");
            }
        }
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Standup", None, &[]).unwrap();
        let session = MeetingSession::start(meeting.id, store, Box::new(Nothing), Some(Box::new(Panics)), None, VadConfig::default());
        session.feed(AudioSource::System, concat(&[tone(1000), silence(1000)]));
        assert_eq!(session.finish(), SessionReport::default());
    }

    /// Says each utterance's line from a script, in order.
    struct Says(Vec<&'static str>, usize);
    impl Transcriber for Says {
        fn transcribe(&mut self, _audio: &[f32]) -> Result<(String, String), String> {
            let line = self.0.get(self.1).copied().unwrap_or("Okay.");
            self.1 += 1;
            Ok((line.into(), line.into()))
        }
    }
    struct OneVoice;
    impl SpeakerLabeller for OneVoice {
        fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
            Some("Speaker 1".into())
        }
    }
    /// Lets a test wait until a segment has been stored.
    struct Landed(Mutex<mpsc::Sender<Segment>>);
    impl SegmentListener for Landed {
        fn segment(&self, segment: &Segment) {
            let _ = self.0.lock().unwrap().send(segment.clone());
        }
    }

    #[test]
    fn the_only_other_person_is_named_when_the_meeting_ends() {
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("1:1", None, &["Ana Lopez".into()]).unwrap();
        let script = Says(vec!["Hello.", "Hi there."], 0);
        let session =
            MeetingSession::start(meeting.id, store.clone(), Box::new(script), Some(Box::new(OneVoice)), None, VadConfig::default());
        let turn = concat(&[tone(1000), silence(1000)]);
        // Enough mic after the line that it's transcribed before the far side arrives.
        session.feed(AudioSource::Mic, concat(&[turn.clone(), silence(1000)]));
        session.feed(AudioSource::System, concat(&[silence(2000), turn]));
        let report = session.finish();
        assert_eq!((report.named, report.failures), (1, 0));
        let store = store.lock().unwrap();
        let transcript = store.finish_meeting(meeting.id).unwrap().raw_transcript_md.unwrap();
        assert!(transcript.contains("Ana: Hi there."), "{transcript}");
        assert!(store.export_meeting_markdown(meeting.id).unwrap().contains("Ana: Hi there."));
    }

    #[test]
    fn the_only_other_person_is_named_while_recording() {
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("1:1", None, &["Ana Lopez".into()]).unwrap();
        let script = Says(vec!["Hello.", "Shall we start?", "Right."], 0);
        let (tx, rx) = mpsc::channel();
        let listener = Arc::new(Landed(Mutex::new(tx)));
        let session = MeetingSession::start(
            meeting.id,
            store.clone(),
            Box::new(script),
            Some(Box::new(OneVoice)),
            Some(listener),
            VadConfig::default(),
        );
        let turn = concat(&[tone(1000), silence(1000)]);
        session.feed(AudioSource::System, turn.clone());
        assert_eq!(rx.recv().unwrap().speaker, "Ana");
        // The invite was wrong: it's Sam who turned up, and that sticks.
        assert_eq!(store.lock().unwrap().rename_speaker(meeting.id, "Ana", "Sam").unwrap(), 1);
        session.feed(AudioSource::System, turn.clone());
        assert_eq!(rx.recv().unwrap().speaker, "Sam");
        session.feed(AudioSource::System, turn);
        assert_eq!(rx.recv().unwrap().speaker, "Sam");
        assert_eq!(session.finish().failures, 0);
        let speakers: Vec<String> = store.lock().unwrap().segments(meeting.id).unwrap().into_iter().map(|s| s.speaker).collect();
        assert_eq!(speakers, ["Sam", "Sam", "Sam"]);
    }

    #[test]
    fn a_renamed_guess_is_only_the_first_voices_if_no_other_voice_has_it() {
        let names = |pairs: &[(&str, &str)]| pairs.iter().map(|(l, n)| (l.to_string(), n.to_string())).collect::<BTreeMap<_, _>>();
        assert_eq!(renamed_guess(&names(&[("Ana", "Sam")]), "Ana").as_deref(), Some("Sam"));
        // Speaker 2 was called Ana, then put right to Bob.
        assert_eq!(renamed_guess(&names(&[("Speaker 2", "Bob"), ("Ana", "Bob")]), "Ana"), None);
    }

    #[test]
    fn a_name_the_user_gives_while_recording_sticks_and_wins() {
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Sync", None, &["Ana".into(), "Sam".into()]).unwrap();
        // The voice introduces itself as Sam, but the user says it's Ana.
        let script = Says(vec!["Hi, it's Sam.", "Shall we start?"], 0);
        let (tx, rx) = mpsc::channel();
        let listener = Arc::new(Landed(Mutex::new(tx)));
        let session = MeetingSession::start(
            meeting.id,
            store.clone(),
            Box::new(script),
            Some(Box::new(OneVoice)),
            Some(listener),
            VadConfig::default(),
        );
        let turn = concat(&[tone(1000), silence(1000)]);
        session.feed(AudioSource::System, turn.clone());
        assert_eq!(rx.recv().unwrap().speaker, "Speaker 1");
        assert_eq!(store.lock().unwrap().rename_speaker(meeting.id, "Speaker 1", "Ana").unwrap(), 1);
        session.feed(AudioSource::System, turn);
        // What the voice says after being named arrives with the name.
        assert_eq!(rx.recv().unwrap().speaker, "Ana");
        let report = session.finish();
        assert_eq!((report.named, report.failures), (0, 0));
        let store = store.lock().unwrap();
        let speakers: Vec<String> = store.segments(meeting.id).unwrap().into_iter().map(|s| s.speaker).collect();
        assert_eq!(speakers, ["Ana", "Ana"]);
        store.finish_meeting(meeting.id).unwrap();
        assert!(store.speaker_names(meeting.id).unwrap().is_empty(), "names for the live meeting are let go");
    }

    #[test]
    fn user_names_follow_the_voice_through_the_second_pass() {
        let seg = |id: i64, speaker: &str| Segment {
            id,
            meeting_id: 1,
            started_ms: id * 1000,
            ended_ms: id * 1000 + 500,
            speaker: speaker.into(),
            raw: String::new(),
            text: "x".into(),
        };
        // Live, the user called Speaker 2 "Ana". Afterwards most of that
        // voice is Speaker 1, and a stray piece of it went to Speaker 3.
        let segments =
            [seg(1, "Speaker 1"), seg(2, "Speaker 1"), seg(3, "Speaker 3"), seg(4, "Speaker 3"), seg(5, "Speaker 3"), seg(6, "others")];
        let live: HashMap<i64, String> = [(1, "Speaker 2"), (2, "Speaker 2"), (3, "Speaker 2"), (4, "Speaker 1"), (5, "Speaker 1")]
            .map(|(i, l)| (i, l.to_string()))
            .into();
        let manual: BTreeMap<String, String> = [("Speaker 2", "Ana"), ("others", "Guests")].map(|(l, n)| (l.into(), n.into())).into();
        let fixed: Vec<(String, String)> = carry_names(&segments, &live, &manual).into_iter().collect();
        assert_eq!(fixed, [("Speaker 1".to_string(), "Ana".to_string()), ("others".into(), "Guests".into())]);
    }

    fn interleaved(session: &MeetingSession, mic: &[f32], system: &[f32]) {
        for (m, s) in mic.chunks(512).zip(system.chunks(512)) {
            session.feed(AudioSource::Mic, m.to_vec());
            session.feed(AudioSource::System, s.to_vec());
        }
    }

    fn speakers_of(store: &Arc<Mutex<NotesStore>>, meeting: i64) -> Vec<String> {
        store.lock().unwrap().segments(meeting).unwrap().into_iter().map(|s| s.speaker).collect()
    }

    #[test]
    fn far_side_heard_by_the_mic_is_not_transcribed_as_me() {
        use crate::echo::tests::{speaker_to_mic, voice};
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Call", None, &[]).unwrap();
        let session = MeetingSession::start(meeting.id, store.clone(), Box::new(Counter(0)), None, None, VadConfig::default());
        let system = concat(&[silence(1000), voice(4000, 190.0, 7, 0.1), silence(2000)]);
        // Loud enough for the mic's voice detection to take it for speech.
        let mic = speaker_to_mic(&system, 120, -12.0);
        interleaved(&session, &mic, &system);
        let report = session.finish();
        assert_eq!(speakers_of(&store, meeting.id), ["others"]);
        assert!(report.echo_dropped >= 1, "{report:?}");
        assert!(report.echo_dropped_ms > 3000, "{report:?}");
        assert_eq!(report.echo_lag_ms, None, "one echo isn't enough to settle the lag");
    }

    #[test]
    fn the_user_talking_over_the_far_side_is_still_me() {
        use crate::echo::tests::{speaker_to_mic, voice};
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Call", None, &[]).unwrap();
        let session = MeetingSession::start(meeting.id, store.clone(), Box::new(Counter(0)), None, None, VadConfig::default());
        let system = concat(&[silence(1000), voice(4000, 190.0, 7, 0.1), silence(2000)]);
        let me = concat(&[silence(1200), voice(3500, 115.0, 11, 0.05), silence(2300)]);
        let echo = speaker_to_mic(&system, 120, -20.0);
        let mic: Vec<f32> = me.iter().zip(&echo).map(|(a, b)| a + b).collect();
        interleaved(&session, &mic, &system);
        let report = session.finish();
        let mut speakers = speakers_of(&store, meeting.id);
        speakers.sort();
        assert_eq!(speakers, ["me", "others"]);
        assert_eq!(report.echo_dropped, 0, "{report:?}");
    }

    #[test]
    fn mic_segments_arrive_without_any_far_side_audio() {
        use crate::echo::tests::voice;
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Call", None, &[]).unwrap();
        let (tx, rx) = mpsc::channel();
        let listener = Arc::new(Landed(Mutex::new(tx)));
        let session = MeetingSession::start(meeting.id, store, Box::new(Counter(0)), None, Some(listener), VadConfig::default());
        // No system audio at all (it can't be captured): the mic line still
        // lands while recording, not only when the meeting ends.
        session.feed(AudioSource::Mic, concat(&[voice(2000, 120.0, 3, 0.05), silence(3000)]));
        let segment = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("landed while recording");
        assert_eq!(segment.speaker, "me");
        session.finish();
    }

    /// Hears the loud far side say `far` and the quieter mic say `me`.
    struct ByLevel {
        far: &'static str,
        me: &'static str,
    }
    impl Transcriber for ByLevel {
        fn transcribe(&mut self, audio: &[f32]) -> Result<(String, String), String> {
            let rms = (audio.iter().map(|s| s * s).sum::<f32>() / audio.len() as f32).sqrt();
            let line = if rms > 0.02 { self.far } else { self.me };
            Ok((line.into(), line.into()))
        }
    }

    fn words_over_the_far_side(me: &'static str) -> (SessionReport, Vec<String>) {
        use crate::echo::tests::voice;
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Call", None, &[]).unwrap();
        let far = "So I think we should move the launch to Tuesday afternoon, after the review.";
        let session = MeetingSession::start(meeting.id, store.clone(), Box::new(ByLevel { far, me }), None, None, VadConfig::default());
        // The mic hears something the audio check can't place (a different
        // sound, at the same time), but it transcribes to the far side's words.
        let system = concat(&[silence(1000), voice(4000, 190.0, 7, 0.1), silence(2000)]);
        let mic = concat(&[silence(1100), voice(3900, 120.0, 8, 0.02), silence(2000)]);
        interleaved(&session, &mic, &system);
        let report = session.finish();
        (report, speakers_of(&store, meeting.id))
    }

    #[test]
    fn a_mic_line_with_the_far_sides_words_is_dropped() {
        let (report, speakers) = words_over_the_far_side("move the launch to Tuesday afternoon after the review");
        assert_eq!(speakers, ["others"]);
        assert_eq!(report.echo_text_dropped, 1, "{report:?}");
    }

    #[test]
    fn a_short_reply_repeating_the_far_side_stays() {
        let (report, mut speakers) = words_over_the_far_side("Yeah, Tuesday.");
        speakers.sort();
        assert_eq!(speakers, ["me", "others"]);
        assert_eq!(report.echo_text_dropped, 0, "{report:?}");
    }

    #[test]
    fn consecutive_utterances_never_share_audio() {
        // Pauses of every length around the cut-off, breaths in a long
        // monologue and bursts too short to keep: whatever the segmenter
        // does, no sample goes into two utterances, so a phrase can't reach
        // the transcript twice from here.
        use crate::echo::tests::voice;
        let mut parts = vec![silence(300)];
        for (i, gap) in [100u32, 300, 650, 700, 750, 1200, 50, 400].iter().enumerate() {
            parts.push(voice(800 + 900 * i as u32, 120.0 + 10.0 * i as f32, i as u64, 0.05));
            parts.push(silence(*gap));
        }
        for i in 0..14 {
            parts.push(voice(2700, 130.0, 20 + i, 0.05));
            parts.push(silence(250));
        }
        parts.push(silence(1000));
        let audio = concat(&parts);
        for config in [VadConfig::default(), VadConfig::default().far_side()] {
            for chunk in [160, 1000, 4096] {
                let mut seg = Segmenter::new(config);
                let mut utterances: Vec<Utterance> = audio.chunks(chunk).flat_map(|c| seg.push(c)).collect();
                utterances.extend(seg.flush());
                assert!(utterances.len() >= 4, "{}", utterances.len());
                for pair in utterances.windows(2) {
                    let end = pair[0].start_sample + pair[0].audio.len() as u64;
                    assert!(end <= pair[1].start_sample, "overlap at {} ms", pair[1].started_ms());
                }
                for u in &utterances {
                    let at = u.start_sample as usize;
                    assert_eq!(u.audio, audio[at..at + u.audio.len()], "the samples are the stream's own");
                }
            }
        }
    }

    #[test]
    fn a_repeated_ending_is_counted() {
        assert_eq!(repeated_tail("So I don't know. I don't know."), 3);
        assert_eq!(repeated_tail("so i DON'T know, I don't know"), 3);
        assert_eq!(repeated_tail("We should ship it on Friday."), 0);
        assert_eq!(repeated_tail("Yeah yeah."), 1);
        assert_eq!(repeated_tail(""), 0);
        // The longest repeat wins: the whole sentence said twice.
        assert_eq!(repeated_tail("move it to Tuesday move it to Tuesday"), 4);
    }

    /// Keeps what it's told about each utterance.
    struct Notes(Arc<Mutex<Vec<UtteranceCounts>>>);
    impl SpeakerLabeller for Notes {
        fn label(&mut self, _audio: &[f32], _started_ms: i64) -> Option<String> {
            Some("Speaker 1".into())
        }
        fn utterances(&mut self, counts: &[UtteranceCounts]) {
            self.0.lock().unwrap().extend_from_slice(counts);
        }
    }

    /// Hears "So I don't know. I don't know." in every utterance, a word a
    /// fifth of a second.
    struct SaysItTwice;
    impl Transcriber for SaysItTwice {
        fn transcribe(&mut self, _audio: &[f32]) -> Result<(String, String), String> {
            let line = "So I don't know. I don't know.";
            Ok((line.into(), line.into()))
        }
        fn transcribe_timed(&mut self, audio: &[f32]) -> Result<(String, String, Vec<TimedWord>), String> {
            let (raw, text) = self.transcribe(audio)?;
            let words = raw.split(' ').enumerate().map(|(i, w)| TimedWord { word: w.into(), start: i as f32 * 0.2 }).collect();
            Ok((raw, text, words))
        }
    }

    #[test]
    fn each_utterance_leaves_its_counts_for_the_diagnostics() {
        use crate::echo::tests::{speaker_to_mic, voice};
        let notes = Arc::new(Mutex::new(Vec::new()));
        let store = Arc::new(Mutex::new(NotesStore::in_memory().unwrap()));
        let meeting = store.lock().unwrap().start_meeting("Call", None, &[]).unwrap();
        let session = MeetingSession::start(
            meeting.id,
            store,
            Box::new(SaysItTwice),
            Some(Box::new(Notes(notes.clone()))),
            None,
            VadConfig::default(),
        );
        // The far side talks and is heard again by the mic; later the user
        // talks over silence.
        let far = voice(4000, 190.0, 7, 0.1);
        let system = concat(&[silence(1000), far, silence(9000)]);
        let echo = speaker_to_mic(&system, 120, -12.0);
        let me = concat(&[silence(8000), voice(3000, 115.0, 11, 0.05), silence(3000)]);
        let mic: Vec<f32> = echo.iter().zip(&me).map(|(a, b)| a + b).collect();
        interleaved(&session, &mic, &system);
        let report = session.finish();
        assert_eq!(report.echo_dropped, 1, "{report:?}");

        let notes = notes.lock().unwrap();
        let far: Vec<&UtteranceCounts> = notes.iter().filter(|n| n.source == "far").collect();
        let mic: Vec<&UtteranceCounts> = notes.iter().filter(|n| n.source == "mic").collect();
        assert_eq!((far.len(), mic.len()), (1, 2), "{notes:?}");
        assert_eq!(far[0].outcome, "stored");
        assert!(far[0].echo.is_none());

        // The echo: never transcribed, and the far side covered it.
        let echoed = mic[0];
        assert_eq!(echoed.outcome, "echo");
        assert_eq!(echoed.echo.as_ref().map(|v| v.decision), Some(Decision::Drop));
        assert_eq!((echoed.raw_words, echoed.words), (0, 0));
        assert!(echoed.far_ms > 3000, "{echoed:?}");

        // The user: kept, with no far side under it, and the repeat at its
        // end counted and placed.
        let mine = mic[1];
        assert_eq!(mine.outcome, "stored");
        assert_eq!(mine.echo.as_ref().map(|v| v.decision), Some(Decision::Keep));
        assert_eq!(mine.far_ms, 0);
        assert!((7700..=8000).contains(&mine.started_ms), "{mine:?}");
        assert!(mine.duration_ms > 2800, "{mine:?}");
        assert!(mine.sound_frames > 50 && mine.sound_frames <= mine.frames, "{mine:?}");
        assert!(mine.loudest > mine.room, "{mine:?}");
        assert_eq!((mine.raw_words, mine.words, mine.repeated_tail), (7, 7, 3));
        assert_eq!(mine.repeat_at_ms, Some(800));
    }
}
