// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Microphone capture through WASAPI (cpal), converted to the 16 kHz mono
//! f32 the engine takes. The microphone is only open while recording, so
//! Windows' microphone indicator means what it says.
//!
//! cpal's stream can't move between threads, so each recording gets a
//! thread that opens it, keeps it alive and closes it.

use crate::resample::{self, Resampler};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Data, SampleFormat};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const SAMPLE_RATE: u32 = 16_000;
/// Samples handed to the engine at a time, a quarter second, as on the Mac.
pub const CHUNK_SAMPLES: usize = 4_000;

#[derive(Clone, Debug)]
pub struct Input {
    /// Stable across runs; what settings store.
    pub id: String,
    pub name: String,
}

/// Every microphone Windows knows about.
pub fn inputs() -> Vec<Input> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else { return vec![] };
    devices
        .filter_map(|d| {
            let id = d.id().ok()?.to_string();
            Some(Input { id, name: d.to_string() })
        })
        .collect()
}

pub fn default_input_name() -> Option<String> {
    cpal::default_host().default_input_device().map(|d| d.to_string())
}

fn device(id: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if !id.is_empty() {
        if let Ok(parsed) = id.parse() {
            if let Some(d) = host.device_by_id(&parsed) {
                return Ok(d);
            }
        }
        // Unplugged: fall back to whatever Windows uses now rather than
        // failing the dictation.
        log::warn!("The chosen microphone isn't connected; using the Windows default");
    }
    host.default_input_device().ok_or_else(|| "No microphone is connected".to_string())
}

/// Live numbers from a recording, readable from any thread.
#[derive(Default)]
pub struct Meter {
    level: AtomicU32,
    peak: AtomicU32,
}

impl Meter {
    /// 0…1, for the pill.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// The loudest level since the recording began.
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }

    fn set(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
        if level > self.peak() {
            self.peak.store(level.to_bits(), Ordering::Relaxed);
        }
    }
}

/// An open microphone (or the file standing in for one), handing 16 kHz
/// mono to its callback on the audio thread until it's closed. Nothing is
/// kept here, so a meeting can run for hours on one.
pub struct Stream {
    stop: Sender<()>,
    closed: Receiver<()>,
}

impl Stream {
    /// Close the microphone, and wait for the last callback to be done.
    pub fn close(self) {
        let _ = self.stop.send(());
        let _ = self.closed.recv_timeout(Duration::from_secs(3));
    }
}

/// Open the microphone. `on_audio` gets 16 kHz mono as it arrives, on the
/// audio thread; `on_error` hears about the device going away.
pub fn open(
    device_id: &str,
    on_audio: impl FnMut(&[f32]) + Send + 'static,
    on_error: impl Fn(String) + Send + Sync + 'static,
) -> Result<Stream, String> {
    // For end-to-end tests without a speaker in front of a microphone: a WAV
    // file stands in for the microphone, played in real time.
    if let Some(path) = std::env::var_os("FNSPEAK_TEST_AUDIO").filter(|p| !p.is_empty()) {
        return open_file(std::path::PathBuf::from(path), on_audio);
    }
    let id = device_id.to_string();
    let (ready_tx, ready_rx) = channel::<Result<(), String>>();
    let (stop_tx, stop_rx) = channel::<()>();
    let (closed_tx, closed_rx) = channel::<()>();
    let on_error = Arc::new(on_error);

    std::thread::Builder::new()
        .name("microphone".into())
        .spawn(move || {
            let mut on_audio = on_audio;
            let opened = (|| -> Result<cpal::Stream, String> {
                let device = device(&id)?;
                let config = device.default_input_config().map_err(|e| format!("The microphone wouldn't open: {e}"))?;
                let format = config.sample_format();
                let channels = config.channels() as usize;
                let rate = config.sample_rate();
                log::info!("Microphone: {} at {} Hz, {} channel(s), {:?}", device, rate, channels, format);
                let mut resampler = Resampler::new(rate, SAMPLE_RATE);
                let errors = on_error.clone();
                let stream = device
                    .build_input_stream_raw(
                        config.into(),
                        format,
                        move |data: &Data, _| {
                            let floats = to_f32(data);
                            let mono = resample::to_mono(&floats, channels);
                            let out = resampler.process(&mono);
                            if !out.is_empty() {
                                on_audio(&out);
                            }
                        },
                        move |err: cpal::Error| {
                            use cpal::ErrorKind;
                            match err.kind() {
                                // A glitch or a reroute to the new default: the
                                // recording carries on.
                                ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => log::debug!("Microphone: {err}"),
                                // The microphone went away (unplugged, or taken by
                                // the system): the tray keeps what it has.
                                _ => {
                                    log::error!("Microphone stream error: {err}");
                                    errors(err.to_string());
                                }
                            }
                        },
                        Some(Duration::from_secs(3)),
                    )
                    .map_err(|e| format!("The microphone wouldn't open: {e}"))?;
                stream.play().map_err(|e| format!("The microphone wouldn't start: {e}"))?;
                Ok(stream)
            })();
            let stream = match opened {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    stream
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let _ = stop_rx.recv();
            drop(stream);
            let _ = closed_tx.send(());
        })
        .map_err(|e| e.to_string())?;

    match ready_rx.recv_timeout(Duration::from_secs(6)) {
        Ok(Ok(())) => Ok(Stream { stop: stop_tx, closed: closed_rx }),
        Ok(Err(e)) => Err(e),
        Err(_) => {
            let _ = stop_tx.send(());
            Err("The microphone took too long to open".into())
        }
    }
}

/// A WAV file played in real time as if it were the microphone, then
/// nothing until it's closed, for end-to-end tests.
pub fn open_file(path: std::path::PathBuf, mut on_audio: impl FnMut(&[f32]) + Send + 'static) -> Result<Stream, String> {
    let mut reader = hound::WavReader::open(&path).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().filter_map(Result::ok).map(|s| s as f32 / scale).collect()
        }
    };
    let audio = Resampler::new(spec.sample_rate, SAMPLE_RATE).process(&resample::to_mono(&samples, spec.channels as usize));
    log::info!(
        "Microphone: test audio from {} ({:.1} s)",
        path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
        audio.len() as f32 / SAMPLE_RATE as f32
    );
    let (stop_tx, stop_rx) = channel::<()>();
    let (closed_tx, closed_rx) = channel::<()>();
    std::thread::spawn(move || {
        let mut sent = 0;
        let mut stopped = false;
        // Paced by the clock, not by sleeps: Windows rounds a 20 ms wait up
        // to its 15.6 ms tick, which played files a third slow and made the
        // stand-in lose the end of every clip.
        let started = std::time::Instant::now();
        while sent < audio.len() {
            if stop_rx.recv_timeout(Duration::from_millis(10)).is_ok() {
                stopped = true;
            }
            let due = ((started.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as usize).min(audio.len());
            if due > sent {
                on_audio(&audio[sent..due]);
                sent = due;
            }
            if stopped {
                break;
            }
        }
        // Silence after the file ends, until the recording is stopped.
        if !stopped {
            let _ = stop_rx.recv();
        }
        let _ = closed_tx.send(());
    });
    Ok(Stream { stop: stop_tx, closed: closed_rx })
}

