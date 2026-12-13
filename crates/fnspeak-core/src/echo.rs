// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Far-side audio heard by the microphone.
//!
//! When a call plays out loud, the mic picks the other side up again and it
//! would land in the transcript as the user. The Mac's own echo cancelling
//! only runs when it thinks the sound goes to speakers, so this doesn't
//! depend on that: each mic utterance is compared with what the computer
//! played at the same moment.
//!
//! Both streams are turned into band energies, 10 ms at a time. For a mic
//! utterance the far side's energies are slid against the mic's from 100 ms
//! early to 800 ms late and the best-matching lag is kept. The room and the
//! audio hardware add up to about 150 ms; the rest is the app's stream
//! clocks, which top a silent far-side stream up to a quarter second short
//! and only fill gaps over half a second, so after a quiet spell the far
//! side can sit up to half a second further behind than before. At that lag each band gets a gain,
//! the far side times that gain is what the room would have handed back,
//! and whatever the mic heard on top of it is the user's own. An utterance
//! goes only when nearly all its energy is explained that way and there's
//! less of the user's own voice in it than the meeting's voice detection
//! would ever take for speech. When the user also talks, their voice stands
//! well above the echo in the frames they speak, so talking over the far
//! side survives; echo before or after the user's own words, or around a
//! quick "yeah", is cut off rather than the whole utterance going. Under a
//! second and a half, a mic utterance is only dropped once longer, clear
//! echoes have settled the meeting's lag. Comparing energies per band, not
//! waveforms, is what lets it cope with a small speaker's thin sound, the
//! room's reflections and the level drop on the way to the mic.
//!
//! The thresholds were set on AMI meetings with speaker bleed simulated
//! into one person's mic (`fnspeak-echo` in the bench crate).
//!
//! [`text_is_echo`] is the backup on words: a mic line that mostly repeats
//! what the far side was saying at that moment.

use std::collections::VecDeque;
use std::ops::Range;

/// Samples per analysis frame: 10 ms at 16 kHz.
pub const FRAME: usize = 160;
const WINDOW: usize = 320;
const FFT: usize = 512;
const BANDS: usize = 12;
/// How far the far side may be from the mic: 100 ms early to 800 ms late.
const MIN_LAG: i32 = -10;
const MAX_LAG: i32 = 80;
/// Long utterances carry enough to find their own lag and are tried at
/// every lag. Short ones are only tried this close to the lags of the last
/// few clear echoes ([`LAG_CANDIDATES`]), and a clear echo at a new lag
/// becomes a candidate straight away, so when the far side's stream slips,
/// one long echo is enough to follow it.
const LAG_SLACK: i32 = 5;
const LAG_CANDIDATES: usize = 3;
/// Clear echoes needed before the meeting's lag is trusted.
const LAG_VOTES: usize = 3;
/// Only utterances this long (2 s) vote on the meeting's lag.
const LAG_VOTE_MIN_FRAMES: usize = 200;
/// Shorter utterances (1.5 s) can line up with the far side by chance at
/// one of the many lags tried, so they're only dropped once the meeting's
/// lag is known, and then only near it. Over headphones there's no echo
/// to learn a lag from, and a quick "yeah" said over the far side is safe.
const SHORT_FRAMES: usize = 150;
/// Frames of each stream kept: the longest utterance plus room for the
/// noise estimate and the lag.
const HISTORY: usize = 4_000;
/// How quickly the room's reflections are taken to die away, per frame, in
/// energy: about 1 dB per 10 ms, so a 60 dB decay takes 600 ms. Erring
/// slow keeps a reverberant room's tail from passing for the user's voice;
/// the user, close to the mic, is far louder than the tail anyway.
const REVERB_DECAY: f32 = 0.8;
/// Frames before an utterance looked at for the background noise level.
const NOISE_LOOKBACK: usize = 300;
/// A band counts as carrying far-side sound when it's within 13 dB of that
/// band's loudest moment in the utterance.
const ACTIVE_SHARE: f32 = 0.05;
/// The band gain is this quantile of mic-over-far ratios. Low, so frames
/// where the user talks over the far side (high ratios) don't inflate it.
const GAIN_QUANTILE: f32 = 0.3;
/// Lining up is judged only on frames where the far side is sounding
/// (within 30 dB of its loudest), and needs half a second of them.
const LINE_UP_SHARE: f32 = 1e-3;
const LINE_UP_MIN_FRAMES: usize = 50;
/// A frame is the user's own when what's left after the echo is this many
/// times the echo plus noise (8 dB).
const OWN_RATIO: f32 = 6.0;
/// ...and at least this loud (energy, about -60 dBFS).
const OWN_FLOOR: f32 = 1e-6;
/// Runs of own frames shorter than this are clicks, not talk.
const OWN_MIN_RUN: usize = 3;
/// Echo stretches at either end of a kept utterance shorter than this
/// aren't worth cutting off.
const TRIM_MIN_FRAMES: usize = 150;
/// Speech kept either side of the user's own voice when trimming.
const TRIM_PAD_FRAMES: usize = 30;
/// In an utterance that's otherwise echo, this much of the user's voice in
/// one go (100 ms, gaps between syllables of up to [`RUN_GAP`] frames
/// allowed) is a quick "yeah" worth keeping: the utterance is cut down to
/// it rather than dropped.
const TRIM_KEEP_RUN: usize = 10;
const RUN_GAP: usize = 10;

/// Decision thresholds. The defaults are what the app uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EchoConfig {
    /// Share of the mic's speech energy the far side must explain.
    pub echo_share: f32,
    /// How well the mic's loudness must follow the far side's at the best lag.
    pub min_correlation: f32,
    /// Less of the user's own voice than this, and the utterance can go.
    /// Just under the shortest speech the voice detection takes (250 ms).
    pub own_speech_ms: u32,
}

