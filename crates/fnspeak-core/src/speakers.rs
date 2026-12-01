// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Telling the voices on the far side of a call apart.
//!
//! Each utterance from the system-audio stream is turned into a voice
//! fingerprint (a speaker embedding) and compared with the voices heard so
//! far in this meeting. A close match joins that voice; anything else starts
//! a new one. Voices are numbered in the order they first speak: "Speaker 1",
//! "Speaker 2". Nothing here knows names, and nothing is kept past the
//! meeting: the fingerprints live in memory and go with the session.

use crate::stt::{TimedWord, SAMPLE_RATE};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Cosine similarity at or above which an utterance joins a voice already
/// heard. Lower merges different people into one speaker; higher splits one
/// person into several.
///
/// Set from recorded meetings with known speakers, scored with
/// `fnspeak-diarize` (in fnspeak-bench) and the CAM++ model the app
/// downloads. Someone's longer utterances score well above this against
/// their own voice, but most meetings have a pair of people who sound alike
/// and score around 0.5 against each other, so anything lower folds them
/// together. Higher mostly adds stray voices. Rerun the bench before moving
/// it, and with any other speaker model.
pub const SPEAKER_MATCH_THRESHOLD: f32 = 0.55;

/// Utterances shorter than this aren't fingerprinted: a "yeah" or "mm-hm"
/// doesn't carry enough voice to compare, and would start a phantom speaker.
/// They go to whoever spoke last on the far side. The length includes the
/// padding the segmenter keeps around speech (about 400 ms).
pub const MIN_FINGERPRINT_MS: u32 = 1500;

/// An utterance shorter than this can't start a new voice, unless it's the
/// first one heard. A few seconds of speech fingerprints too loosely to be
/// sure it's nobody already heard, and most "new" voices from short
/// utterances turn out to be someone who has spoken before. One that matches
/// nobody goes to its nearest voice, without pulling that voice towards it.
/// The cost: someone who never says more than a few words at a time doesn't
/// get a label of their own.
pub const NEW_VOICE_MS: u32 = 4000;

/// The pass after the meeting keeps a fingerprint of every utterance at least
/// this long. That is shorter than the live labeller trusts on its own, but
/// by then there are finished voices to compare it with.
pub const SECOND_PASS_MIN_MS: u32 = 800;

/// Long utterances are also fingerprinted in windows this long, this far
/// apart, so the pass after the meeting can hear the voice change inside one.
pub const WINDOW_MS: u32 = 1500;
pub const WINDOW_HOP_MS: u32 = 750;

fn samples(ms: u32) -> usize {
    (ms as u64 * SAMPLE_RATE as u64 / 1000) as usize
}

/// Whether an utterance of `len` samples gets a fingerprint when the live
/// labeller fingerprints from `min_fingerprint_ms`.
pub fn fingerprinted(len: usize, min_fingerprint_ms: u32) -> bool {
    len >= samples(min_fingerprint_ms.min(SECOND_PASS_MIN_MS))
}

/// Where each window of an utterance of `len` samples starts, in samples.
/// None for an utterance too short to hold a change of voice.
pub fn window_starts(len: usize) -> impl Iterator<Item = usize> {
    let (window, hop) = (samples(WINDOW_MS), samples(WINDOW_HOP_MS));
    let count = if len >= window + hop { (len - window) / hop + 1 } else { 0 };
    (0..count).map(move |i| i * hop)
}

/// Past this many voices, new ones join their nearest match. A call rarely
/// has more people talking, and a runaway count means the threshold is off.
pub const MAX_SPEAKERS: usize = 12;

/// The knobs of a [`VoiceLabeller`]. The defaults are what the app uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabellerConfig {
    /// See [`SPEAKER_MATCH_THRESHOLD`].
    pub threshold: f32,
    /// See [`MIN_FINGERPRINT_MS`].
    pub min_fingerprint_ms: u32,
    /// See [`NEW_VOICE_MS`].
    pub new_voice_ms: u32,
    /// See [`MAX_SPEAKERS`].
    pub max_speakers: usize,
}

impl Default for LabellerConfig {
    fn default() -> Self {
        LabellerConfig {
            threshold: SPEAKER_MATCH_THRESHOLD,
            min_fingerprint_ms: MIN_FINGERPRINT_MS,
            new_voice_ms: NEW_VOICE_MS,
            max_speakers: MAX_SPEAKERS,
        }
    }
}

/// "Speaker 3" for the third voice heard.
pub fn speaker_label(index: usize) -> String {
    format!("Speaker {}", index + 1)
}

/// Turns one utterance (16 kHz mono) into a voice fingerprint, or `None`
/// when it can't.
pub trait VoiceEmbedder: Send {
    fn embed(&mut self, audio: &[f32]) -> Option<Vec<f32>>;
}

/// One voice heard in a meeting.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub label: String,
    /// Unit-length average of the voice's fingerprints. Memory only, for
    /// this meeting: never written down, synced or compared across meetings.
    /// Names come from what's said (see [`crate::speaker_names`]).
    pub embedding: Vec<f32>,
    /// How many utterances were fingerprinted into it.
    pub utterances: usize,
}

/// Says who on the far side spoke an utterance.
pub trait SpeakerLabeller: Send {
    /// A label to store instead of "others", or `None` to leave it.
    /// `started_ms` is where the utterance began in the meeting.
    fn label(&mut self, audio: &[f32], started_ms: i64) -> Option<String>;

    /// The meeting is over: nothing more will be labelled.
    fn finish(&mut self) {}

    /// Now that everything has been heard, who really said each utterance.
    /// One entry per call to [`label`](Self::label), in the same order.
    /// `None` when there is nothing better to offer than the live labels.
    fn second_pass(&mut self) -> Option<Relabelling> {
        None
    }

    /// The voices heard so far, in the order they first spoke.
    fn voices(&self) -> Vec<Voice> {
        Vec::new()
    }

    /// How many people are on the far side, now that it's known: the
    /// meeting's invite turned up after it started, or someone edited who
    /// is in it. `None` when nobody knows. Only the pass after the meeting
    /// uses it; live labels don't change.
    fn expect_voices(&mut self, _far_side_people: Option<usize>) {}

    /// How every utterance of the meeting went, both sides, once it's over
    /// and before [`finish`](Self::finish). For the diagnostics file.
    fn utterances(&mut self, _counts: &[UtteranceCounts]) {}
}

/// Counts and times for one meeting utterance, mic or far side: how loud it
/// was, what the echo check made of it, how many words it came to and what
/// became of it. Numbers only, never audio or words, so it can sit in the
/// diagnostics file next to the scores. A line nobody said, or a phrase
/// written twice, can then be traced to the sound that made it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UtteranceCounts {
    /// "mic" or "far".
    pub source: &'static str,
    pub started_ms: i64,
    pub duration_ms: i64,
    /// From [`crate::stt::sound_check`] on the audio transcribed: 20 ms
    /// frames, those loud enough to be sound, those over the softer voice
    /// line, and the room's and loudest frame's level (RMS).
    pub frames: usize,
    pub sound_frames: usize,
    pub voice_frames: usize,
    pub room: f32,
    pub loudest: f32,
    /// What the echo check said about a mic utterance.
    pub echo: Option<crate::echo::Verdict>,
    /// How much of a mic utterance the far side's utterances overlap, ms.
    pub far_ms: i64,
    /// Words in the raw transcript and in the stored line.
    pub raw_words: usize,
    pub words: usize,
    /// Words at the end of the raw transcript that say again the words just
    /// before them, and where in the utterance that second copy starts, ms,
    /// when the speech engine gave word times.
    pub repeated_tail: usize,
    pub repeat_at_ms: Option<i64>,
    /// "stored", "empty" (transcribed to nothing), "echo" (dropped by the
    /// audio check), "echo words" or "echo words later" (dropped for the far
    /// side's words, as it came or once the meeting ended), "failed".
    pub outcome: &'static str,
}

struct Cluster {
    /// Sum of unit-length fingerprints; its direction is the centroid.
    sum: Vec<f32>,
    count: usize,
}

/// Groups utterances by voice as they arrive.
pub struct VoiceLabeller {
    embedder: Box<dyn VoiceEmbedder>,
    config: LabellerConfig,
    clusters: Vec<Cluster>,
    /// The far-side voice that spoke last.
    last: Option<usize>,
    /// What's kept of each utterance for the pass after the meeting.
    heard: Vec<Heard>,
    second: SecondPassConfig,
    diagnostics: Option<Diagnostics>,
}

impl VoiceLabeller {
    pub fn new(embedder: Box<dyn VoiceEmbedder>) -> Self {
        Self::with_config(embedder, LabellerConfig::default())
    }

    pub fn with_threshold(embedder: Box<dyn VoiceEmbedder>, threshold: f32) -> Self {
        Self::with_config(embedder, LabellerConfig { threshold, ..Default::default() })
    }

