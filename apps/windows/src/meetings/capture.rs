// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Both sides of a call for a meeting, as MeetingAudio.swift captures
//! them: the microphone, and what the PC plays. Both go to the engine as
//! 16 kHz mono and are kept flowing, silence included, because the core
//! times segments by counting samples per stream (clock.rs).

use super::clock::{self, Clocks, Stream};
use super::loopback::{self, Loopback};
use crate::audio;
use fnspeak_ffi::{AudioSource, FnSpeakEngine};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Hands samples to the engine, minding each stream's clock.
struct Feed {
    started: Instant,
    clocks: Mutex<Clocks>,
    engine: Arc<FnSpeakEngine>,
}

fn source(stream: Stream) -> AudioSource {
    match stream {
        Stream::Mic => AudioSource::Mic,
        Stream::System => AudioSource::System,
    }
}

impl Feed {
    fn expected(&self) -> usize {
        clock::expected(self.started.elapsed().as_secs_f64())
    }

    /// A chunk from one stream, after the silence for any pause before it.
    /// The clocks stay locked while feeding, so the padding thread can't
    /// slip silence in between a gap and the chunk it comes before.
    fn deliver(&self, stream: Stream, chunk: &[f32]) {
        let mut clocks = self.clocks.lock().unwrap_or_else(|e| e.into_inner());
        let gap = clocks.deliver(stream, chunk.len(), self.expected());
        if gap > 0 {
            self.engine.feed_meeting_audio(source(stream), vec![0.0; gap]);
        }
        self.engine.feed_meeting_audio(source(stream), chunk.to_vec());
    }

    /// Top up streams that have gone quiet; `force` brings every started
    /// stream up to now, for stopping.
    fn pad(&self, force: bool) {
        let mut clocks = self.clocks.lock().unwrap_or_else(|e| e.into_inner());
        let expected = self.expected();
        for stream in Stream::BOTH {
            let gap = clocks.pad(stream, expected, force);
            if gap > 0 {
                self.engine.feed_meeting_audio(source(stream), vec![0.0; gap]);
            }
        }
    }
}

/// System audio comes up on a thread of its own, and the meeting can end
/// before it has.
enum System {
    Off,
    Starting,
    Running(Loopback),
    Stopped,
}

pub struct Capture {
    feed: Arc<Feed>,
    mic: Option<audio::Stream>,
    system: Arc<Mutex<System>>,
    padder: Option<(Sender<()>, JoinHandle<()>)>,
}

impl Capture {
    /// Open the microphone for meeting audio. Call `start_system` after;
    /// a meeting can go on without it.
    pub fn start(engine: Arc<FnSpeakEngine>, microphone_id: &str) -> Result<Capture, String> {
        let feed = Arc::new(Feed { started: Instant::now(), clocks: Mutex::new(Clocks::new()), engine });
        let mic_feed = feed.clone();
        let on_audio = move |chunk: &[f32]| mic_feed.deliver(Stream::Mic, chunk);
        // For end-to-end tests: a WAV file for the meeting's microphone,
        // which can differ from the one dictation hears (FNSPEAK_TEST_AUDIO).
        let mic = match std::env::var_os("FNSPEAK_TEST_MEETING_AUDIO").filter(|p| !p.is_empty()) {
            Some(path) => audio::open_file(path.into(), on_audio)?,
            None => audio::open(microphone_id, on_audio, |e| log::error!("Meeting microphone: {e}"))?,
        };
        // Streams that go quiet are topped up twice a second, after the
        // first second, as MeetingAudio.startPadding does.
        let (stop_tx, stop_rx) = channel::<()>();
        let pad_feed = feed.clone();
        let padder = std::thread::Builder::new()
            .name("meeting-padding".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                while stop_rx.recv_timeout(Duration::from_millis(500)).is_err() {
                    pad_feed.pad(false);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Capture { feed, mic: Some(mic), system: Arc::new(Mutex::new(System::Off)), padder: Some((stop_tx, padder)) })
    }

    /// Start recording what the PC plays, off this thread. `started` hears
    /// whether it did, and whether FnSpeak's own sounds are left out;
    /// `stopped` hears why, if it stops by itself later.
    pub fn start_system(&self, started: impl FnOnce(Result<bool, String>) + Send + 'static, stopped: impl FnOnce(String) + Send + 'static) {
        *self.system.lock().unwrap_or_else(|e| e.into_inner()) = System::Starting;
        let (feed, slot) = (self.feed.clone(), self.system.clone());
        let spawned = std::thread::Builder::new().name("system-audio-start".into()).spawn(move || {
            let audio_feed = feed.clone();
            let result = loopback::start(move |chunk| audio_feed.deliver(Stream::System, chunk), stopped);
            let mut system = slot.lock().unwrap_or_else(|e| e.into_inner());
            let result = match result {
                // The meeting ended while it was starting.
                Ok(loopback) if matches!(*system, System::Stopped) => {
                    loopback.stop();
                    return;
                }
                Ok(loopback) => {
                    let excludes = loopback.excludes_own_sounds;
                    feed.clocks.lock().unwrap_or_else(|e| e.into_inner()).activate(Stream::System);
                    *system = System::Running(loopback);
                    Ok(excludes)
                }
                Err(e) => Err(e),
            };
            drop(system);
            started(result);
        });
        if let Err(e) = spawned {
            log::error!("Couldn't start system audio: {e}");
        }
    }

    /// Close everything, then pad each stream up to now so the silence at
    /// the end is counted.
    pub fn stop(mut self) {
        if let Some(mic) = self.mic.take() {
            mic.close();
        }
        let system = std::mem::replace(&mut *self.system.lock().unwrap_or_else(|e| e.into_inner()), System::Stopped);
        if let System::Running(loopback) = system {
            loopback.stop();
        }
        if let Some((stop, thread)) = self.padder.take() {
            let _ = stop.send(());
            let _ = thread.join();
        }
        self.feed.pad(true);
    }
}