impl Default for EchoConfig {
    fn default() -> Self {
        EchoConfig { echo_share: 0.75, min_correlation: 0.5, own_speech_ms: 240 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Keep,
    /// All far side: don't transcribe it.
    Drop,
    /// Far side at one or both ends of the user's own speech: transcribe
    /// only these samples (stream offsets, end exclusive).
    Trim(u64, u64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub decision: Decision,
    /// Share of the mic's speech energy the far side explains.
    pub echo_share: f32,
    /// How well the mic's loudness followed the far side's, -1 to 1.
    pub correlation: f32,
    /// How late the far side reached the mic.
    pub lag_ms: i32,
    /// How much of the utterance is the user's own voice.
    pub own_ms: u32,
    /// How much louder (or, below zero, quieter) the far side is in the
    /// mic than in what the computer played, in dB.
    pub gain_db: f32,
}

type Bands = [f32; BANDS];

/// Band energies of one stream, a frame at a time, for the last
/// [`HISTORY`] frames.
struct Track {
    pending: Vec<f32>,
    frames: VecDeque<Bands>,
    /// Index of `frames[0]`.
    first: u64,
}

impl Track {
    fn new() -> Self {
        Track { pending: Vec::new(), frames: VecDeque::new(), first: 0 }
    }

    /// Frames computed so far. Frame `k` covers samples from `k * FRAME`.
    fn end(&self) -> u64 {
        self.first + self.frames.len() as u64
    }

    fn get(&self, k: i64) -> Bands {
        if k < self.first as i64 {
            return [0.0; BANDS];
        }
        self.frames.get((k - self.first as i64) as usize).copied().unwrap_or([0.0; BANDS])
    }

    fn push(&mut self, samples: &[f32], fft: &Spectrum) {
        self.pending.extend_from_slice(samples);
        let mut at = 0;
        while self.pending.len() - at >= WINDOW {
            self.frames.push_back(fft.bands(&self.pending[at..at + WINDOW]));
            at += FRAME;
        }
        self.pending.drain(..at);
        while self.frames.len() > HISTORY {
            self.frames.pop_front();
            self.first += 1;
        }
    }
}

/// A windowed power spectrum, summed into bands.
struct Spectrum {
    window: Vec<f32>,
    /// Scales band sums so they add up to the frame's mean power.
    scale: f32,
    twiddles: Vec<(f32, f32)>,
    /// FFT bins `band_bins[b]..band_bins[b + 1]` make band `b`.
    band_bins: [usize; BANDS + 1],
}

impl Spectrum {
    fn new() -> Self {
        use std::f32::consts::PI;
        let window: Vec<f32> = (0..WINDOW).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / WINDOW as f32).cos()).collect();
        let power: f32 = window.iter().map(|w| w * w).sum();
        let twiddles = (0..FFT / 2).map(|k| (-2.0 * PI * k as f32 / FFT as f32).sin_cos()).map(|(s, c)| (c, s)).collect();
        // Log-spaced from 125 Hz to 7 kHz.
        let mut band_bins = [0usize; BANDS + 1];
        let hz_per_bin = 16_000.0 / FFT as f32;
        for (b, bin) in band_bins.iter_mut().enumerate() {
            let hz = 125.0 * (7000.0f32 / 125.0).powf(b as f32 / BANDS as f32);
            *bin = (hz / hz_per_bin).round() as usize;
        }
        Spectrum { window, scale: 2.0 / (FFT as f32 * power), twiddles, band_bins }
    }

    fn bands(&self, samples: &[f32]) -> Bands {
        let mut re = vec![0.0f32; FFT];
        let mut im = vec![0.0f32; FFT];
        for (i, (s, w)) in samples.iter().zip(&self.window).enumerate() {
            re[i] = s * w;
        }
        self.fft(&mut re, &mut im);
        let mut out = [0.0; BANDS];
        for (b, o) in out.iter_mut().enumerate() {
            let bins = self.band_bins[b]..self.band_bins[b + 1];
            *o = bins.map(|k| re[k] * re[k] + im[k] * im[k]).sum::<f32>() * self.scale;
        }
        out
    }

    /// In-place radix-2 FFT.
    fn fft(&self, re: &mut [f32], im: &mut [f32]) {
        let n = re.len();
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (c, s) = self.twiddles[k * step];
                    let (a, b) = (start + k, start + k + len / 2);
                    let (xr, xi) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    re[b] = re[a] - xr;
                    im[b] = im[a] - xi;
                    re[a] += xr;
                    im[a] += xi;
                }
            }
            len <<= 1;
        }
    }
}

/// Watches both of a meeting's streams and says which mic utterances are
/// the far side heard again. Feed each stream continuously from the start,
/// like [`crate::meeting::MeetingSession`].
pub struct EchoCheck {
    config: EchoConfig,
    spectrum: Spectrum,
    mic: Track,
    system: Track,
    /// Lags of clear echoes so far, in frames, most recent last.
    lags: VecDeque<i32>,
}

impl Default for EchoCheck {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCheck {
    pub fn new() -> Self {
        Self::with_config(EchoConfig::default())
    }

    pub fn with_config(config: EchoConfig) -> Self {
        EchoCheck { config, spectrum: Spectrum::new(), mic: Track::new(), system: Track::new(), lags: VecDeque::new() }
    }

    pub fn push_mic(&mut self, samples: &[f32]) {
        self.mic.push(samples, &self.spectrum);
    }

