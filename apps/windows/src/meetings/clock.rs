// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Per-stream clocks, after StreamClock in MeetingAudio.swift. The core
//! times a meeting's segments by counting samples on each stream, so both
//! have to be fed continuously from the start, silence included. Loopback
//! capture hands over nothing while nothing plays, and either stream can
//! pause, so each stream's samples are counted against the wall clock and
//! the shortfall is made up with silence.
//!
//! Plain arithmetic on sample counts, so it's tested everywhere; capture.rs
//! does the timing and the feeding.

/// 16 kHz, what the engine takes.
pub const RATE: usize = 16_000;

/// A pause longer than this before a chunk is silence, not jitter.
const GAP: usize = RATE / 2;
/// A stream that has sent nothing for this long is topped up...
const STALLED: usize = RATE;
/// ...to this far short of the clock, so real audio arriving late isn't
/// pushed far back.
const SLACK: usize = RATE / 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Mic,
    System,
}

impl Stream {
    pub const BOTH: [Stream; 2] = [Stream::Mic, Stream::System];

    fn index(self) -> usize {
        match self {
            Stream::Mic => 0,
            Stream::System => 1,
        }
    }
}

/// Samples fed so far on each stream, and which streams have started. Only
/// started streams are topped up: system audio may never start at all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clocks {
    fed: [usize; 2],
    active: [bool; 2],
}

impl Clocks {
    /// The microphone starts with the meeting; system audio joins later.
    pub fn new() -> Clocks {
        Clocks { fed: [0, 0], active: [true, false] }
    }

    pub fn activate(&mut self, stream: Stream) {
        self.active[stream.index()] = true;
    }

    pub fn is_active(&self, stream: Stream) -> bool {
        self.active[stream.index()]
    }

    #[cfg(test)]
    pub fn fed(&self, stream: Stream) -> usize {
        self.fed[stream.index()]
    }

    /// `count` samples arrived on `stream` when the clock says `expected`
    /// should have by now. Returns the silence to send first: the stream
    /// fell more than half a second behind (it paused, or nothing played).
    pub fn deliver(&mut self, stream: Stream, count: usize, expected: usize) -> usize {
        let fed = &mut self.fed[stream.index()];
        let gap = expected.saturating_sub(*fed + count);
        let gap = if gap > GAP { gap } else { 0 };
        *fed += gap + count;
        gap
    }

    /// Silence to send on `stream` now. Normally only for a stream that has
    /// sent nothing for over a second; `force` (stopping) brings it all the
    /// way up to the clock, so trailing silence is counted.
    pub fn pad(&mut self, stream: Stream, expected: usize, force: bool) -> usize {
        if !self.is_active(stream) {
            return 0;
        }
        let fed = &mut self.fed[stream.index()];
        let lag = expected.saturating_sub(*fed);
        let gap = if force {
            lag
        } else if lag > STALLED {
            lag - SLACK
        } else {
            0
        };
        *fed += gap;
        gap
    }
}

/// Samples the clock expects after `seconds`.
pub fn expected(seconds: f64) -> usize {
    (seconds.max(0.0) * RATE as f64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_up_with_a_steady_stream_without_padding() {
        let mut clocks = Clocks::new();
        // Quarter-second chunks arriving on time, give or take jitter.
        for i in 1..=40 {
            let jitter = if i % 2 == 0 { 300 } else { 0 };
            assert_eq!(clocks.deliver(Stream::Mic, 4_000, i * 4_000 + jitter), 0);
            assert_eq!(clocks.pad(Stream::Mic, i * 4_000 + jitter, false), 0);
        }
        assert_eq!(clocks.fed(Stream::Mic), 160_000);
    }

    #[test]
    fn a_pause_becomes_silence_before_the_next_chunk() {
        let mut clocks = Clocks::new();
        clocks.activate(Stream::System);
        assert_eq!(clocks.deliver(Stream::System, 4_000, 4_000), 0);
        // Nothing for three seconds, then a chunk: it belongs at 7 s, not 0.5 s.
        assert_eq!(clocks.deliver(Stream::System, 4_000, 4_000 + 48_000 + 4_000), 48_000);
        assert_eq!(clocks.fed(Stream::System), 56_000);
        // Under half a second behind is jitter, left alone.
        assert_eq!(clocks.deliver(Stream::System, 4_000, 56_000 + 4_000 + 7_999), 0);
    }

    #[test]
    fn tops_up_a_stalled_stream_with_some_slack() {
        let mut clocks = Clocks::new();
        clocks.activate(Stream::System);
        // Within a second: nothing yet.
        assert_eq!(clocks.pad(Stream::System, 16_000, false), 0);
        // Over a second behind: up to a quarter second short of the clock.
        assert_eq!(clocks.pad(Stream::System, 20_000, false), 16_000);
        assert_eq!(clocks.fed(Stream::System), 16_000);
        // Real audio arriving now lands just behind the clock, unpadded.
        assert_eq!(clocks.deliver(Stream::System, 4_000, 20_000), 0);
        assert_eq!(clocks.fed(Stream::System), 20_000);
    }

    #[test]
    fn stopping_pads_every_started_stream_to_the_clock() {
        let mut clocks = Clocks::new();
        clocks.deliver(Stream::Mic, 10_000, 10_000);
        assert_eq!(clocks.pad(Stream::Mic, 25_000, true), 15_000);
        // System audio never started, so it gets nothing.
        assert_eq!(clocks.pad(Stream::System, 25_000, true), 0);
        assert_eq!(clocks.fed(Stream::System), 0);
        // Ahead of the clock (a burst arrived early): nothing to add.
        assert_eq!(clocks.pad(Stream::Mic, 20_000, true), 0);
    }

    #[test]
    fn a_stream_that_starts_late_is_padded_from_the_meetings_start() {
        let mut clocks = Clocks::new();
        clocks.activate(Stream::System);
        // Loopback took two seconds to come up: its first chunk goes after
        // two seconds of silence, so both streams share one timeline.
        assert_eq!(clocks.deliver(Stream::System, 4_000, 32_000 + 4_000), 32_000);
    }

    #[test]
    fn counts_seconds_in_samples() {
        assert_eq!(expected(1.5), 24_000);
        assert_eq!(expected(-1.0), 0);
    }
}