    pub fn with_config(embedder: Box<dyn VoiceEmbedder>, config: LabellerConfig) -> Self {
        VoiceLabeller {
            embedder,
            config,
            clusters: Vec::new(),
            last: None,
            heard: Vec::new(),
            second: SecondPassConfig::default(),
            diagnostics: None,
        }
    }

    /// Use these settings for the pass after the meeting.
    pub fn with_second_pass(mut self, config: SecondPassConfig) -> Self {
        self.second = config;
        self
    }

    /// Also write how each utterance scored to `file`, for tuning
    /// [`SPEAKER_MATCH_THRESHOLD`]. See [`Diagnostics`].
    pub fn with_diagnostics(mut self, file: impl Into<PathBuf>) -> Self {
        self.diagnostics = Some(Diagnostics::start(file.into(), self.config));
        self
    }

    /// How close a fingerprint is to each voice heard so far.
    fn scores(&self, embedding: &[f32]) -> Vec<f32> {
        self.clusters.iter().map(|c| if c.sum.len() == embedding.len() { cosine(&c.sum, embedding) } else { -1.0 }).collect()
    }

    fn assign(&mut self, embedding: &[f32], scores: &[f32], duration_ms: u64) -> (usize, &'static str) {
        let best = scores.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, score)) if score >= self.config.threshold => {
                let cluster = &mut self.clusters[i];
                cluster.sum.iter_mut().zip(embedding).for_each(|(s, e)| *s += e);
                cluster.count += 1;
                (i, "joined")
            }
            // Full: the nearest voice takes it, but isn't pulled towards it.
            Some((i, _)) if self.clusters.len() >= self.config.max_speakers => (i, "full"),
            // Too short to be sure it's someone new: same again.
            Some((i, _)) if duration_ms < self.config.new_voice_ms as u64 => (i, "nearest"),
            _ => {
                self.clusters.push(Cluster { sum: embedding.to_vec(), count: 1 });
                (self.clusters.len() - 1, "new")
            }
        }
    }
}

impl SpeakerLabeller for VoiceLabeller {
    fn label(&mut self, audio: &[f32], started_ms: i64) -> Option<String> {
        let long_enough = audio.len() as u64 * 1000 >= self.config.min_fingerprint_ms as u64 * SAMPLE_RATE as u64;
        let fingerprint =
            if fingerprinted(audio.len(), self.config.min_fingerprint_ms) { self.embedder.embed(audio).and_then(normalized) } else { None };
        let windows =
            window_starts(audio.len()).map(|at| self.embedder.embed(&audio[at..at + samples(WINDOW_MS)]).and_then(normalized)).collect();
        let duration_ms = (audio.len() as u64 * 1000 / SAMPLE_RATE as u64) as u32;
        // The live label only trusts a fingerprint from a long enough utterance.
        let embedding = fingerprint.clone().filter(|_| long_enough);
        self.heard.push(Heard { duration_ms, fingerprint, windows });
        // Too short or unreadable: whoever spoke last, if anyone has.
        let mut decision = if long_enough { "unreadable" } else { "short" };
        let mut scores = Vec::new();
        if let Some(embedding) = &embedding {
            scores = self.scores(embedding);
            let (voice, how) = self.assign(embedding, &scores, audio.len() as u64 * 1000 / SAMPLE_RATE as u64);
            self.last = Some(voice);
            decision = how;
        }
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            let duration_ms = audio.len() as u64 * 1000 / SAMPLE_RATE as u64;
            diagnostics.turn(started_ms, duration_ms, decision, self.last, &scores, embedding);
        }
        self.last.map(speaker_label)
    }

    fn expect_voices(&mut self, far_side_people: Option<usize>) {
        self.second.max_voices = far_side_people.filter(|&n| n > 0);
    }

    fn second_pass(&mut self) -> Option<Relabelling> {
        let relabelling = second_pass(&self.heard, &self.second)?;
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            diagnostics.second_pass(&relabelling);
        }
        Some(relabelling)
    }

    fn finish(&mut self) {
        let voices = self.voices();
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            diagnostics.finish(&voices);
        }
    }

    fn utterances(&mut self, counts: &[UtteranceCounts]) {
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            diagnostics.utterances(counts);
        }
    }

    fn voices(&self) -> Vec<Voice> {
        self.clusters
            .iter()
            .enumerate()
            .map(|(i, c)| Voice { label: speaker_label(i), embedding: normalized(c.sum.clone()).unwrap_or_default(), utterances: c.count })
            .collect()
    }
}

/// A plain-text record of how one meeting's far-side utterances scored, for
/// choosing [`SPEAKER_MATCH_THRESHOLD`] from real calls. One line per
/// utterance as it happens, then at the end every utterance's counts on
/// both sides (see [`UtteranceCounts`]) and how the voices and the
/// utterances compare with each other.
///
/// It holds similarity scores, counts, levels, times and labels. Never
/// audio, never words,
/// and never the fingerprints themselves, so a voice can't be rebuilt or
/// recognised from it. The words are in the transcript; `start_ms` lines the
/// two up.
///
/// TEMPORARY: written for every meeting while the threshold is being tuned.
/// Once it's settled, drop this or put it behind a setting.
struct Diagnostics {
    file: PathBuf,
    turns: usize,
    /// Fingerprints of this meeting's utterances by turn number, in memory
    /// only, for the comparison written at the end.
    fingerprints: Vec<(usize, Vec<f32>)>,
}

/// Files kept per folder; older meetings' are removed.
const DIAGNOSTICS_KEPT: usize = 10;
/// The utterance comparison grows with the square of this.
const DIAGNOSTICS_MAX_COMPARED: usize = 300;

impl Diagnostics {
    fn start(file: PathBuf, config: LabellerConfig) -> Self {
        let LabellerConfig { threshold, min_fingerprint_ms, new_voice_ms, max_speakers } = config;
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
            prune_diagnostics(dir, &file);
        }
        let header = format!(
            "# FnSpeak speaker diagnostics. Scores, times and labels only: no audio, no words, no voice fingerprints.\n\
             # threshold {threshold}  min_fingerprint_ms {min_fingerprint_ms}  new_voice_ms {new_voice_ms}  max_speakers {max_speakers}\n\
             # decision: new = started a voice, joined = matched one, full = nearest voice at the cap,\n\
             #           nearest = matched nobody but too short to start a voice, went to the nearest,\n\
             #           short / unreadable = not fingerprinted, went to whoever spoke last\n\
             # scores = similarity to Speaker 1, Speaker 2, ... as they stood before this turn\n\
             turn\tstart_ms\tduration_ms\tdecision\tlabel\tscores\n"
        );
        let _ = std::fs::write(&file, header);
        Diagnostics { file, turns: 0, fingerprints: Vec::new() }
    }

    fn append(&self, text: &str) {
        if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(&self.file) {
            let _ = file.write_all(text.as_bytes());
        }
    }

    fn turn(
        &mut self,
        started_ms: i64,
        duration_ms: u64,
        decision: &str,
        voice: Option<usize>,
        scores: &[f32],
        embedding: Option<Vec<f32>>,
    ) {
        let label = voice.map(speaker_label).unwrap_or_else(|| "others".into());
        self.append(&format!("{}\t{started_ms}\t{duration_ms}\t{decision}\t{label}\t{}\n", self.turns, row(scores)));
        if let Some(embedding) = embedding.filter(|_| self.fingerprints.len() < DIAGNOSTICS_MAX_COMPARED) {
            self.fingerprints.push((self.turns, embedding));
        }
        self.turns += 1;
    }

    fn second_pass(&mut self, relabelling: &Relabelling) {
        let mut out = String::from("\n# after the meeting: turn, then each stretch of it as from_ms-to_ms and who it went to\n");
        for (turn, spans) in relabelling.spans.iter().enumerate() {
            let stretches: Vec<String> = spans.iter().map(|s| format!("{}-{} {}", s.from_ms, s.to_ms, speaker_label(s.voice))).collect();
            out.push_str(&format!("{turn}\t{}\n", stretches.join(", ")));
        }
        self.append(&out);
    }

    fn utterances(&mut self, counts: &[UtteranceCounts]) {
        let mut out = String::from(
            "\n# utterances on both sides, in the order they were handled: counts, levels and times only\n\
             # sound = 20 ms frames, those over the sound line, those over the voice line, room and loudest RMS\n\
             # echo = the mic check's decision, share explained, correlation, lag_ms, own_ms, gain_db\n\
             # far_ms = far-side speech under a mic utterance; repeated = words at the end said twice, where the copy starts\n\
             source\tstart_ms\tduration_ms\tframes\tsound_frames\tvoice_frames\troom\tloudest\techo\techo_share\tcorrelation\tlag_ms\town_ms\tgain_db\tfar_ms\traw_words\twords\trepeated\trepeat_at_ms\toutcome\n",
        );
        for c in counts {
            let echo = match &c.echo {
                Some(v) => {
                    let decision = match v.decision {
                        crate::echo::Decision::Keep => "keep",
                        crate::echo::Decision::Drop => "drop",
                        crate::echo::Decision::Trim(..) => "trim",
                    };
                    format!("{decision}\t{:.2}\t{:.2}\t{}\t{}\t{:.1}", v.echo_share, v.correlation, v.lag_ms, v.own_ms, v.gain_db)
                }
                None => "-\t-\t-\t-\t-\t-".to_string(),
            };
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{echo}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                c.source,
                c.started_ms,
                c.duration_ms,
                c.frames,
                c.sound_frames,
                c.voice_frames,
                c.room,
                c.loudest,
                c.far_ms,
                c.raw_words,
                c.words,
                c.repeated_tail,
                c.repeat_at_ms.map_or("-".to_string(), |ms| ms.to_string()),
                c.outcome,
            ));
        }
        self.append(&out);
    }

    fn finish(&mut self, voices: &[Voice]) {
        let mut out = String::from("\n# voices: label, utterances fingerprinted into it, then its similarity to each voice\n");
        for voice in voices {
            let scores: Vec<f32> = voices.iter().map(|other| cosine(&voice.embedding, &other.embedding)).collect();
            out.push_str(&format!("{}\t{}\t{}\n", voice.label, voice.utterances, row(&scores)));
        }
        out.push_str("\n# utterances: turn, then its similarity to each fingerprinted turn, in the order of the turn column\n");
        for (turn, embedding) in &self.fingerprints {
            let scores: Vec<f32> = self.fingerprints.iter().map(|(_, other)| cosine(embedding, other)).collect();
            out.push_str(&format!("{turn}\t{}\n", row(&scores)));
        }
        self.append(&out);
        self.fingerprints.clear();
    }
}

