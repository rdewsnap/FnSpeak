// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Turns whatever the microphone gives (44.1 or 48 kHz, stereo, often more)
//! into the 16 kHz mono the speech engines take. Streaming, so it works on
//! the audio callback's small buffers.

/// Taps either side of the centre of the low-pass filter. Enough to keep
/// 8–24 kHz hiss from folding down into the speech band.
const HALF_TAPS: usize = 16;

pub struct Resampler {
    ratio: f64,
    /// The source position of the next output sample, relative to `history[0]`.
    pos: f64,
    history: Vec<f32>,
    taps: Vec<f32>,
    passthrough: bool,
}

impl Resampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Self {
        let ratio = from_rate as f64 / to_rate as f64;
        // Windowed sinc with its cutoff a little under the output's Nyquist.
        let cutoff = 0.45 / ratio.max(1.0);
        let taps: Vec<f32> = (0..=2 * HALF_TAPS)
            .map(|i| {
                let n = i as f64 - HALF_TAPS as f64;
                let sinc =
                    if n == 0.0 { 2.0 * cutoff } else { (2.0 * std::f64::consts::PI * cutoff * n).sin() / (std::f64::consts::PI * n) };
                let window = 0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (2 * HALF_TAPS) as f64).cos();
                (sinc * window) as f32
            })
            .collect();
        let sum: f32 = taps.iter().sum();
        let taps = taps.into_iter().map(|t| t / sum).collect();
        Resampler { ratio, pos: HALF_TAPS as f64, history: vec![0.0; HALF_TAPS], taps, passthrough: from_rate == to_rate }
    }

    /// Feed mono samples at the source rate; returns samples at the target rate.
    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if self.passthrough {
            return input.to_vec();
        }
        self.history.extend_from_slice(input);
        let mut out = Vec::with_capacity((input.len() as f64 / self.ratio) as usize + 2);
        // Each output needs HALF_TAPS+1 source samples past its position.
        while self.pos + (HALF_TAPS as f64) + 1.0 < self.history.len() as f64 {
            let base = self.pos.floor() as usize;
            let frac = (self.pos - base as f64) as f32;
            let a = self.filtered(base);
            let b = self.filtered(base + 1);
            out.push(a + (b - a) * frac);
            self.pos += self.ratio;
        }
        // Keep only what the next call still needs.
        let keep_from = (self.pos.floor() as usize).saturating_sub(HALF_TAPS);
        if keep_from > 0 {
            self.history.drain(..keep_from);
            self.pos -= keep_from as f64;
        }
        out
    }

    fn filtered(&self, centre: usize) -> f32 {
        let start = centre - HALF_TAPS;
        self.history[start..=centre + HALF_TAPS].iter().zip(&self.taps).map(|(s, t)| s * t).sum()
    }
}

/// Average interleaved channels down to one.
pub fn to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved.chunks_exact(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32).collect()
}

/// RMS of a buffer.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// The pill's 0…1 level from a buffer's RMS, the same curve as the Mac's.
pub fn level(samples: &[f32]) -> f32 {
    (rms(samples) * 12.0).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, freq: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize).map(|i| (i as f32 * freq * 2.0 * std::f32::consts::PI / rate as f32).sin() * 0.5).collect()
    }

    #[test]
    fn keeps_speech_and_length() {
        let input = tone(48_000, 440.0, 1.0);
        let mut r = Resampler::new(48_000, 16_000);
        // Fed in uneven pieces, like an audio callback.
        let mut out = Vec::new();
        for chunk in input.chunks(441) {
            out.extend(r.process(chunk));
        }
        assert!((out.len() as i32 - 16_000).abs() < 40, "got {}", out.len());
        // A 440 Hz tone comes through at about its level.
        let middle = &out[2000..14000];
        assert!((rms(middle) - 0.5 / 2f32.sqrt()).abs() < 0.02, "rms {}", rms(middle));
    }

    #[test]
    fn removes_what_16k_cant_hold() {
        let input = tone(48_000, 12_000.0, 1.0);
        let mut r = Resampler::new(48_000, 16_000);
        let out = r.process(&input);
        assert!(rms(&out[1000..]) < 0.03, "rms {}", rms(&out[1000..]));
    }

    #[test]
    fn handles_44_1k_and_passthrough() {
        let mut r = Resampler::new(44_100, 16_000);
        let out = r.process(&tone(44_100, 300.0, 2.0));
        assert!((out.len() as i32 - 32_000).abs() < 40);
        let mut same = Resampler::new(16_000, 16_000);
        assert_eq!(same.process(&[0.1, 0.2]), vec![0.1, 0.2]);
        assert_eq!(to_mono(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
    }
}