/// A dictation's recording: the microphone, the level for the pill, and
/// every sample, since a dictation that couldn't be transcribed live is
/// transcribed whole when it ends.
pub struct Recording {
    stream: Stream,
    all: Arc<Mutex<Vec<f32>>>,
    pending: Arc<Mutex<Vec<f32>>>,
    pub meter: Arc<Meter>,
}

/// Open the microphone and start recording. `on_chunk` gets 16 kHz audio
/// a quarter second at a time, on the audio thread; `on_error` hears about
/// the device going away mid-recording.
pub fn start(
    device_id: &str,
    mut on_chunk: impl FnMut(Vec<f32>) + Send + 'static,
    on_error: impl Fn(String) + Send + Sync + 'static,
) -> Result<Recording, String> {
    let meter = Arc::new(Meter::default());
    let all = Arc::new(Mutex::new(Vec::<f32>::with_capacity(SAMPLE_RATE as usize * 30)));
    let pending = Arc::new(Mutex::new(Vec::<f32>::new()));
    let (meter_cb, all_cb, pending_cb) = (meter.clone(), all.clone(), pending.clone());
    let stream = open(
        device_id,
        move |out| {
            meter_cb.set(resample::level(out));
            all_cb.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(out);
            let mut p = pending_cb.lock().unwrap_or_else(|e| e.into_inner());
            p.extend_from_slice(out);
            if p.len() >= CHUNK_SAMPLES {
                on_chunk(std::mem::take(&mut *p));
            }
        },
        on_error,
    )?;
    Ok(Recording { stream, all, pending, meter })
}

impl Recording {
    /// Close the microphone. Returns the whole recording and the samples
    /// that arrived after the last chunk was handed on.
    pub fn stop(self) -> (Vec<f32>, Vec<f32>) {
        // The callback is gone once the stream is closed; what's left over
        // goes back with the whole recording.
        self.stream.close();
        let rest = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        let audio = std::mem::take(&mut *self.all.lock().unwrap_or_else(|e| e.into_inner()));
        (audio, rest)
    }
}

fn to_f32(data: &Data) -> Vec<f32> {
    match data.sample_format() {
        SampleFormat::F32 => data.as_slice::<f32>().map(<[f32]>::to_vec).unwrap_or_default(),
        SampleFormat::I16 => data.as_slice::<i16>().map(|s| s.iter().map(|&v| v as f32 / 32768.0).collect()).unwrap_or_default(),
        SampleFormat::I32 => data.as_slice::<i32>().map(|s| s.iter().map(|&v| v as f32 / 2_147_483_648.0).collect()).unwrap_or_default(),
        SampleFormat::U16 => {
            data.as_slice::<u16>().map(|s| s.iter().map(|&v| (v as f32 - 32768.0) / 32768.0).collect()).unwrap_or_default()
        }
        SampleFormat::I8 => data.as_slice::<i8>().map(|s| s.iter().map(|&v| v as f32 / 128.0).collect()).unwrap_or_default(),
        SampleFormat::U8 => data.as_slice::<u8>().map(|s| s.iter().map(|&v| (v as f32 - 128.0) / 128.0).collect()).unwrap_or_default(),
        SampleFormat::F64 => data.as_slice::<f64>().map(|s| s.iter().map(|&v| v as f32).collect()).unwrap_or_default(),
        _ => Vec::new(),
    }
}