/// What's kept of one far-side utterance once it has been labelled live:
/// how long it was and its fingerprints. Never the audio.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    pub duration_ms: u32,
    /// Of the whole utterance, unit length.
    pub fingerprint: Option<Vec<f32>>,
    /// One per [`window_starts`], unit length.
    pub windows: Vec<Option<Vec<f32>>>,
}

/// The knobs of [`second_pass`], set from recorded meetings with known
/// speakers (see `fnspeak-diarize`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondPassConfig {
    /// Groups of utterances are joined while they're at least this alike on
    /// average. Touchy either side: lower folds people who sound alike into
    /// one, higher leaves one person as several.
    pub cut: f32,
    /// Only utterances this long shape the groups. Shorter ones are told
    /// where they belong afterwards.
    pub seed_ms: u32,
    /// A group with less speech than this isn't a person: mostly it's two
    /// people caught in the same utterances.
    pub min_group_ms: u32,
    /// In a short meeting that would be most of what anyone said, so there
    /// the bar is this share of the speech that shaped the groups.
    pub min_group_share: f32,
    /// But however short the meeting, a voice needs this much: two long
    /// utterances' worth. Lower and one person on the far side of a call
    /// turns into two.
    pub min_group_floor_ms: u32,
    /// How many voices to expect, when that's known (the people invited,
    /// less the user). Past it the groups with least speech are dropped and
    /// their utterances go to whoever is nearest.
    pub max_voices: Option<usize>,
    /// Unless a group past that count holds at least this share of the
    /// speech: invites miss people, and someone who talks that much is real.
    pub uninvited_share: f32,
    /// Inside an utterance, nobody speaks for less than this.
    pub min_run_ms: u32,
    /// Inside an utterance, another voice has to beat the utterance's own by
    /// this share to take a stretch of it.
    pub margin: f32,
    /// Grouping costs the cube of this, so past it only the longest
    /// utterances shape the groups.
    pub max_seeds: usize,
}

impl Default for SecondPassConfig {
    fn default() -> Self {
        SecondPassConfig {
            cut: 0.5,
            seed_ms: 3000,
            min_group_ms: 20_000,
            min_group_share: 0.03,
            min_group_floor_ms: 6000,
            max_voices: None,
            uninvited_share: 0.06,
            min_run_ms: 1000,
            margin: 0.1,
            max_seeds: 1000,
        }
    }
}

/// Part of an utterance that one voice spoke. Times count from the start of
/// the utterance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from_ms: u32,
    pub to_ms: u32,
    /// Index into [`Relabelling::voices`]; [`speaker_label`] names it.
    pub voice: usize,
}

/// The outcome of [`second_pass`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Relabelling {
    /// For each utterance, who spoke which part of it, in order. Most have
    /// one span covering all of it.
    pub spans: Vec<Vec<Span>>,
    /// The voices, numbered in the order they first speak.
    pub voices: Vec<Voice>,
}

/// Label a whole meeting's utterances again, now that all of it has been
/// heard. The live labeller has to decide as each utterance arrives, so who
/// speaks first shapes every voice after it. Here the long utterances are
/// grouped all at once, each utterance goes to the group it's nearest, and
/// the windows inside a long utterance show where the voice changes.
///
/// `None` when no utterance has a fingerprint.
pub fn second_pass(heard: &[Heard], config: &SecondPassConfig) -> Option<Relabelling> {
    let dims = heard.iter().find_map(|h| h.fingerprint.as_ref())?.len();
    let print = |i: usize| heard[i].fingerprint.as_deref().filter(|f| f.len() == dims);
    let seconds = |i: usize| heard[i].duration_ms as f32 / 1000.0;
    let prints: Vec<usize> = (0..heard.len()).filter(|&i| print(i).is_some()).collect();
    let mut seeds: Vec<usize> = prints.iter().copied().filter(|&i| heard[i].duration_ms >= config.seed_ms).collect();
    if seeds.len() > config.max_seeds {
        seeds.sort_by_key(|&i| std::cmp::Reverse(heard[i].duration_ms));
        seeds.truncate(config.max_seeds);
        seeds.sort_unstable();
    }

    // Too little to tell anyone apart: one voice.
    if seeds.len() < 2 {
        let mut sum = vec![0.0; dims];
        for &i in &prints {
            add(&mut sum, print(i)?, seconds(i));
        }
        let spans = heard.iter().map(|h| vec![Span { from_ms: 0, to_ms: h.duration_ms, voice: 0 }]).collect();
        let voice = Voice { label: speaker_label(0), embedding: normalized(sum).unwrap_or_default(), utterances: prints.len() };
        return Some(Relabelling { spans, voices: vec![voice] });
    }

    let vectors: Vec<&[f32]> = seeds.iter().filter_map(|&i| print(i)).collect();
    let mut groups: Vec<Vec<usize>> =
        cluster(&vectors, config.cut).into_iter().map(|g| g.into_iter().map(|at| seeds[at]).collect()).collect();
    let spoken = |g: &Vec<usize>| g.iter().map(|&i| heard[i].duration_ms as u64).sum::<u64>();
    let all: u64 = groups.iter().map(spoken).sum();
    let least =
        (config.min_group_ms as u64).min(((config.min_group_share as f64 * all as f64) as u64).max(config.min_group_floor_ms as u64));
    if groups.iter().any(|g| spoken(g) >= least) {
        groups.retain(|g| spoken(g) >= least);
    } else {
        let biggest = groups.iter().map(spoken).max().unwrap_or(0);
        let at = groups.iter().position(|g| spoken(g) == biggest).unwrap_or(0);
        groups = vec![groups.swap_remove(at)];
    }

    // More groups than there are people: the ones with least speech aren't
    // anyone. (Joining the two most alike instead folds together the two
    // real people who sound alike, and leaves the scrap standing.)
    let all: u64 = groups.iter().map(spoken).sum();
    while groups.len() > config.max_voices.unwrap_or(usize::MAX).max(1) {
        let least = groups.iter().map(spoken).min().unwrap_or(0);
        if least as f64 >= config.uninvited_share as f64 * all as f64 {
            break;
        }
        let at = groups.iter().rposition(|g| spoken(g) == least).unwrap_or(0);
        groups.remove(at);
    }

    // Each group's voice: its utterances' fingerprints, weighted by length.
    let mut voices: Vec<Vec<f32>> = groups
        .iter()
        .map(|g| {
            let mut sum = vec![0.0; dims];
            g.iter().for_each(|&i| add(&mut sum, print(i).unwrap_or(&[]), seconds(i)));
            sum
        })
        .collect();
    // Every fingerprinted utterance goes to its nearest voice, and the long
    // ones then say what that voice is. Twice, so strays settle.
    let mut labels: Vec<Option<usize>> = vec![None; heard.len()];
    for _ in 0..2 {
        let unit: Vec<Vec<f32>> = voices.iter().map(|v| normalized(v.clone()).unwrap_or_else(|| vec![0.0; dims])).collect();
        let mut sums = vec![vec![0.0; dims]; voices.len()];
        for &i in &prints {
            let Some(fingerprint) = print(i) else { continue };
            let voice = nearest(&unit, fingerprint);
            labels[i] = Some(voice);
            if heard[i].duration_ms >= config.seed_ms {
                add(&mut sums[voice], fingerprint, seconds(i));
            }
        }
        voices = sums;
    }
    let unit: Vec<Vec<f32>> = voices.iter().map(|v| normalized(v.clone()).unwrap_or_else(|| vec![0.0; dims])).collect();

    // An utterance with no fingerprint goes with the one before it, or
    // failing that the first one after.
    let mut last = None;
    for label in labels.iter_mut() {
        *label = label.or(last);
        last = *label;
    }
    let mut next = None;
    for label in labels.iter_mut().rev() {
        *label = label.or(next);
        next = *label;
    }

    let mut spans: Vec<Vec<Span>> = heard.iter().zip(&labels).map(|(h, own)| stretches(h, own.unwrap_or(0), &unit, dims, config)).collect();

    // Number the voices in the order they first speak, dropping any that
    // ended up with nothing.
    let mut order: Vec<usize> = Vec::new();
    let mut counts: Vec<usize> = Vec::new();
    for utterance in spans.iter_mut() {
        for span in utterance.iter_mut() {
            let at = order.iter().position(|&v| v == span.voice).unwrap_or_else(|| {
                order.push(span.voice);
                counts.push(0);
                order.len() - 1
            });
            span.voice = at;
        }
        if let Some(most) = utterance.iter().max_by_key(|s| s.to_ms - s.from_ms) {
            counts[most.voice] += 1;
        }
    }
    let voices = order
        .iter()
        .zip(&counts)
        .enumerate()
        .map(|(at, (&was, &utterances))| Voice { label: speaker_label(at), embedding: unit[was].clone(), utterances })
        .collect();
    Some(Relabelling { spans, voices })
}

