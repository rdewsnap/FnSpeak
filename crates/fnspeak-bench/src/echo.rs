// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! fnspeak-echo: how well the meeting's echo check keeps the far side,
//! played out loud and heard again by the mic, out of the user's lines.
//!
//! Each pair is one person's own speech (the mic) and everyone else in the
//! same meeting (what the call plays). The far side is laid into the mic
//! the way a laptop's speakers and room would hand it back: late,
//! quieter, thin on bass, dull on top, with reflections. The mic then goes
//! through the same voice detection and echo check as a live meeting, fed
//! in small interleaved chunks, and every mic utterance is scored against
//! when the person really spoke.
//!
//! The manifest is tab-separated, one pair per line:
//!
//!   <id>  <mic 16 kHz WAV>  <far-side 16 kHz WAV>  <mic reference>
//!
//! and a reference has one line per stretch of the person's speech:
//! `<start s>  <end s>  <speaker>  [words]`.
//!
//! An utterance with under 100 ms of the person's speech in it is echo;
//! one with 250 ms or more is theirs. Scores, per bleed level:
//!   echo     echo utterances (and seconds) that would land as the user,
//!            before and after the check.
//!   lost     the user's utterances dropped, and the seconds of the user's
//!            own speech lost to drops and trims. This is the number that
//!            must stay near zero.
//!   cost     time spent in the check per minute of meeting audio.

use anyhow::{Context as _, Result};
use clap::Parser;
use fnspeak_core::echo::{Decision, EchoCheck, EchoConfig, Verdict};
use fnspeak_core::meeting::{Segmenter, Utterance, VadConfig};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(about = "Score the meeting echo check on simulated speaker bleed")]
struct Args {
    #[arg(long)]
    manifest: PathBuf,
    /// How late the far side reaches the mic.
    #[arg(long, default_value_t = 150)]
    delay_ms: u32,
    /// After each second or more of far-side silence, move the far side up
    /// to this much later again, at random, the way the app's stream clock
    /// lets the far side slip behind when it pads a silent stream.
    #[arg(long, default_value_t = 0)]
    drift_ms: u32,
    /// Bleed levels to try, in dB relative to the far side's own level
    /// (comma-separated). "off" means no bleed at all.
    #[arg(long, value_delimiter = ',', default_value = "off,-30,-24,-18,-12")]
    gain_db: Vec<String>,
    /// Bring each mic and far-side stream to this speech level first (the
    /// RMS of the 95th-percentile 20 ms frame; call audio sits near 0.1).
    #[arg(long, default_value_t = 0.1)]
    level: f32,
    /// Only the first this many pairs.
    #[arg(long)]
    limit: Option<usize>,
    #[arg(long)]
    echo_share: Option<f32>,
    #[arg(long)]
    min_correlation: Option<f32>,
    #[arg(long)]
    own_speech_ms: Option<u32>,
    /// Print each missed echo and each of the user's lines that was dropped.
    #[arg(long)]
    dump: bool,
}

#[derive(Default, Clone, Copy)]
struct Score {
    echo: usize,
    echo_ms: u64,
    echo_left: usize,
    echo_left_ms: u64,
    mine: usize,
    mine_dropped: usize,
    mixed: usize,
    mixed_dropped: usize,
    own_ms: u64,
    own_lost_ms: u64,
    trimmed: usize,
    audio_ms: u64,
    spent: Duration,
}

