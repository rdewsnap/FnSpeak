// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The start and stop sounds, from Windows' own Media folder, played at
//! the volume chosen in settings. The volume is applied to the samples, so
//! nothing about Windows' own volume or FnSpeak's mixer level is touched.

use crate::config::NO_SOUND;
use crate::resample::Resampler;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn media_path(name: &str) -> std::path::PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    std::path::Path::new(&windir).join("Media").join(format!("{name}.wav"))
}

/// Mono samples and their rate.
type Sound = Arc<(Vec<f32>, u32)>;

/// A sound, decoded once.
fn decoded(name: &str) -> Option<Sound> {
    static CACHE: OnceLock<Mutex<HashMap<String, Sound>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return Some(hit.clone());
    }
    let mut reader = hound::WavReader::open(media_path(name)).ok()?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().filter_map(Result::ok).map(|s| s as f32 / scale).collect()
        }
    };
    let mono = crate::resample::to_mono(&samples, spec.channels as usize);
    let entry = Arc::new((mono, spec.sample_rate));
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), entry.clone());
    Some(entry)
}

/// Play a sound by name without waiting for it.
pub fn play(name: &str, volume: f64) {
    if name.is_empty() || name == NO_SOUND || volume <= 0.0 {
        return;
    }
    let name = name.to_string();
    let _ = std::thread::Builder::new().name("sound".into()).spawn(move || {
        if let Err(e) = play_blocking(&name, volume as f32) {
            log::debug!("Sound {name} didn't play: {e}");
        }
    });
}

fn play_blocking(name: &str, volume: f32) -> Result<(), String> {
    let sound = decoded(name).ok_or("not found")?;
    let device = cpal::default_host().default_output_device().ok_or("no output device")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    let samples: Vec<f32> = Resampler::new(sound.1, rate).process(&sound.0).into_iter().map(|s| s * volume).collect();
    let seconds = samples.len() as f64 / rate as f64;
    let mut position = 0usize;
    let stream_config: cpal::StreamConfig = config.config();
    let stream = device
        .build_output_stream(
            stream_config,
            move |out: &mut [f32], _| {
                for frame in out.chunks_mut(channels) {
                    let value = samples.get(position).copied().unwrap_or(0.0);
                    position += 1;
                    for slot in frame {
                        *slot = value;
                    }
                }
            },
            |e| log::debug!("Sound stream error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    std::thread::sleep(Duration::from_secs_f64(seconds + 0.15));
    Ok(())
}