/// The words of one utterance that go to one voice, and when in the
/// utterance that stretch runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub voice: usize,
    /// Which of the utterance's words. Empty when there are no word times.
    pub words: std::ops::Range<usize>,
    pub from_ms: u32,
    pub to_ms: u32,
}

/// Divide an utterance's words between the voices [`second_pass`] heard in
/// it. A word goes with the span it starts in. A span no word starts in is
/// dropped, and neighbours left with the same voice are joined, so each piece
/// has words and the pieces cover the utterance end to end.
///
/// Without word times the utterance can't be cut: it comes back as one piece
/// for the voice that spoke most of it.
pub fn split_words(words: &[TimedWord], spans: &[Span]) -> Vec<Piece> {
    let (Some(first), Some(last)) = (spans.first(), spans.last()) else { return Vec::new() };
    if words.is_empty() || spans.len() == 1 {
        let mut spoke: Vec<(usize, u32)> = Vec::new();
        for span in spans {
            match spoke.iter_mut().find(|s| s.0 == span.voice) {
                Some(s) => s.1 += span.to_ms - span.from_ms,
                None => spoke.push((span.voice, span.to_ms - span.from_ms)),
            }
        }
        // The first of the voices that spoke longest.
        let most = spoke.iter().map(|s| s.1).max().unwrap_or(0);
        let voice = spoke.iter().find(|s| s.1 == most).map_or(first.voice, |s| s.0);
        return vec![Piece { voice, words: 0..words.len(), from_ms: first.from_ms, to_ms: last.to_ms }];
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for (at, word) in words.iter().enumerate() {
        let ms = (word.start.max(0.0) * 1000.0) as u32;
        let span = spans.iter().find(|s| ms < s.to_ms).unwrap_or(last);
        match pieces.last_mut() {
            Some(piece) if piece.voice == span.voice => piece.words.end = at + 1,
            _ => pieces.push(Piece { voice: span.voice, words: at..at + 1, from_ms: span.from_ms, to_ms: last.to_ms }),
        }
    }
    // End to end: each piece runs until the next begins.
    if let Some(piece) = pieces.first_mut() {
        piece.from_ms = first.from_ms;
    }
    for at in 1..pieces.len() {
        pieces[at - 1].to_ms = pieces[at].from_ms;
    }
    pieces
}

/// Join fingerprints into groups: the two groups most alike on average are
/// merged, over and over, until the closest pair is less than `cut` alike.
/// Returns indices into `vectors`.
fn cluster(vectors: &[&[f32]], cut: f32) -> Vec<Vec<usize>> {
    let n = vectors.len();
    // Between two groups: the sum of how alike each pair across them is.
    let mut alike = vec![0f32; n * n];
    for a in 0..n {
        for b in a + 1..n {
            let dot: f32 = vectors[a].iter().zip(vectors[b]).map(|(x, y)| x * y).sum();
            alike[a * n + b] = dot;
            alike[b * n + a] = dot;
        }
    }
    let mut members: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    let mut alive: Vec<usize> = (0..n).collect();
    while alive.len() > 1 {
        let mut best = (f32::NEG_INFINITY, 0, 0);
        for (at, &a) in alive.iter().enumerate() {
            for &b in &alive[at + 1..] {
                let average = alike[a * n + b] / (members[a].len() * members[b].len()) as f32;
                if average > best.0 {
                    best = (average, a, b);
                }
            }
        }
        let (average, a, b) = best;
        if average < cut {
            break;
        }
        let moved = std::mem::take(&mut members[b]);
        members[a].extend(moved);
        for &x in alive.iter().filter(|&&x| x != a && x != b) {
            alike[a * n + x] += alike[b * n + x];
            alike[x * n + a] = alike[a * n + x];
        }
        alive.retain(|&x| x != b);
    }
    alive.into_iter().map(|a| std::mem::take(&mut members[a])).collect()
}

/// Who spoke which part of one utterance. Mostly `own`, the voice the whole
/// utterance is nearest to. Each window says which voice it sounds like,
/// loudest in its middle; where another voice clearly leads for long enough,
/// that stretch is theirs.
fn stretches(heard: &Heard, own: usize, voices: &[Vec<f32>], dims: usize, config: &SecondPassConfig) -> Vec<Span> {
    let whole = vec![Span { from_ms: 0, to_ms: heard.duration_ms, voice: own }];
    // Ten milliseconds a step.
    const STEP_MS: u32 = 10;
    let steps = (heard.duration_ms / STEP_MS) as usize;
    if voices.len() < 2 || steps == 0 || heard.windows.iter().all(Option::is_none) {
        return whole;
    }
    let mut votes = vec![vec![0f32; steps]; voices.len()];
    let mut covered = vec![false; steps];
    for (at, window) in heard.windows.iter().enumerate() {
        let Some(window) = window.as_deref().filter(|w| w.len() == dims) else { continue };
        let from = (at as u32 * WINDOW_HOP_MS / STEP_MS) as usize;
        let to = (from + (WINDOW_MS / STEP_MS) as usize).min(steps);
        if from >= to {
            continue;
        }
        let width = to - from;
        for (voice, votes) in voices.iter().zip(votes.iter_mut()) {
            let score: f32 = window.iter().zip(voice).map(|(x, y)| x * y).sum();
            for (step, vote) in votes[from..to].iter_mut().enumerate() {
                // A raised cosine: the middle of a window counts most.
                let weight =
                    if width > 2 { 0.5 - 0.5 * (std::f32::consts::TAU * (step + 1) as f32 / (width + 1) as f32).cos() } else { 1.0 };
                *vote += score * weight;
            }
        }
        covered[from..to].iter_mut().for_each(|c| *c = true);
    }
    let mut who: Vec<usize> = (0..steps)
        .map(|step| {
            if !covered[step] {
                return own;
            }
            let (mut best, mut leader) = (f32::NEG_INFINITY, own);
            for (voice, votes) in votes.iter().enumerate() {
                if votes[step] > best {
                    (best, leader) = (votes[step], voice);
                }
            }
            if best - votes[own][step] > config.margin * best.max(1e-6) {
                leader
            } else {
                own
            }
        })
        .collect();

    // Nobody speaks for less than min_run_ms: the shortest stretch goes to
    // the longer of its neighbours, until none is that short.
    let shortest_allowed = (config.min_run_ms / STEP_MS) as usize;
    loop {
        let runs = runs(&who);
        if runs.len() < 2 {
            break;
        }
        let length = |r: &(usize, usize)| r.1 - r.0;
        let at = (0..runs.len()).min_by_key(|&i| length(&runs[i])).unwrap_or(0);
        if length(&runs[at]) >= shortest_allowed {
            break;
        }
        let left = at.checked_sub(1).map(|i| length(&runs[i]));
        let right = runs.get(at + 1).map(length);
        let takes = if left >= right { who[runs[at].0 - 1] } else { who[runs[at].1] };
        who[runs[at].0..runs[at].1].iter_mut().for_each(|w| *w = takes);
    }
    let runs = runs(&who);
    let last = runs.len() - 1;
    runs.iter()
        .enumerate()
        .map(|(i, &(from, to))| Span {
            from_ms: from as u32 * STEP_MS,
            to_ms: if i == last { heard.duration_ms } else { to as u32 * STEP_MS },
            voice: who[from],
        })
        .collect()
}

/// The stretches of equal values in `who`, as (from, to) with `to` exclusive.
fn runs(who: &[usize]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut from = 0;
    for at in 1..=who.len() {
        if at == who.len() || who[at] != who[from] {
            runs.push((from, at));
            from = at;
        }
    }
    runs
}

fn add(sum: &mut [f32], vector: &[f32], weight: f32) {
    sum.iter_mut().zip(vector).for_each(|(s, v)| *s += v * weight);
}

/// The first of `voices` (unit length) that `fingerprint` is most like.
fn nearest(voices: &[Vec<f32>], fingerprint: &[f32]) -> usize {
    let (mut best, mut at) = (f32::NEG_INFINITY, 0);
    for (i, voice) in voices.iter().enumerate() {
        let score: f32 = voice.iter().zip(fingerprint).map(|(x, y)| x * y).sum();
        if score > best {
            (best, at) = (score, i);
        }
    }
    at
}

fn row(scores: &[f32]) -> String {
    scores.iter().map(|s| format!("{s:.2}")).collect::<Vec<_>>().join(" ")
}

/// Keep the newest few diagnostics files in `dir`, and always `keep`.
fn prune_diagnostics(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p != keep && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(DIAGNOSTICS_PREFIX)))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort();
    let extra = files.len().saturating_sub(DIAGNOSTICS_KEPT - 1);
    for (_, old) in files.into_iter().take(extra) {
        let _ = std::fs::remove_file(old);
    }
}