impl Score {
    fn add(&mut self, o: &Score) {
        self.echo += o.echo;
        self.echo_ms += o.echo_ms;
        self.echo_left += o.echo_left;
        self.echo_left_ms += o.echo_left_ms;
        self.mine += o.mine;
        self.mine_dropped += o.mine_dropped;
        self.mixed += o.mixed;
        self.mixed_dropped += o.mixed_dropped;
        self.own_ms += o.own_ms;
        self.own_lost_ms += o.own_lost_ms;
        self.trimmed += o.trimmed;
        self.audio_ms += o.audio_ms;
        self.spent += o.spent;
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut config = EchoConfig::default();
    if let Some(v) = args.echo_share {
        config.echo_share = v;
    }
    if let Some(v) = args.min_correlation {
        config.min_correlation = v;
    }
    if let Some(v) = args.own_speech_ms {
        config.own_speech_ms = v;
    }
    let manifest = fs::read_to_string(&args.manifest).with_context(|| format!("reading {}", args.manifest.display()))?;
    let pairs: Vec<Vec<&str>> =
        manifest.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').collect()).take(args.limit.unwrap_or(usize::MAX)).collect();
    println!("echo check {config:?}, far side {} ms late (+ up to {} ms drift), {} pairs", args.delay_ms, args.drift_ms, pairs.len());
    println!(
        "{:>6}  {:>22}  {:>22}  {:>12}  {:>12}  {:>18}  {:>7}  {:>9}",
        "bleed", "echo as me, before", "echo as me, after", "mine dropped", "mixed dropped", "own speech lost", "trimmed", "cost/min"
    );
    let mut loaded = Vec::new();
    for pair in &pairs {
        let [_, mic, far, reference] = pair[..] else { anyhow::bail!("bad manifest line: {pair:?}") };
        let mic = read_wav(Path::new(mic), args.level)?;
        let far = read_wav(Path::new(far), args.level)?;
        let own = read_reference(Path::new(reference))?;
        loaded.push((mic, far, own));
    }
    for gain in &args.gain_db {
        let gain_db: Option<f32> = if gain == "off" { None } else { Some(gain.parse().with_context(|| format!("bleed level {gain}"))?) };
        let mut total = Score::default();
        for (i, (mic, far, own)) in loaded.iter().enumerate() {
            let s = run(mic, far, own, gain_db, (args.delay_ms, args.drift_ms), config, i as u64, args.dump.then_some(pairs[i][0]));
            total.add(&s);
        }
        let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 };
        let cost = total.spent.as_secs_f64() * 1000.0 / (total.audio_ms as f64 / 60_000.0);
        println!(
            "{:>6}  {:>6} ({:>7.1} s)      {:>6} ({:>7.1} s)      {:>4}/{:<5} {:>4}/{:<5}  {:>7.1} s ({:>4.2}%)  {:>7}  {:>6.1} ms",
            gain,
            total.echo,
            total.echo_ms as f64 / 1000.0,
            total.echo_left,
            total.echo_left_ms as f64 / 1000.0,
            total.mine_dropped,
            total.mine,
            total.mixed_dropped,
            total.mixed,
            total.own_lost_ms as f64 / 1000.0,
            pct(total.own_lost_ms as usize, total.own_ms as usize),
            total.trimmed,
            cost,
        );
    }
    Ok(())
}