    pub fn push_system(&mut self, samples: &[f32]) {
        self.system.push(samples, &self.spectrum);
    }

    /// Stream offset up to which the far side has been analysed.
    pub fn system_heard(&self) -> u64 {
        self.system.end() * FRAME as u64
    }

    /// Has enough of the far side arrived to judge mic audio ending at this
    /// stream offset? That's a little past it, since the far side can be
    /// slightly early.
    pub fn ready(&self, end: u64) -> bool {
        self.system_heard() >= end + (-MIN_LAG) as u64 * FRAME as u64 + WINDOW as u64
    }

    /// The far side's delay to the mic in this meeting, as the latest clear
    /// echo showed it, once a few have.
    pub fn lag_ms(&self) -> Option<i32> {
        (self.lags.len() >= LAG_VOTES).then(|| self.lags.back().copied().unwrap_or(0) * (FRAME as i32 * 1000 / 16_000))
    }

    /// Is the mic audio at these stream offsets the far side heard again?
    pub fn assess(&mut self, span: Range<u64>) -> Verdict {
        let k0 = (span.start / FRAME as u64) as i64;
        let k1 = (span.end.div_ceil(FRAME as u64) as i64).max(k0 + 1);
        let n = (k1 - k0) as usize;
        let keep = |correlation: f32, lag: i32| Verdict {
            decision: Decision::Keep,
            echo_share: 0.0,
            correlation,
            lag_ms: lag * 10,
            own_ms: 0,
            gain_db: 0.0,
        };

        let mic: Vec<Bands> = (k0..k1).map(|k| self.mic.get(k)).collect();
        let mic_noise = noise_floor(&self.mic, k0 - NOISE_LOOKBACK as i64, k1);
        let sys_noise = noise_floor(&self.system, k0 - NOISE_LOOKBACK as i64 - MAX_LAG as i64, k1);

        // The far side, less its own noise, with the room's tail added:
        // index i is frame k0 - lead + i.
        let lead = MAX_LAG as i64 + 40;
        let from = k0 - lead;
        let to = k1 - MIN_LAG as i64;
        let mut far: Vec<Bands> = Vec::with_capacity((to - from) as usize);
        let mut tail = [0.0f32; BANDS];
        for k in from..to {
            let raw = self.system.get(k);
            for b in 0..BANDS {
                tail[b] = (raw[b] - sys_noise[b]).max(0.0).max(tail[b] * REVERB_DECAY);
            }
            far.push(tail);
        }
        let far_at = |t: usize, lag: i32| -> &Bands { &far[(t as i64 + lead - lag as i64) as usize] };

        // Loudness, every band weighted alike, for lining the two up.
        let loudness = |b: &Bands| b.iter().map(|e| (e + 1e-9).ln()).sum::<f32>() / BANDS as f32;
        let mic_loud: Vec<f32> = mic.iter().map(loudness).collect();
        let far_loud: Vec<f32> = far.iter().map(loudness).collect();
        let far_total: Vec<f32> = far.iter().map(|b| b.iter().sum()).collect();
        let line_up = |lo: i32, hi: i32| {
            let mut best = (f32::MIN, 0);
            let (mut a, mut b) = (Vec::with_capacity(n), Vec::with_capacity(n));
            for lag in lo..=hi {
                let start = (lead - lag as i64) as usize;
                let window = &far_total[start..start + n];
                let peak = window.iter().copied().fold(0.0f32, f32::max);
                a.clear();
                b.clear();
                for t in (0..n).filter(|&t| peak > 0.0 && window[t] > peak * LINE_UP_SHARE) {
                    a.push(mic_loud[t]);
                    b.push(far_loud[start + t]);
                }
                let r = if a.len() >= LINE_UP_MIN_FRAMES { pearson(&a, &b) } else { 0.0 };
                if r > best.0 {
                    best = (r, lag);
                }
            }
            best
        };
        let lag_known = self.lags.len() >= LAG_VOTES;
        let (mut correlation, mut lag) = (f32::MIN, 0);
        if lag_known && n < SHORT_FRAMES {
            let mut tried: Vec<i32> = Vec::with_capacity(LAG_CANDIDATES);
            for &l in self.lags.iter().rev() {
                if tried.len() == LAG_CANDIDATES {
                    break;
                }
                if tried.contains(&l) {
                    continue;
                }
                tried.push(l);
                let found = line_up((l - LAG_SLACK).max(MIN_LAG), (l + LAG_SLACK).min(MAX_LAG));
                if found.0 > correlation {
                    (correlation, lag) = found;
                }
            }
        }
        if !lag_known || n >= SHORT_FRAMES {
            (correlation, lag) = line_up(MIN_LAG, MAX_LAG);
        }
        if !correlation.is_finite() || correlation < self.config.min_correlation {
            return keep(correlation.max(-1.0), lag);
        }

        // Per band, how much quieter the far side is by the time it's heard.
        let mut gain = [0.0f32; BANDS];
        for (b, g) in gain.iter_mut().enumerate() {
            let peak = (0..n).map(|t| far_at(t, lag)[b]).fold(0.0f32, f32::max);
            if peak <= 0.0 {
                continue;
            }
            let mut ratios: Vec<f32> = (0..n)
                .filter(|&t| far_at(t, lag)[b] > peak * ACTIVE_SHARE)
                .map(|t| (mic[t][b] - mic_noise[b]).max(0.0) / far_at(t, lag)[b])
                .collect();
            if ratios.len() >= 5 {
                ratios.sort_by(f32::total_cmp);
                *g = ratios[((ratios.len() - 1) as f32 * GAIN_QUANTILE) as usize];
            }
        }

        // Frame by frame: what the echo accounts for, and what's left over.
        let mut speech = vec![0.0f32; n];
        let mut left = vec![0.0f32; n];
        let mut own = vec![false; n];
        let noise: f32 = mic_noise.iter().sum();
        let (mut echo_total, mut far_total_at_lag) = (0.0f32, 0.0f32);
        for t in 0..n {
            let mut echo = 0.0;
            for b in 0..BANDS {
                let s = (mic[t][b] - mic_noise[b]).max(0.0);
                let e = gain[b] * far_at(t, lag)[b];
                speech[t] += s;
                echo += e;
                left[t] += (s - e).max(0.0);
            }
            echo_total += echo;
            far_total_at_lag += far_at(t, lag).iter().sum::<f32>();
            own[t] = left[t] > OWN_RATIO * (echo + noise) && left[t] > OWN_FLOOR;
        }
        // Lone frames are clicks and breaths, not the user talking.
        let mut t = 0;
        while t < n {
            let run = own[t..].iter().take_while(|o| **o).count();
            if run > 0 && run < OWN_MIN_RUN {
                own[t..t + run].fill(false);
            }
            t += run.max(1);
        }
        // The echo's share of a stretch: all its speech energy but what's
        // left over in the user's own frames.
        let share = |r: Range<usize>| {
            let total: f32 = speech[r.clone()].iter().sum();
            let mine: f32 = r.filter(|&t| own[t]).map(|t| left[t]).sum();
            if total > 0.0 {
                1.0 - mine / total
            } else {
                0.0
            }
        };
        let echo_share = share(0..n);
        let own_frames = own.iter().filter(|o| **o).count();
        let own_ms = (own_frames * 10) as u32;
        let gain_db = 10.0 * (echo_total.max(1e-12) / far_total_at_lag.max(1e-12)).log10();
        let mut verdict = Verdict { decision: Decision::Keep, echo_share, correlation, lag_ms: lag * 10, own_ms, gain_db };

        let longest_run = longest_run(&own);
        let mostly_echo = echo_share >= self.config.echo_share && own_ms < self.config.own_speech_ms;
        if mostly_echo && n < SHORT_FRAMES && !lag_known {
            // Too short to trust a lag of its own: see the note on SHORT_FRAMES.
        } else if mostly_echo && longest_run < TRIM_KEEP_RUN {
            verdict.decision = Decision::Drop;
            if correlation >= 0.7 && echo_share >= 0.85 && n >= LAG_VOTE_MIN_FRAMES {
                self.lags.push_back(lag);
                if self.lags.len() > 15 {
                    self.lags.pop_front();
                }
            }
        } else if own_frames > 0 {
            // The user's own speech with the far side before or after it.
            let first = own.iter().position(|o| *o).unwrap_or(0);
            let last = own.iter().rposition(|o| *o).unwrap_or(n - 1);
            let head = first.saturating_sub(TRIM_PAD_FRAMES);
            let tail = (last + 1 + TRIM_PAD_FRAMES).min(n);
            // Around a quick reply in a sea of echo, cut whatever echo there is.
            let min_cut = if mostly_echo { 1 } else { TRIM_MIN_FRAMES };
            let cut_head = head >= min_cut && share(0..head) >= self.config.echo_share;
            let cut_tail = n - tail >= min_cut && share(tail..n) >= self.config.echo_share;
            if cut_head || cut_tail {
                let from = if cut_head { (k0 as u64 + head as u64) * FRAME as u64 } else { span.start };
                let to = if cut_tail { (k0 as u64 + tail as u64) * FRAME as u64 } else { span.end };
                verdict.decision = Decision::Trim(from.max(span.start), to.min(span.end));
            }
        }
        verdict
    }
}

/// The most own frames in one stretch of them, gaps of up to
/// [`RUN_GAP`] frames allowed: a word masked here and there by the echo
/// still counts as one go.
fn longest_run(own: &[bool]) -> usize {
    let (mut best, mut count, mut gap) = (0, 0, usize::MAX);
    for &o in own {
        if o {
            count = if gap <= RUN_GAP { count + 1 } else { 1 };
            gap = 0;
            best = best.max(count);
        } else {
            gap = gap.saturating_add(1);
        }
    }
    best
}

/// Each band's background level near these frames: a low percentile, since
/// even steady speech dips to the floor between words.
fn noise_floor(track: &Track, from: i64, to: i64) -> Bands {
    let from = from.max(track.first as i64);
    let to = to.min(track.end() as i64);
    let mut out = [0.0; BANDS];
    if to - from < 10 {
        return out;
    }
    let mut column: Vec<f32> = Vec::with_capacity((to - from) as usize);
    for (b, o) in out.iter_mut().enumerate() {
        column.clear();
        column.extend((from..to).map(|k| track.get(k)[b]));
        column.sort_by(f32::total_cmp);
        *o = column[column.len() / 10];
    }
    out
}

fn pearson(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len() as f32;
    let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (dx, dy) = (x - ma, y - mb);
        ab += dx * dy;
        aa += dx * dx;
        bb += dy * dy;
    }
    if aa <= 1e-9 || bb <= 1e-9 {
        return 0.0;
    }
    ab / (aa * bb).sqrt()
}