const DIAGNOSTICS_PREFIX: &str = "speakers-meeting-";

/// Where a meeting's speaker diagnostics go, inside `dir`.
pub fn diagnostics_file(dir: &Path, meeting_id: i64) -> PathBuf {
    dir.join(format!("{DIAGNOSTICS_PREFIX}{meeting_id}.txt"))
}

fn normalized(mut v: Vec<f32>) -> Option<Vec<f32>> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if v.is_empty() || !norm.is_finite() || norm <= f32::EPSILON {
        return None;
    }
    v.iter_mut().for_each(|x| *x /= norm);
    Some(v)
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norms = a.iter().map(|x| x * x).sum::<f32>().sqrt() * b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norms > f32::EPSILON {
        dot / norms
    } else {
        0.0
    }
}

/// Fingerprints with a sherpa-onnx speaker-embedding model. The model is
/// loaded on first use, on the meeting's worker thread, so starting a
/// meeting doesn't wait for it.
#[cfg(feature = "parakeet")]
pub struct SherpaEmbedder {
    model: std::path::PathBuf,
    extractor: Option<sherpa_rs::speaker_id::EmbeddingExtractor>,
    failed: bool,
}

#[cfg(feature = "parakeet")]
impl SherpaEmbedder {
    pub fn new(model: impl Into<std::path::PathBuf>) -> Self {
        SherpaEmbedder { model: model.into(), extractor: None, failed: false }
    }
}

#[cfg(feature = "parakeet")]
impl VoiceEmbedder for SherpaEmbedder {
    fn embed(&mut self, audio: &[f32]) -> Option<Vec<f32>> {
        use sherpa_rs::speaker_id::{EmbeddingExtractor, ExtractorConfig};
        if self.failed {
            return None;
        }
        if self.extractor.is_none() {
            let config = ExtractorConfig { model: self.model.to_string_lossy().into_owned(), ..Default::default() };
            match EmbeddingExtractor::new(config) {
                Ok(extractor) => self.extractor = Some(extractor),
                Err(e) => {
                    log::warn!("speaker model wouldn't load, far-side speakers stay unseparated: {e}");
                    self.failed = true;
                    return None;
                }
            }
        }
        self.extractor.as_mut()?.compute_speaker_embedding(audio.to_vec(), SAMPLE_RATE).ok()
    }
}

/// A truncated download isn't a model; sherpa-onnx aborts on one.
#[cfg(feature = "parakeet")]
const MIN_MODEL_BYTES: u64 = 1_000_000;