/// A laptop speaker and room: late, quieter, a one-pole high-pass near
/// 250 Hz and low-pass near 4 kHz, then a diffuse tail of reflections
/// dying away over about 300 ms. Plus a little mic hiss.
fn bleed(far: &[f32], (delay_ms, drift_ms): (u32, u32), gain_db: f32, seed: u64) -> Vec<f32> {
    let gain = 10f32.powf(gain_db / 20.0);
    let mut filtered = vec![0.0f32; far.len()];
    let (mut prev_in, mut prev_out, mut lp) = (0.0f32, 0.0f32, 0.0f32);
    for (o, &x) in filtered.iter_mut().zip(far) {
        let hp = 0.91 * (prev_out + x - prev_in);
        prev_in = x;
        prev_out = hp;
        lp += 0.8 * (hp - lp);
        *o = lp;
    }
    let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 40) as f32 / (1u64 << 24) as f32
    };
    // The delay for each 20 ms of the far side: it moves after each second
    // of silence when drifting.
    let mut delays = Vec::with_capacity(far.len() / 320 + 1);
    let (mut quiet, mut extra) = (0usize, 0u32);
    for chunk in far.chunks(320) {
        let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt();
        if rms < 1e-4 {
            quiet += 1;
        } else {
            if quiet >= 50 && drift_ms > 0 {
                extra = (next() * drift_ms as f32) as u32;
            }
            quiet = 0;
        }
        delays.push(((delay_ms + extra) * 16) as usize);
    }
    // Direct sound, then 24 reflections spread over 300 ms, each quieter.
    let mut taps = vec![(0usize, 1.0f32)];
    for _ in 0..24 {
        let at = (5.0 + next() * 300.0) * 16.0;
        let g = 0.6 * (-(at / 16.0) / 90.0).exp() * if next() < 0.5 { -1.0 } else { 1.0 };
        taps.push((at as usize, g));
    }
    let mut out = vec![0.0f32; far.len()];
    for (i, &x) in filtered.iter().enumerate() {
        if x == 0.0 {
            continue;
        }
        let delay = delays[i / 320];
        for &(at, g) in &taps {
            if let Some(o) = out.get_mut(i + delay + at) {
                *o += x * g * gain;
            }
        }
    }
    for o in out.iter_mut() {
        *o += (next() - 0.5) * 0.0006;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn run(
    mic: &[f32],
    far: &[f32],
    own: &[(f32, f32)],
    gain_db: Option<f32>,
    delay: (u32, u32),
    config: EchoConfig,
    seed: u64,
    dump: Option<&str>,
) -> Score {
    let len = mic.len().min(far.len());
    let mut heard = mic[..len].to_vec();
    if let Some(g) = gain_db {
        for (h, b) in heard.iter_mut().zip(bleed(&far[..len], delay, g, seed + 1)) {
            *h += b;
        }
    }
    let mut segmenter = Segmenter::new(VadConfig::default());
    let mut echo = EchoCheck::with_config(config);
    let mut waiting: VecDeque<Utterance> = VecDeque::new();
    let mut verdicts: Vec<(Utterance, Verdict)> = Vec::new();
    let mut spent = Duration::ZERO;
    let mut fed = 0u64;
    for (m, s) in heard.chunks(512).zip(far[..len].chunks(512)) {
        let t = Instant::now();
        echo.push_mic(m);
        echo.push_system(s);
        spent += t.elapsed();
        fed += m.len() as u64;
        waiting.extend(segmenter.push(m));
        while let Some(u) = waiting.front() {
            let end = u.start_sample + u.audio.len() as u64;
            if !echo.ready(end) && fed < end + 16_000 {
                break;
            }
            let u = waiting.pop_front().unwrap();
            let t = Instant::now();
            let v = echo.assess(u.start_sample..end);
            spent += t.elapsed();
            verdicts.push((u, v));
        }
    }
    waiting.extend(segmenter.flush());
    for u in waiting {
        let end = u.start_sample + u.audio.len() as u64;
        let t = Instant::now();
        let v = echo.assess(u.start_sample..end);
        spent += t.elapsed();
        verdicts.push((u, v));
    }

    let mut score = Score { audio_ms: len as u64 / 16, spent, ..Default::default() };
    for (u, verdict) in verdicts {
        let decision = verdict.decision;
        let (from, to) = (u.start_sample as f32 / 16_000.0, (u.start_sample + u.audio.len() as u64) as f32 / 16_000.0);
        let own_ms = overlap_ms(own, from, to);
        let ms = ((to - from) * 1000.0) as u64;
        let kept_ms = |d: Decision| match d {
            Decision::Keep => (from, to),
            Decision::Drop => (to, to),
            Decision::Trim(a, b) => (a as f32 / 16_000.0, b as f32 / 16_000.0),
        };
        let (kf, kt) = kept_ms(decision);
        let own_kept = if kt > kf { overlap_ms(own, kf, kt) } else { 0 };
        score.own_ms += own_ms;
        score.own_lost_ms += own_ms.saturating_sub(own_kept);
        if matches!(decision, Decision::Trim(..)) {
            score.trimmed += 1;
        }
        if own_ms < 100 {
            score.echo += 1;
            score.echo_ms += ms;
            if decision != Decision::Drop {
                if let Some(id) = dump {
                    println!("  {id} echo kept   {from:8.2}-{to:8.2} own {own_ms:4} ms  {verdict:?}");
                }
                score.echo_left += 1;
                score.echo_left_ms += ((kt - kf).max(0.0) * 1000.0) as u64;
            }
        } else if own_ms >= 250 {
            score.mine += 1;
            score.mine_dropped += (decision == Decision::Drop) as usize;
            if let (Some(id), Decision::Drop) = (dump, decision) {
                println!("  {id} mine dropped {from:8.2}-{to:8.2} own {own_ms:4} ms  {verdict:?}");
            }
        } else {
            score.mixed += 1;
            score.mixed_dropped += (decision == Decision::Drop) as usize;
        }
    }
    score
}

fn overlap_ms(spans: &[(f32, f32)], from: f32, to: f32) -> u64 {
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for &(a, b) in spans.iter().filter(|s| s.1 > from && s.0 < to) {
        let (a, b) = (a.max(from), b.min(to));
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    (merged.iter().map(|(a, b)| b - a).sum::<f32>() * 1000.0) as u64
}

fn read_wav(path: &Path, level: f32) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.sample_rate == 16_000 && spec.channels == 1, "{} isn't 16 kHz mono", path.display());
    let mut samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => reader.samples::<i16>().map(|s| s.map(|s| s as f32 / 32768.0)).collect::<Result<_, _>>()?,
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
    };
    if level > 0.0 {
        let mut rms: Vec<f32> = samples.chunks(320).map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()).collect();
        rms.sort_by(f32::total_cmp);
        let loud = rms.get(rms.len() * 95 / 100).copied().unwrap_or(0.0);
        if loud > 0.0 {
            let scale = level / loud;
            samples.iter_mut().for_each(|s| *s = (*s * scale).clamp(-1.0, 1.0));
        }
    }
    Ok(samples)
}

fn read_reference(path: &Path) -> Result<Vec<(f32, f32)>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut spans = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut cols = line.split('\t');
        let a: f32 = cols.next().unwrap_or_default().parse()?;
        let b: f32 = cols.next().unwrap_or_default().parse()?;
        spans.push((a, b));
    }
    spans.sort_by(|x, y| x.0.total_cmp(&y.0));
    Ok(spans)
}