/// Mic lines shorter than this many content words are never called echo
/// from their words: "yeah, Tuesday" repeats the far side and is real.
pub const ECHO_TEXT_MIN_WORDS: usize = 4;
/// Share of a mic line's content words that must appear in what the far
/// side said at the time.
pub const ECHO_TEXT_SHARE: f32 = 0.8;

/// Words that say little about who's talking.
const COMMON: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "so", "if", "then", "to", "of", "in", "on", "at", "for", "with", "by", "from", "as", "is", "are",
    "was", "were", "be", "been", "it", "its", "it's", "this", "that", "these", "those", "i", "i'm", "you", "we", "they", "he", "she", "me",
    "my", "our", "your", "um", "uh", "uhm", "er", "ah", "oh", "hmm", "mm", "yeah", "yes", "no", "ok", "okay", "right", "like", "just",
    "do", "don't", "not", "can", "will", "would", "there", "what", "have", "has", "had", "think", "know", "well",
];

fn content_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('\u{2019}', "'"))
        .filter(|w| !w.is_empty() && !COMMON.contains(&w.as_str()))
        .collect()
}

/// Far-side lines this close in time to a mic line are compared with it.
pub const ECHO_TEXT_WINDOW_MS: i64 = 1500;
/// ...and the far side must have been talking for at least this share of
/// the mic line. Echo arrives while the far side talks, or just after;
/// someone reading a line back does it after the far side stops, and a far
/// side repeating the user does it after the user. So each far line is
/// stretched a little earlier (the streams' clocks) and more later (lag).
const ECHO_TEXT_COVER: f32 = 0.5;
const ECHO_TEXT_EARLY_MS: i64 = 300;
const ECHO_TEXT_LATE_MS: i64 = 1000;