/// The labeller for a meeting, given where the speaker-embedding model
/// should be. `None` when this build has no model runtime or the file isn't
/// there, and then the far side stays "others". With `diagnostics`, the
/// meeting's scores are written to that file (see [`diagnostics_file`]).
///
/// `far_side_people` is how many people are expected on the far side, when
/// the meeting's invite says. The pass after the meeting won't find more.
pub fn voice_labeller(
    model: Option<&Path>,
    diagnostics: Option<PathBuf>,
    far_side_people: Option<usize>,
) -> Option<Box<dyn SpeakerLabeller>> {
    #[cfg(feature = "parakeet")]
    {
        let model = model?;
        let size = std::fs::metadata(model).ok().filter(|m| m.is_file())?.len();
        if size < MIN_MODEL_BYTES {
            return None;
        }
        let second = SecondPassConfig { max_voices: far_side_people.filter(|&n| n > 0), ..Default::default() };
        let labeller = VoiceLabeller::new(Box::new(SherpaEmbedder::new(model))).with_second_pass(second);
        Some(Box::new(match diagnostics {
            Some(file) => labeller.with_diagnostics(file),
            None => labeller,
        }))
    }
    #[cfg(not(feature = "parakeet"))]
    {
        let _ = (model, diagnostics, far_side_people);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Reads the fingerprint straight out of the audio's first three samples.
    struct FirstSamples;
    impl VoiceEmbedder for FirstSamples {
        fn embed(&mut self, audio: &[f32]) -> Option<Vec<f32>> {
            (audio[0] >= 0.0).then(|| audio[..3].to_vec())
        }
    }

    fn utterance(voice: [f32; 3], ms: u32) -> Vec<f32> {
        let mut audio = vec![0.0; (ms * SAMPLE_RATE / 1000) as usize];
        audio[..3].copy_from_slice(&voice);
        audio
    }

    const ANA: [f32; 3] = [1.0, 0.1, 0.0];
    const ANA_AGAIN: [f32; 3] = [0.9, 0.0, 0.2];
    const BEN: [f32; 3] = [0.0, 1.0, 0.1];
    const CAT: [f32; 3] = [0.1, 0.0, 1.0];
    const UNREADABLE: [f32; 3] = [-1.0, 0.0, 0.0];

    fn labeller() -> VoiceLabeller {
        VoiceLabeller::new(Box::new(FirstSamples))
    }

    #[test]
    fn groups_similar_voices_and_numbers_them_in_order() {
        let mut l = labeller();
        let said = [ANA, BEN, ANA_AGAIN, CAT, BEN, ANA];
        let labels: Vec<String> = said.iter().map(|v| l.label(&utterance(*v, 6000), 0).unwrap()).collect();
        assert_eq!(labels, ["Speaker 1", "Speaker 2", "Speaker 1", "Speaker 3", "Speaker 2", "Speaker 1"]);

        let voices = l.voices();
        assert_eq!(voices.iter().map(|v| v.utterances).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(voices[1].label, "Speaker 2");
        // Centroids come back unit length, ready to compare.
        for v in &voices {
            assert!((cosine(&v.embedding, &v.embedding) - 1.0).abs() < 1e-5);
            assert!((v.embedding.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-5);
        }
        assert!(cosine(&voices[0].embedding, &ANA) > 0.95);
    }

    #[test]
    fn short_utterances_go_to_whoever_spoke_last() {
        let mut l = labeller();
        // Nobody has spoken yet: nothing to inherit, and no speaker is made up.
        assert_eq!(l.label(&utterance(BEN, 600), 0), None);
        assert_eq!(l.label(&utterance(ANA, 3000), 0).as_deref(), Some("Speaker 1"));
        // Ben's "yeah" is too short to tell from Ana, so it stays with her.
        assert_eq!(l.label(&utterance(BEN, 600), 0).as_deref(), Some("Speaker 1"));
        assert_eq!(l.voices().len(), 1);
        assert_eq!(l.voices()[0].utterances, 1);
        assert_eq!(l.label(&utterance(BEN, NEW_VOICE_MS), 0).as_deref(), Some("Speaker 2"));
        assert_eq!(l.label(&utterance(ANA, MIN_FINGERPRINT_MS - 1), 0).as_deref(), Some("Speaker 2"));
        // Long enough to fingerprint, so it's compared and goes back to Ana.
        assert_eq!(l.label(&utterance(ANA, MIN_FINGERPRINT_MS), 0).as_deref(), Some("Speaker 1"));
    }

    #[test]
    fn a_few_seconds_cannot_start_a_voice_but_can_join_one() {
        let mut l = labeller();
        // The first voice starts from whatever can be fingerprinted.
        assert_eq!(l.label(&utterance(ANA, 2000), 0).as_deref(), Some("Speaker 1"));
        // Ben matches nobody, but three seconds isn't enough to be sure he's
        // new: he goes to the nearest voice and doesn't shift it.
        assert_eq!(l.label(&utterance(BEN, 3000), 0).as_deref(), Some("Speaker 1"));
        assert_eq!(l.voices().len(), 1);
        assert_eq!(l.voices()[0].utterances, 1);
        assert!(cosine(&l.voices()[0].embedding, &ANA) > 0.99);
        // A longer turn gives him his own voice, and short ones then join it.
        assert_eq!(l.label(&utterance(BEN, NEW_VOICE_MS), 0).as_deref(), Some("Speaker 2"));
        assert_eq!(l.label(&utterance(BEN, 2000), 0).as_deref(), Some("Speaker 2"));
        assert_eq!(l.label(&utterance(ANA_AGAIN, 2000), 0).as_deref(), Some("Speaker 1"));
        assert_eq!(l.voices().iter().map(|v| v.utterances).collect::<Vec<_>>(), [2, 2]);
    }

    /// A fingerprint that's mostly `voice`, nudged so no two are identical.
    fn print(voice: [f32; 3], nudge: f32) -> Option<Vec<f32>> {
        normalized(vec![voice[0] + nudge, voice[1] - nudge / 2.0, voice[2] + nudge / 3.0])
    }

    fn said(voice: [f32; 3], ms: u32, nudge: f32) -> Heard {
        Heard { duration_ms: ms, fingerprint: print(voice, nudge), windows: Vec::new() }
    }

    fn voices_of(relabelling: &Relabelling) -> Vec<usize> {
        relabelling.spans.iter().map(|spans| spans[0].voice).collect()
    }

    #[test]
    fn second_pass_groups_the_whole_meeting_at_once() {
        let unheard = Heard { duration_ms: 500, fingerprint: None, windows: Vec::new() };
        let heard = vec![
            unheard.clone(),
            said(ANA, 9000, 0.00),
            said(BEN, 8000, 0.02),
            said(ANA, 7000, 0.04),
            unheard.clone(),
            said(BEN, 9000, -0.03),
            // Too short to shape a voice, long enough to be told whose it is.
            said(BEN, 1000, 0.05),
            said(ANA, 8000, -0.02),
            said(BEN, 6000, 0.01),
        ];
        let relabelling = second_pass(&heard, &SecondPassConfig::default()).unwrap();
        // Numbered in the order they first speak. The one nobody could
        // fingerprint goes with the utterance before it, or the first after.
        assert_eq!(voices_of(&relabelling), [0, 0, 1, 0, 0, 1, 1, 0, 1]);
        assert!(relabelling.spans.iter().zip(&heard).all(|(s, h)| s.len() == 1 && s[0].from_ms == 0 && s[0].to_ms == h.duration_ms));
        assert_eq!(relabelling.voices.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(), ["Speaker 1", "Speaker 2"]);
        assert_eq!(relabelling.voices.iter().map(|v| v.utterances).collect::<Vec<_>>(), [5, 4]);
        assert!(cosine(&relabelling.voices[1].embedding, &BEN) > 0.95);

        // Who speaks first doesn't change who is grouped with whom.
        let backwards: Vec<Heard> = heard.iter().rev().cloned().collect();
        let other = second_pass(&backwards, &SecondPassConfig::default()).unwrap();
        assert_eq!(voices_of(&other), [0, 1, 0, 0, 0, 1, 0, 1, 1]);
    }

    #[test]
    fn second_pass_folds_a_scrap_of_a_voice_into_its_nearest() {
        // Twelve seconds of something between Ana and Cat, in a meeting of
        // eight minutes, isn't a person.
        let between = [0.45, 0.0, 0.9];
        let mut heard = vec![said(between, 6000, 0.0)];
        for i in 0..16 {
            heard.push(said(ANA, 15_000, 0.002 * i as f32));
            heard.push(said(BEN, 15_000, 0.002 * i as f32));
        }
        heard.push(said(between, 6000, 0.02));
        let relabelling = second_pass(&heard, &SecondPassConfig::default()).unwrap();
        assert_eq!(relabelling.voices.len(), 2);
        assert_eq!((relabelling.spans[0][0].voice, relabelling.spans[1][0].voice, relabelling.spans[33][0].voice), (0, 0, 0));
        // With enough of it, it is one.
        let more: Vec<Heard> = heard.iter().cloned().chain((0..4).map(|i| said(between, 6000, 0.01 * i as f32))).collect();
        assert_eq!(second_pass(&more, &SecondPassConfig::default()).unwrap().voices.len(), 3);
        // And in a meeting of a minute, twelve seconds is someone.
        let short: Vec<Heard> = [&heard[..5], &heard[33..]].concat();
        assert_eq!(second_pass(&short, &SecondPassConfig::default()).unwrap().voices.len(), 3);
    }

    #[test]
    fn second_pass_expects_the_people_invited() {
        let meeting = |cat_ms: u32| {
            let mut heard = Vec::new();
            for i in 0..6 {
                heard.push(said(ANA, 12_000, 0.01 * i as f32));
                heard.push(said(BEN, 12_000, 0.01 * i as f32));
            }
            heard.push(said(CAT, cat_ms, 0.0));
            heard
        };
        let voices =
            |heard: &[Heard], max_voices| second_pass(heard, &SecondPassConfig { max_voices, ..Default::default() }).unwrap().voices.len();
        // Seven seconds of a third voice: someone, unless only two were invited.
        let scrap = meeting(7000);
        assert_eq!(voices(&scrap, None), 3);
        assert_eq!(voices(&scrap, Some(3)), 3);
        assert_eq!(voices(&scrap, Some(2)), 2);
        let relabelling = second_pass(&scrap, &SecondPassConfig { max_voices: Some(2), ..Default::default() }).unwrap();
        assert_eq!(voices_of(&relabelling)[..2], [0, 1]);
        // Invites miss people. A third voice with a real share of the meeting stays.
        let mut joined = meeting(12_000);
        joined.push(said(CAT, 12_000, 0.02));
        assert_eq!(voices(&joined, Some(2)), 3);
        // An invite with nobody on it doesn't make two big voices one.
        assert_eq!(voices(&scrap, Some(0)), 2);
    }

    #[test]
    fn the_expected_voices_can_change_while_the_meeting_runs() {
        let mut heard = Vec::new();
        for i in 0..6 {
            heard.push(said(ANA, 12_000, 0.01 * i as f32));
            heard.push(said(BEN, 12_000, 0.01 * i as f32));
        }
        heard.push(said(CAT, 7000, 0.0));
        let mut l = labeller();
        l.heard = heard;
        assert_eq!(l.second_pass().unwrap().voices.len(), 3);
        // The invite turned up late: two people on the far side.
        l.expect_voices(Some(2));
        assert_eq!(l.second_pass().unwrap().voices.len(), 2);
        // Started with an invite, then everyone was taken off it.
        let mut invited = labeller().with_second_pass(SecondPassConfig { max_voices: Some(2), ..Default::default() });
        invited.heard = l.heard.clone();
        invited.expect_voices(Some(0));
        assert_eq!(invited.second_pass().unwrap().voices.len(), 3);
        invited.expect_voices(None);
        assert_eq!(invited.second_pass().unwrap().voices.len(), 3);
    }

    #[test]
    fn second_pass_with_little_to_go_on() {
        assert_eq!(second_pass(&[], &SecondPassConfig::default()), None);
        let unheard = Heard { duration_ms: 500, fingerprint: None, windows: Vec::new() };
        assert_eq!(second_pass(&[unheard.clone(), unheard.clone()], &SecondPassConfig::default()), None);
        // One long utterance can't be told from anything: everyone is one voice.
        let relabelling = second_pass(&[unheard, said(ANA, 5000, 0.0), said(BEN, 2000, 0.0)], &SecondPassConfig::default()).unwrap();
        assert_eq!(voices_of(&relabelling), [0, 0, 0]);
        assert_eq!(relabelling.voices.len(), 1);
    }

    #[test]
    fn second_pass_finds_the_voice_changing_inside_an_utterance() {
        let windows = |voices: &[[f32; 3]]| voices.iter().enumerate().map(|(i, v)| print(*v, 0.01 * i as f32)).collect::<Vec<_>>();
        let mut heard = vec![said(ANA, 12_000, 0.0), said(BEN, 12_000, 0.0), said(ANA, 12_000, 0.02), said(BEN, 12_000, 0.02)];
        // Six seconds, seven windows: Ana for the first half, Ben for the rest.
        heard.push(Heard { duration_ms: 6000, fingerprint: print(ANA, 0.3), windows: windows(&[ANA, ANA, ANA, BEN, BEN, BEN, BEN]) });
        // Ben is heard in one window in the middle of Ana: under a second of lead, so no change.
        heard.push(Heard { duration_ms: 6000, fingerprint: print(ANA, 0.1), windows: windows(&[ANA, ANA, ANA, BEN, ANA, ANA, ANA]) });
        // The whole utterance sounded most like Ben, but its windows are all Ana's.
        heard.push(Heard { duration_ms: 6000, fingerprint: print(BEN, 0.0), windows: windows(&[ANA; 7]) });
        let relabelling = second_pass(&heard, &SecondPassConfig::default()).unwrap();

        let changed = &relabelling.spans[4];
        assert_eq!(changed.iter().map(|s| s.voice).collect::<Vec<_>>(), [0, 1]);
        assert_eq!((changed[0].from_ms, changed[1].to_ms), (0, 6000));
        assert_eq!(changed[0].to_ms, changed[1].from_ms);
        assert!((2200..=3400).contains(&changed[0].to_ms), "changed at {} ms", changed[0].to_ms);
        assert_eq!(relabelling.spans[5], [Span { from_ms: 0, to_ms: 6000, voice: 0 }]);
        assert_eq!(relabelling.spans[6], [Span { from_ms: 0, to_ms: 6000, voice: 0 }]);
    }

    #[test]
    fn words_go_with_the_voice_that_was_speaking() {
        let word = |w: &str, start: f32| TimedWord { word: w.into(), start };
        let words = [
            word("so", 0.1),
            word("we", 0.4),
            word("ship", 0.8),
            word("friday", 1.3),
            word("yes", 2.6),
            word("agreed", 3.1),
            word("good", 5.2),
        ];
        let spans = [
            Span { from_ms: 0, to_ms: 2000, voice: 0 },
            Span { from_ms: 2000, to_ms: 4000, voice: 1 },
            // Nobody's words start in here, so it isn't a piece of its own.
            Span { from_ms: 4000, to_ms: 5000, voice: 2 },
            Span { from_ms: 5000, to_ms: 6000, voice: 0 },
        ];
        let pieces = split_words(&words, &spans);
        assert_eq!(
            pieces,
            [
                Piece { voice: 0, words: 0..4, from_ms: 0, to_ms: 2000 },
                Piece { voice: 1, words: 4..6, from_ms: 2000, to_ms: 5000 },
                Piece { voice: 0, words: 6..7, from_ms: 5000, to_ms: 6000 },
            ]
        );
        // Neighbours with the same voice once the wordless stretch is gone: one piece.
        let back = [spans[0], Span { voice: 0, ..spans[1] }];
        assert_eq!(split_words(&words[..6], &back), [Piece { voice: 0, words: 0..6, from_ms: 0, to_ms: 4000 }]);
        // No word times: the utterance can't be cut, and goes to whoever spoke most of it.
        let mostly_ben = [Span { from_ms: 0, to_ms: 2000, voice: 0 }, Span { from_ms: 2000, to_ms: 6000, voice: 1 }];
        assert_eq!(split_words(&[], &mostly_ben), [Piece { voice: 1, words: 0..0, from_ms: 0, to_ms: 6000 }]);
        assert!(split_words(&words, &[]).is_empty());
    }

    #[test]
    fn the_labeller_keeps_fingerprints_and_never_audio() {
        struct Counting(Arc<Mutex<Vec<usize>>>);
        impl VoiceEmbedder for Counting {
            fn embed(&mut self, audio: &[f32]) -> Option<Vec<f32>> {
                self.0.lock().unwrap().push(audio.len());
                Some(vec![1.0, 0.0, 0.0])
            }
        }
        let asked = Arc::new(Mutex::new(Vec::new()));
        let mut l = VoiceLabeller::new(Box::new(Counting(asked.clone())));
        // Under 0.8 s: nothing. Up to 2.25 s: the whole utterance only.
        l.label(&utterance(ANA, 700), 0);
        l.label(&utterance(ANA, 1000), 0);
        l.label(&utterance(ANA, 2000), 0);
        assert_eq!(*asked.lock().unwrap(), [16_000, 32_000]);
        // Six seconds: the whole of it and seven windows of a second and a half.
        asked.lock().unwrap().clear();
        l.label(&utterance(ANA, 6000), 0);
        assert_eq!(*asked.lock().unwrap(), [vec![96_000], vec![24_000; 7]].concat());
        assert_eq!(
            l.heard.iter().map(|h| (h.duration_ms, h.fingerprint.is_some(), h.windows.len())).collect::<Vec<_>>(),
            [(700, false, 0), (1000, true, 0), (2000, true, 0), (6000, true, 7)]
        );
        // One answer per utterance, in order.
        let relabelling = l.second_pass().unwrap();
        assert_eq!(relabelling.spans.len(), 4);
        assert_eq!(relabelling.voices.len(), 1);
    }

    #[test]
    fn unreadable_audio_inherits_too() {
        let mut l = labeller();
        assert_eq!(l.label(&utterance(UNREADABLE, 3000), 0), None);
        assert_eq!(l.label(&utterance(ANA, 3000), 0).as_deref(), Some("Speaker 1"));
        assert_eq!(l.label(&utterance(UNREADABLE, 3000), 0).as_deref(), Some("Speaker 1"));
        // A silent fingerprint (all zeros) can't be compared either.
        assert_eq!(l.label(&utterance([0.0; 3], 3000), 0).as_deref(), Some("Speaker 1"));
        assert_eq!(l.voices().len(), 1);
    }

    #[test]
    fn threshold_decides_between_joining_and_splitting() {
        let near_ana = [1.0, 0.8, 0.0]; // cosine with ANA is about 0.84
        let mut strict = VoiceLabeller::with_threshold(Box::new(FirstSamples), 0.9);
        strict.label(&utterance(ANA, 6000), 0);
        assert_eq!(strict.label(&utterance(near_ana, 6000), 0).as_deref(), Some("Speaker 2"));
        let mut loose = VoiceLabeller::with_threshold(Box::new(FirstSamples), 0.8);
        loose.label(&utterance(ANA, 6000), 0);
        assert_eq!(loose.label(&utterance(near_ana, 6000), 0).as_deref(), Some("Speaker 1"));
    }

    #[test]
    fn stops_inventing_speakers_at_the_cap() {
        struct OneHot;
        impl VoiceEmbedder for OneHot {
            fn embed(&mut self, audio: &[f32]) -> Option<Vec<f32>> {
                let mut v = vec![0.0; MAX_SPEAKERS + 5];
                v[audio[0] as usize] = 1.0;
                Some(v)
            }
        }
        let mut l = VoiceLabeller::new(Box::new(OneHot));
        for i in 0..MAX_SPEAKERS + 5 {
            l.label(&utterance([i as f32, 0.0, 0.0], 6000), 0);
        }
        assert_eq!(l.voices().len(), MAX_SPEAKERS);
    }

    #[test]
    fn diagnostics_record_scores_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Diagnostics");
        std::fs::create_dir_all(&folder).unwrap();
        // Left over from earlier meetings: only the newest few survive.
        for id in 0..15 {
            std::fs::write(diagnostics_file(&folder, id), "old").unwrap();
        }
        std::fs::write(folder.join("unrelated.txt"), "keep me").unwrap();

        let file = diagnostics_file(&folder, 42);
        let mut l = labeller().with_diagnostics(&file);
        l.label(&utterance(BEN, 600), 100);
        l.label(&utterance(ANA, 3000), 1_800);
        l.label(&utterance(BEN, 5000), 6_000);
        l.label(&utterance(ANA_AGAIN, 2500), 9_500);
        // Written as it goes, so a crash mid-meeting still leaves the turns.
        let so_far = std::fs::read_to_string(&file).unwrap();
        assert!(so_far.contains("0\t100\t600\tshort\tothers\t\n"));
        assert!(so_far.contains("1\t1800\t3000\tnew\tSpeaker 1\t\n"));
        assert!(so_far.contains("2\t6000\t5000\tnew\tSpeaker 2\t0.10\n"));
        assert!(so_far.contains("3\t9500\t2500\tjoined\tSpeaker 1\t0.97 0.02\n"), "{so_far}");
        assert!(!so_far.contains("# voices"));

        l.finish();
        let done = std::fs::read_to_string(&file).unwrap();
        assert!(done.contains("Speaker 1\t2\t1.00 0.06\nSpeaker 2\t1\t0.06 1.00\n"), "{done}");
        // Turn 0 was never fingerprinted, so it isn't compared.
        assert!(done.contains("1\t1.00 0.10 0.97\n2\t0.10 1.00 0.02\n3\t0.97 0.02 1.00\n"), "{done}");

        let left = std::fs::read_dir(&folder).unwrap().count();
        assert_eq!(left, DIAGNOSTICS_KEPT + 1, "ten diagnostics files and the unrelated one");
        assert!(folder.join("unrelated.txt").exists());
    }

    #[test]
    fn diagnostics_record_every_utterances_counts() {
        use crate::echo::{Decision, Verdict};
        let dir = tempfile::tempdir().unwrap();
        let file = diagnostics_file(dir.path(), 7);
        let mut l = labeller().with_diagnostics(&file);
        l.label(&utterance(ANA, 3000), 1_800);
        let mic = UtteranceCounts {
            source: "mic",
            started_ms: 6_447_780,
            duration_ms: 3_560,
            frames: 178,
            sound_frames: 120,
            voice_frames: 150,
            room: 0.0012,
            loudest: 0.081,
            echo: Some(Verdict {
                decision: Decision::Keep,
                echo_share: 0.31,
                correlation: 0.22,
                lag_ms: 140,
                own_ms: 2100,
                gain_db: -14.0,
            }),
            far_ms: 780,
            raw_words: 16,
            words: 16,
            repeated_tail: 0,
            repeat_at_ms: None,
            outcome: "stored",
        };
        let far = UtteranceCounts {
            source: "far",
            started_ms: 1_800,
            duration_ms: 3_000,
            outcome: "stored",
            words: 4,
            raw_words: 5,
            ..Default::default()
        };
        l.utterances(&[far, mic]);
        l.finish();
        let done = std::fs::read_to_string(&file).unwrap();
        assert!(done.contains("# utterances on both sides"), "{done}");
        assert!(done.contains("far\t1800\t3000\t0\t0\t0\t0.0000\t0.0000\t-\t-\t-\t-\t-\t-\t0\t5\t4\t0\t-\tstored\n"), "{done}");
        assert!(
            done.contains(
                "mic\t6447780\t3560\t178\t120\t150\t0.0012\t0.0810\tkeep\t0.31\t0.22\t140\t2100\t-14.0\t780\t16\t16\t0\t-\tstored\n"
            ),
            "{done}"
        );
        // Written before the voices, which close the file.
        assert!(done.find("# utterances on both sides") < done.find("# voices"), "{done}");
    }

    #[test]
    fn no_labeller_without_a_model() {
        assert!(voice_labeller(None, None, None).is_none());
        assert!(voice_labeller(Some(Path::new("/nonexistent/speaker.onnx")), None, None).is_none());
        // A stub of a file (an interrupted download) doesn't count as a model.
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("speaker.onnx");
        std::fs::write(&stub, b"not a model").unwrap();
        assert!(voice_labeller(Some(&stub), None, None).is_none());
        assert!(voice_labeller(Some(dir.path()), None, None).is_none());
    }

    /// Not run by default: needs the model and some clips. Prints how real
    /// voices score against each other and how the labeller groups them, for
    /// choosing SPEAKER_MATCH_THRESHOLD.
    ///
    ///   FNSPEAK_SPEAKER_MODEL=/path/to/model.onnx FNSPEAK_SPEAKER_CLIPS=/folder/of/wavs \
    ///     cargo test -p fnspeak-core --features parakeet real_clips -- --ignored --nocapture
    ///
    /// Clips are 16 kHz mono 16-bit WAVs named `<speaker>-<anything>.wav`.
    /// FNSPEAK_SPEAKER_CLIP_MS cuts them into pieces of that length first,
    /// to see how short turns score.
    #[cfg(feature = "parakeet")]
    #[test]
    #[ignore]
    fn real_clips_group_by_speaker() {
        let (Ok(model), Ok(clips)) = (std::env::var("FNSPEAK_SPEAKER_MODEL"), std::env::var("FNSPEAK_SPEAKER_CLIPS")) else {
            panic!("set FNSPEAK_SPEAKER_MODEL and FNSPEAK_SPEAKER_CLIPS");
        };
        let piece_ms: Option<usize> = std::env::var("FNSPEAK_SPEAKER_CLIP_MS").ok().and_then(|v| v.parse().ok());
        let mut files: Vec<_> =
            std::fs::read_dir(&clips).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
        files.sort();

        // (speaker, clip name, audio)
        let mut turns: Vec<(String, String, Vec<f32>)> = Vec::new();
        for file in &files {
            let name = file.file_stem().unwrap().to_string_lossy().into_owned();
            let who = name.split('-').next().unwrap().to_string();
            let audio = read_wav(file);
            match piece_ms {
                Some(ms) => {
                    let len = ms * SAMPLE_RATE as usize / 1000;
                    for (i, piece) in audio.chunks(len).filter(|c| c.len() == len).enumerate() {
                        turns.push((who.clone(), format!("{name}#{i}"), piece.to_vec()));
                    }
                }
                None => turns.push((who, name, audio)),
            }
        }
        assert!(!turns.is_empty(), "no clips in {clips}");

        let mut embedder = SherpaEmbedder::new(&model);
        let started = std::time::Instant::now();
        let embeddings: Vec<Vec<f32>> = turns.iter().map(|t| embedder.embed(&t.2).and_then(normalized).expect("embedding")).collect();
        let seconds: f32 = turns.iter().map(|t| t.2.len() as f32 / SAMPLE_RATE as f32).sum();
        println!(
            "{} turns, {seconds:.0} s of audio, fingerprinted in {:?} (model load included), {} dims",
            turns.len(),
            started.elapsed(),
            embeddings[0].len()
        );

        let (mut same, mut different) = (Vec::new(), Vec::new());
        for i in 0..turns.len() {
            for j in i + 1..turns.len() {
                let score = cosine(&embeddings[i], &embeddings[j]);
                if turns[i].0 == turns[j].0 {
                    same.push(score)
                } else {
                    different.push(score)
                }
            }
        }
        let range = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            if v.is_empty() {
                "none".to_string()
            } else {
                format!("min {:.2}  median {:.2}  max {:.2}  (n={})", v[0], v[v.len() / 2], v[v.len() - 1], v.len())
            }
        };
        println!("same speaker:      {}", range(&mut same));
        println!("different speaker: {}", range(&mut different));
        println!(
            "below threshold {SPEAKER_MATCH_THRESHOLD} among same: {}, at or above among different: {}",
            same.iter().filter(|s| **s < SPEAKER_MATCH_THRESHOLD).count(),
            different.iter().filter(|s| **s >= SPEAKER_MATCH_THRESHOLD).count()
        );

        // Take turns round-robin across speakers, the way a conversation goes.
        let mut by_speaker: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
        for (i, t) in turns.iter().enumerate() {
            by_speaker.entry(&t.0).or_default().push(i);
        }
        let longest = by_speaker.values().map(Vec::len).max().unwrap();
        let order: Vec<usize> = (0..longest).flat_map(|n| by_speaker.values().filter_map(move |v| v.get(n).copied())).collect();

        let mut labeller =
            voice_labeller(Some(Path::new(&model)), std::env::var("FNSPEAK_SPEAKER_DIAGNOSTICS").ok().map(PathBuf::from), None)
                .expect("the model file should be accepted");
        let mut seen: std::collections::BTreeMap<&str, std::collections::BTreeMap<String, usize>> = Default::default();
        for i in order {
            let label = labeller.label(&turns[i].2, 0).unwrap_or_else(|| "others".into());
            *seen.entry(&turns[i].0).or_default().entry(label).or_default() += 1;
        }
        for (who, labels) in &seen {
            println!("{who:>12}: {labels:?}");
        }
        labeller.finish();
        println!("{} voices found for {} speakers", labeller.voices().len(), by_speaker.len());
        if piece_ms.is_none() {
            assert_eq!(labeller.voices().len(), by_speaker.len());
        }
    }

    #[cfg(feature = "parakeet")]
    fn read_wav(path: &Path) -> Vec<f32> {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..4], b"RIFF", "{} is not a WAV", path.display());
        let mut at = 12;
        while at + 8 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
            if &bytes[at..at + 4] == b"fmt " {
                let (channels, rate, bits) = (
                    u16::from_le_bytes([body[2], body[3]]),
                    u32::from_le_bytes(body[4..8].try_into().unwrap()),
                    u16::from_le_bytes([body[14], body[15]]),
                );
                assert_eq!((channels, rate, bits), (1, SAMPLE_RATE, 16), "{} must be 16 kHz mono 16-bit", path.display());
            }
            if &bytes[at..at + 4] == b"data" {
                return body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            }
            at += 8 + len + len % 2;
        }
        panic!("no audio in {}", path.display());
    }
}