/// Is this mic line (its times and words) the far side heard again, going
/// by words? `far` is the far side's lines: (started_ms, ended_ms, text).
pub fn repeats_far_side(started_ms: i64, ended_ms: i64, text: &str, far: &[(i64, i64, &str)]) -> bool {
    let near: Vec<&(i64, i64, &str)> =
        far.iter().filter(|f| f.0 <= ended_ms + ECHO_TEXT_WINDOW_MS && f.1 >= started_ms - ECHO_TEXT_WINDOW_MS).collect();
    let length = (ended_ms - started_ms).max(1);
    // How much of the mic line the far side was talking over, stretched intervals merged.
    let mut spans: Vec<(i64, i64)> = near
        .iter()
        .map(|f| ((f.0 - ECHO_TEXT_EARLY_MS).max(started_ms), (f.1 + ECHO_TEXT_LATE_MS).min(ended_ms)))
        .filter(|s| s.1 > s.0)
        .collect();
    spans.sort_unstable();
    let (mut covered, mut reach) = (0, started_ms);
    for (from, to) in spans {
        let from = from.max(reach);
        if to > from {
            covered += to - from;
            reach = to;
        }
    }
    if (covered as f32) < ECHO_TEXT_COVER * length as f32 {
        return false;
    }
    let lines: Vec<&str> = near.iter().map(|f| f.2).collect();
    text_is_echo(text, &lines) || near.iter().any(|f| same_line_at_once(started_ms, ended_ms, text, f))
}

/// A mic line this many words long or more that the far side said word
/// for word at the same moment is echo, even with too few content words
/// for [`text_is_echo`]: "I think that's right" on both sides at once is
/// the speakers heard again, not the user agreeing.
pub const ECHO_EXACT_MIN_WORDS: usize = 3;
/// "At once": the two lines start this close together, by their own times
/// (not stretched), and overlap for at least half the mic line. A read-back
/// comes after the far side, not on top of it.
const ECHO_EXACT_START_MS: i64 = 500;
/// The mic line must be nearly all of the far line, not a phrase out of it.
const ECHO_EXACT_SHARE: f32 = 0.8;

/// The far side's line `far` said the same words as this mic line, at the
/// same moment: the speakers heard by the microphone.
fn same_line_at_once(started_ms: i64, ended_ms: i64, me: &str, far: &(i64, i64, &str)) -> bool {
    let overlap = ended_ms.min(far.1) - started_ms.max(far.0);
    if (started_ms - far.0).abs() > ECHO_EXACT_START_MS || (overlap as f32) < 0.5 * (ended_ms - started_ms).max(1) as f32 {
        return false;
    }
    said_word_for_word(me, far.2)
}

/// Is every word of `me`, in order and back to back, in `far`, and is it
/// nearly all of `far`?
fn said_word_for_word(me: &str, far: &str) -> bool {
    fn words(text: &str) -> Vec<String> {
        text.split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('\u{2019}', "'"))
            .filter(|w| !w.is_empty())
            .collect()
    }
    let (mine, theirs) = (words(me), words(far));
    mine.len() >= ECHO_EXACT_MIN_WORDS
        && mine.len() as f32 >= ECHO_EXACT_SHARE * theirs.len() as f32
        && theirs.windows(mine.len()).any(|w| w == mine.as_slice())
}

/// Does this mic line mostly repeat what the far side was saying around
/// the same time? `far` is the far side's lines from then.
pub fn text_is_echo(me: &str, far: &[&str]) -> bool {
    let mine = content_words(me);
    if mine.len() < ECHO_TEXT_MIN_WORDS {
        return false;
    }
    let heard: std::collections::HashSet<String> = far.iter().flat_map(|l| content_words(l)).collect();
    let matched = mine.iter().filter(|w| heard.contains(*w)).count();
    matched as f32 >= ECHO_TEXT_SHARE * mine.len() as f32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tiny deterministic random source.
    pub struct Rng(u64);
    impl Rng {
        pub fn new(seed: u64) -> Self {
            Rng(seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407))
        }
        pub fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 40) as f32) / ((1u64 << 24) as f32)
        }
    }

    /// Speech-like sound: voiced syllables (a few harmonics over a gliding
    /// pitch, with some breath noise) of 80 to 300 ms, separated by gaps of
    /// 40 to 250 ms, at roughly `level` RMS.
    pub fn voice(ms: u32, pitch: f32, seed: u64, level: f32) -> Vec<f32> {
        let mut rng = Rng::new(seed);
        let n = (ms * 16) as usize;
        let mut out = vec![0.0f32; n];
        let mut i = 0usize;
        while i < n {
            let syl = ((80.0 + rng.next() * 220.0) * 16.0) as usize;
            let f0 = pitch * (0.85 + rng.next() * 0.3);
            let glide = (rng.next() - 0.5) * 0.3;
            let formant = 1.0 + (rng.next() * 4.0).floor();
            let mut phase = 0.0f32;
            for k in 0..syl.min(n - i) {
                let t = k as f32 / syl as f32;
                let env = (std::f32::consts::PI * t).sin().powf(0.7);
                let f = f0 * (1.0 + glide * t);
                phase += 2.0 * std::f32::consts::PI * f / 16_000.0;
                let mut s = 0.0;
                for h in 1..=8 {
                    let weight = 1.0 / (1.0 + (h as f32 - formant).abs());
                    s += weight * (phase * h as f32).sin();
                }
                s += (rng.next() - 0.5) * 0.3;
                out[i + k] = s * env * level * 0.6;
            }
            i += syl + ((40.0 + rng.next() * 210.0) * 16.0) as usize;
        }
        out
    }

    pub fn silence(ms: u32) -> Vec<f32> {
        vec![0.0; (ms * 16) as usize]
    }

    /// What a laptop mic hears from its speakers: `delay_ms` late, `gain_db`
    /// down, thin on bass, a little dull on top, with a room's reflections.
    pub fn speaker_to_mic(far: &[f32], delay_ms: u32, gain_db: f32) -> Vec<f32> {
        let gain = 10f32.powf(gain_db / 20.0);
        let delay = (delay_ms * 16) as usize;
        // Small speaker: one-pole high-pass around 300 Hz, low-pass around 5 kHz.
        let mut filtered = vec![0.0f32; far.len()];
        let (mut hp_prev_in, mut hp_prev_out, mut lp) = (0.0f32, 0.0f32, 0.0f32);
        for (i, &x) in far.iter().enumerate() {
            let hp = 0.89 * (hp_prev_out + x - hp_prev_in);
            hp_prev_in = x;
            hp_prev_out = hp;
            lp += 0.85 * (hp - lp);
            filtered[i] = lp;
        }
        // Reflections.
        let taps = [(0usize, 1.0f32), (370, 0.5), (590, 0.35), (850, 0.25), (1300, 0.15), (2100, 0.08)];
        let mut out = vec![0.0f32; far.len() + delay];
        for (i, &x) in filtered.iter().enumerate() {
            for &(at, g) in &taps {
                if let Some(o) = out.get_mut(i + delay + at) {
                    *o += x * g * gain;
                }
            }
        }
        out.truncate(far.len());
        out
    }

    pub fn noise(len: usize, level: f32, seed: u64) -> Vec<f32> {
        let mut rng = Rng::new(seed);
        (0..len).map(|_| (rng.next() - 0.5) * 2.0 * level).collect()
    }

    pub fn mix(parts: &[&[f32]]) -> Vec<f32> {
        let n = parts.iter().map(|p| p.len()).max().unwrap_or(0);
        let mut out = vec![0.0; n];
        for p in parts {
            for (o, x) in out.iter_mut().zip(p.iter()) {
                *o += x;
            }
        }
        out
    }

    fn check(mic: &[f32], system: &[f32], span_ms: Range<u32>) -> Verdict {
        let mut echo = EchoCheck::new();
        for (m, s) in mic.chunks(512).zip(system.chunks(512)) {
            echo.push_mic(m);
            echo.push_system(s);
        }
        echo.assess(span_ms.start as u64 * 16..span_ms.end as u64 * 16)
    }

    /// The far side talks for 4 s; the call is 6 s with quiet either side.
    fn far_talk() -> Vec<f32> {
        [silence(1000), voice(4000, 190.0, 7, 0.1), silence(1000)].concat()
    }

    #[test]
    fn far_side_played_out_loud_is_dropped() {
        let system = far_talk();
        let mic = mix(&[&speaker_to_mic(&system, 120, -20.0), &noise(system.len(), 0.0005, 1)]);
        let v = check(&mic, &system, 1000..5300);
        assert_eq!(v.decision, Decision::Drop, "{v:?}");
        assert!((100..=140).contains(&v.lag_ms), "{v:?}");
    }

    #[test]
    fn quiet_echo_with_a_long_delay_is_dropped() {
        let system = far_talk();
        let mic = mix(&[&speaker_to_mic(&system, 400, -32.0), &noise(system.len(), 0.0003, 2)]);
        let v = check(&mic, &system, 1300..5500);
        assert_eq!(v.decision, Decision::Drop, "{v:?}");
    }

    #[test]
    fn the_user_talking_with_no_far_side_is_kept() {
        let system = silence(6000);
        let mic = mix(&[&[silence(1000), voice(4000, 120.0, 3, 0.05), silence(1000)].concat(), &noise(96_000, 0.0005, 4)]);
        let v = check(&mic, &system, 900..5200);
        assert_eq!(v.decision, Decision::Keep, "{v:?}");
    }

    #[test]
    fn talking_over_the_far_side_is_kept() {
        let system = far_talk();
        let me = [silence(1200), voice(3500, 115.0, 11, 0.05), silence(1300)].concat();
        let mic = mix(&[&speaker_to_mic(&system, 120, -20.0), &me, &noise(system.len(), 0.0005, 5)]);
        let v = check(&mic, &system, 1000..5300);
        assert_eq!(v.decision, Decision::Keep, "{v:?}");
    }

    #[test]
    fn talking_over_a_loud_echo_is_kept_without_the_correlation_gate() {
        // Even if the loudness happened to line up, the user's own voice
        // standing above the echo keeps the utterance.
        let system = far_talk();
        let me = [silence(1200), voice(3500, 115.0, 13, 0.05), silence(1300)].concat();
        for gain_db in [-20.0, -12.0] {
            let mic = mix(&[&speaker_to_mic(&system, 120, gain_db), &me, &noise(system.len(), 0.0005, 9)]);
            let mut echo = EchoCheck::with_config(EchoConfig { min_correlation: -1.0, ..EchoConfig::default() });
            echo.push_mic(&mic);
            echo.push_system(&system);
            let v = echo.assess(1000 * 16..5300 * 16);
            assert_eq!(v.decision, Decision::Keep, "{gain_db} dB: {v:?}");
            assert!(v.own_ms > 1000, "{gain_db} dB: {v:?}");
        }
    }

    #[test]
    fn a_short_reply_over_the_far_side_is_kept() {
        // "Yeah, right" half a second long, in the middle of the far side's turn.
        let system = far_talk();
        let me = [silence(3000), voice(600, 115.0, 12, 0.06), silence(2400)].concat();
        let mic = mix(&[&speaker_to_mic(&system, 120, -20.0), &me, &noise(system.len(), 0.0005, 6)]);
        let v = check(&mic, &system, 1000..5300);
        assert_ne!(v.decision, Decision::Drop, "{v:?}");
    }

    #[test]
    fn a_quick_yeah_inside_a_long_echo_is_kept_on_its_own() {
        // Twelve seconds of loud echo with a quick "yeah" in the middle, so
        // masked that under 240 ms of it stands out: the echo goes, the
        // "yeah" stays.
        let system = [silence(1000), voice(12_000, 190.0, 51, 0.1), silence(1000)].concat();
        let me = [silence(7000), voice(300, 115.0, 52, 0.05), silence(6700)].concat();
        let mic = mix(&[&speaker_to_mic(&system, 150, -12.0), &me, &noise(system.len(), 0.0005, 10)]);
        let v = check(&mic, &system, 1000..13_300);
        let Decision::Trim(from, to) = v.decision else { panic!("{v:?}") };
        let (from_ms, to_ms) = (from / 16, to / 16);
        assert!(from_ms <= 7000 && to_ms >= 7300, "{v:?}");
        assert!(to_ms - from_ms <= 2000, "{v:?}");
        assert!(v.own_ms < 240, "masked enough that it would have been dropped whole: {v:?}");
    }

    #[test]
    fn repeating_the_far_side_after_it_stops_is_kept() {
        // The user says the same thing (same sound, even) once the far side is done.
        let phrase = voice(1500, 190.0, 21, 0.1);
        let system = [silence(1000), phrase.clone(), silence(3500)].concat();
        let me = [silence(3000), phrase.iter().map(|x| x * 0.6).collect(), silence(1500)].concat();
        let mic = mix(&[&speaker_to_mic(&system, 120, -20.0), &me, &noise(system.len(), 0.0005, 7)]);
        let v = check(&mic, &system, 2900..4700);
        assert_eq!(v.decision, Decision::Keep, "{v:?}");
    }

    #[test]
    fn echo_followed_by_a_reply_is_trimmed_to_the_reply() {
        let system = [silence(1000), voice(3000, 190.0, 31, 0.1), silence(3000)].concat();
        let me = [silence(4300), voice(2000, 115.0, 32, 0.05), silence(700)].concat();
        let mic = mix(&[&speaker_to_mic(&system, 120, -20.0), &me, &noise(system.len(), 0.0005, 8)]);
        let v = check(&mic, &system, 1000..6500);
        let Decision::Trim(from, to) = v.decision else { panic!("{v:?}") };
        let (from_ms, to_ms) = (from / 16, to / 16);
        assert!((3800..=4300).contains(&from_ms), "{v:?}");
        assert_eq!(to_ms, 6500, "{v:?}");
    }

    #[test]
    fn the_meeting_lag_is_learned_from_clear_echoes() {
        let mut echo = EchoCheck::new();
        let mut at = 0u64;
        for seed in 0..4 {
            let system = [voice(3000, 180.0 + seed as f32 * 10.0, 40 + seed, 0.1), silence(1000)].concat();
            let mic = speaker_to_mic(&system, 200, -18.0);
            echo.push_mic(&mic);
            echo.push_system(&system);
            let v = echo.assess(at..at + 3300 * 16);
            assert_eq!(v.decision, Decision::Drop, "{v:?}");
            at += system.len() as u64;
        }
        let lag = echo.lag_ms().expect("lag learned");
        assert!((190..=210).contains(&lag), "{lag}");
    }

    #[test]
    fn a_short_echo_goes_only_once_the_meeting_lag_is_known() {
        // A second of sound can line up by chance at some lag; long echoes
        // settle the meeting's lag first.
        let mut echo = EchoCheck::new();
        let mut at = 0u64;
        let mut verdicts = Vec::new();
        for (seed, ms) in [(60u64, 1000u32), (61, 3000), (62, 3000), (63, 3000), (64, 1000)] {
            let system = [voice(ms, 185.0, seed, 0.1), silence(1000)].concat();
            let mic = speaker_to_mic(&system, 200, -18.0);
            echo.push_mic(&mic);
            echo.push_system(&system);
            verdicts.push(echo.assess(at..at + (ms as u64 + 300) * 16).decision);
            at += system.len() as u64;
        }
        assert_eq!(verdicts, [Decision::Keep, Decision::Drop, Decision::Drop, Decision::Drop, Decision::Drop]);
    }

    #[test]
    fn a_lag_that_moves_mid_meeting_is_followed() {
        // The app pads a silent far-side stream to a quarter second short of
        // the clock, so after a quiet spell the far side can sit up to half
        // a second further behind: echoes then arrive later than the lag
        // learned so far.
        let mut echo = EchoCheck::new();
        let mut at = 0u64;
        let mut verdicts = Vec::new();
        for (seed, delay) in [(70u64, 150u32), (71, 150), (72, 150), (73, 600), (74, 600), (75, 600), (76, 600)] {
            let system = [voice(3000, 185.0, seed, 0.1), silence(1000)].concat();
            let mic = speaker_to_mic(&system, delay, -18.0);
            echo.push_mic(&mic);
            echo.push_system(&system);
            verdicts.push(echo.assess(at..at + 3700 * 16).decision);
            at += system.len() as u64;
        }
        assert!(verdicts.iter().all(|d| *d == Decision::Drop), "{verdicts:?}");
        let lag = echo.lag_ms().expect("lag learned again");
        assert!((580..=620).contains(&lag), "{lag}");
    }

    #[test]
    fn after_a_slip_one_long_echo_lets_short_ones_go_again() {
        let mut echo = EchoCheck::new();
        let mut at = 0u64;
        let mut last = Decision::Keep;
        for (seed, delay, ms) in [(80u64, 150u32, 3000u32), (81, 150, 3000), (82, 150, 3000), (83, 600, 3000), (84, 600, 1000)] {
            let system = [voice(ms, 185.0, seed, 0.1), silence(1000)].concat();
            let mic = speaker_to_mic(&system, delay, -18.0);
            echo.push_mic(&mic);
            echo.push_system(&system);
            last = echo.assess(at..at + (ms as u64 + 700) * 16).decision;
            at += system.len() as u64;
        }
        assert_eq!(last, Decision::Drop);
    }

    #[test]
    fn the_far_side_repeating_the_user_straight_back_is_not_echo() {
        // The user says it first; the far side answers with the same words.
        let far = [(1600, 4000, "Launch Tuesday afternoon review, got it.")];
        assert!(!repeats_far_side(0, 1500, "launch Tuesday afternoon review", &far));
    }

    #[test]
    fn text_mostly_heard_from_the_far_side_is_echo() {
        let far = ["So I think we should move the launch to Tuesday afternoon, after the review."];
        assert!(text_is_echo("move the launch to Tuesday afternoon after review", &far));
        assert!(text_is_echo("I think we should move the launch to Tuesday", &far));
    }

    #[test]
    fn a_line_said_over_the_far_side_with_its_words_is_echo() {
        let far = [(1000, 5000, "So I think we should move the launch to Tuesday afternoon, after the review.")];
        // Heard 150 ms late, same words.
        assert!(repeats_far_side(1150, 5100, "move the launch to Tuesday afternoon after the review", &far));
        // Clocks a second apart still line up.
        assert!(repeats_far_side(2000, 6000, "move the launch to Tuesday afternoon after the review", &far));
    }

    #[test]
    fn repeating_the_far_side_once_it_has_finished_is_not_echo() {
        let far = [(1000, 5000, "So I think we should move the launch to Tuesday afternoon, after the review.")];
        // The user reads it back after a pause: the words match, the timing doesn't.
        assert!(!repeats_far_side(5600, 8600, "so move the launch to Tuesday afternoon after the review", &far));
        // Too far away in time to compare at all.
        assert!(!repeats_far_side(9000, 12_000, "move the launch to Tuesday afternoon after the review", &far));
        // Short replies are never echo by words.
        assert!(!repeats_far_side(1150, 2000, "Tuesday afternoon", &far));
    }

    #[test]
    fn short_or_different_replies_are_not_echo() {
        let far = ["So I think we should move the launch to Tuesday afternoon, after the review."];
        // A short reply that repeats a word or two.
        assert!(!text_is_echo("Yeah, Tuesday.", &far));
        assert!(!text_is_echo("Tuesday afternoon works", &far));
        // A real answer that shares some words.
        assert!(!text_is_echo("Tuesday afternoon is bad for me, the review needs the whole team", &far));
        assert!(!text_is_echo("move the launch to Tuesday afternoon after review", &[]));
    }

    #[test]
    fn a_short_line_said_word_for_word_by_the_far_side_is_echo() {
        // Two content words: too few for the word share, but the far side
        // said exactly this at the same moment, 140 ms apart.
        let far = [(7_900, 9_460, "Yeah, I think that's right.")];
        assert!(repeats_far_side(7_760, 9_320, "Yeah, I think that's right.", &far));
        assert!(repeats_far_side(7_760, 9_320, "I think that's right", &far));
        // Too short to call, or said later than echo arrives.
        assert!(!repeats_far_side(7_760, 9_320, "Yeah, right.", &far));
        assert!(!repeats_far_side(20_000, 21_500, "I think that's right", &far));
        // Not word for word.
        assert!(!repeats_far_side(7_760, 9_320, "I think that's wrong", &far));
        // A read-back after the far side finished is the user's.
        assert!(!repeats_far_side(9_600, 10_900, "Yeah, I think that's right.", &far));
        // A short phrase out of a longer far line is not called on its words alone.
        let long = [(7_900, 12_000, "so I think that's right for the launch plan next week")];
        assert!(!repeats_far_side(7_760, 9_320, "I think that's right", &long));
    }
}
