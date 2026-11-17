// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the PC plays, for the other side of a call: the Windows counterpart
//! of MeetingAudio's ScreenCaptureKit stream. WASAPI's process loopback
//! (Windows 10 2004 and later) records everything playing except FnSpeak
//! and its children, so the start and stop sounds stay out of the
//! transcript, as `excludesCurrentProcessAudio` keeps them out on the Mac.
//! Where that isn't available, the default speakers' plain loopback is
//! used, which does hear FnSpeak's sounds; the tray keeps quiet then.
//!
//! Loopback hands over nothing while nothing plays; capture.rs makes up
//! the silence. Each stream gets a thread that owns it, as in audio.rs.

use crate::audio::SAMPLE_RATE;
use crate::resample::{self, Resampler};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{implement, IUnknown, Interface, Ref, HRESULT};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, IAgileObject, IAgileObject_Impl, BLOB, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

pub struct Loopback {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// FnSpeak's own sounds are left out of the recording.
    pub excludes_own_sounds: bool,
}

impl Loopback {
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start recording what plays. `on_audio` gets 16 kHz mono on the capture
/// thread; `on_stopped` hears why, if capture stops by itself.
pub fn start(on_audio: impl FnMut(&[f32]) + Send + 'static, on_stopped: impl FnOnce(String) + Send + 'static) -> Result<Loopback, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = channel::<Result<bool, String>>();
    let thread_stop = stop.clone();
    let thread = std::thread::Builder::new()
        .name("system-audio".into())
        .spawn(move || run(on_audio, on_stopped, thread_stop, ready_tx))
        .map_err(|e| e.to_string())?;
    match ready_rx.recv_timeout(Duration::from_secs(8)) {
        Ok(Ok(excludes_own_sounds)) => Ok(Loopback { stop, thread: Some(thread), excludes_own_sounds }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            Err("system audio took too long to start".into())
        }
    }
}

fn run(
    mut on_audio: impl FnMut(&[f32]),
    on_stopped: impl FnOnce(String),
    stop: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<Result<bool, String>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = match ProcessLoopback::open() {
        Ok(capture) => {
            log::info!("System audio: everything playing but FnSpeak, at {} Hz, {} channel(s)", capture.rate, capture.channels);
            let _ = ready.send(Ok(true));
            capture.run(&mut on_audio, &stop)
        }
        Err(e) => {
            log::info!("System audio: process loopback unavailable ({e}); recording the speakers as they are");
            endpoint_loopback(&mut on_audio, &stop, &ready)
        }
    };
    if let Err(e) = result {
        if !stop.load(Ordering::Relaxed) {
            log::error!("System audio stopped: {e}");
            on_stopped(e);
        }
    }
    unsafe { CoUninitialize() };
}

/// Told when ActivateAudioInterfaceAsync is done. It has to be agile: the
/// call completes on a thread of Windows' choosing.
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Activated(SyncSender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _operation: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

impl IAgileObject_Impl for Activated_Impl {}

struct ProcessLoopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: windows::Win32::Foundation::HANDLE,
    rate: u32,
    channels: usize,
    float: bool,
}

/// mmreg.h's tag for 32-bit float samples.
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// The formats asked for, in order: what the mixer uses, then plain 16-bit
/// PCM, which every version that has process loopback takes.
const FORMATS: [(u16, u32, u16); 2] = [(WAVE_FORMAT_IEEE_FLOAT, 48_000, 32), (WAVE_FORMAT_PCM as u16, 44_100, 16)];

impl ProcessLoopback {
    fn open() -> Result<ProcessLoopback, String> {
        let mut last = String::new();
        for (tag, rate, bits) in FORMATS {
            let client = activate()?;
            let block = 2 * bits / 8;
            let format = WAVEFORMATEX {
                wFormatTag: tag,
                nChannels: 2,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * block as u32,
                nBlockAlign: block,
                wBitsPerSample: bits,
                cbSize: 0,
            };
            // 200 ms of buffer, in 100 ns units.
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
            match unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None) } {
                Ok(()) => return ProcessLoopback::start(client, rate, tag == WAVE_FORMAT_IEEE_FLOAT),
                Err(e) => last = e.message(),
            }
        }
        Err(format!("no format was accepted ({last})"))
    }

    fn start(client: IAudioClient, rate: u32, float: bool) -> Result<ProcessLoopback, String> {
        unsafe {
            let event = CreateEventW(None, false, false, None).map_err(|e| e.message())?;
            let opened = (|| -> windows::core::Result<IAudioCaptureClient> {
                client.SetEventHandle(event)?;
                let capture: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok(capture)
            })();
            match opened {
                Ok(capture) => Ok(ProcessLoopback { client, capture, event, rate, channels: 2, float }),
                Err(e) => {
                    let _ = CloseHandle(event);
                    Err(e.message())
                }
            }
        }
    }

    fn run(self, on_audio: &mut impl FnMut(&[f32]), stop: &AtomicBool) -> Result<(), String> {
        let mut resampler = Resampler::new(self.rate, SAMPLE_RATE);
        let result = (|| -> Result<(), String> {
            while !stop.load(Ordering::Relaxed) {
                // Woken for each packet; the timeout only lets a stop through.
                let woke = unsafe { WaitForSingleObject(self.event, 100) };
                if woke != WAIT_OBJECT_0 {
                    continue;
                }
                loop {
                    let packet = unsafe { self.capture.GetNextPacketSize() }.map_err(|e| e.message())?;
                    if packet == 0 {
                        break;
                    }
                    let samples = self.read()?;
                    let out = resampler.process(&resample::to_mono(&samples, self.channels));
                    if !out.is_empty() {
                        on_audio(&out);
                    }
                }
            }
            Ok(())
        })();
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
        result
    }

    /// One packet, as interleaved f32.
    fn read(&self) -> Result<Vec<f32>, String> {
        let mut data = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        unsafe { self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }.map_err(|e| e.message())?;
        let count = frames as usize * self.channels;
        let samples = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
            vec![0.0; count]
        } else if self.float {
            unsafe { std::slice::from_raw_parts(data as *const f32, count) }.to_vec()
        } else {
            unsafe { std::slice::from_raw_parts(data as *const i16, count) }.iter().map(|&s| s as f32 / 32768.0).collect()
        };
        unsafe { self.capture.ReleaseBuffer(frames) }.map_err(|e| e.message())?;
        Ok(samples)
    }
}

/// An audio client for everything playing except this process's tree.
fn activate() -> Result<IAudioClient, String> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // Its Drop would PropVariantClear the blob, which points at params.
    let mut blob = std::mem::ManuallyDrop::new(PROPVARIANT::default());
    unsafe {
        let inner = &mut *blob.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob =
            BLOB { cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: &params as *const _ as *mut u8 };
    }
    let (done_tx, done_rx): (SyncSender<()>, Receiver<()>) = sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(done_tx).into();
    let operation =
        unsafe { ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*blob), &handler) }
            .map_err(|e| e.message())?;
    done_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "activation didn't finish".to_string())?;
    let mut result = HRESULT(0);
    let mut client: Option<IUnknown> = None;
    unsafe { operation.GetActivateResult(&mut result, &mut client) }.map_err(|e| e.message())?;
    result.ok().map_err(|e| e.message())?;
    client.ok_or("no audio client")?.cast().map_err(|e| e.message())
}

/// The speakers' loopback stream, what it hears, and its errors.
type Endpoint = (cpal::Stream, Receiver<Vec<f32>>, Receiver<String>);

/// The default speakers' loopback through cpal, which hears FnSpeak too.
fn endpoint_loopback(
    on_audio: &mut impl FnMut(&[f32]),
    stop: &AtomicBool,
    ready: &std::sync::mpsc::Sender<Result<bool, String>>,
) -> Result<(), String> {
    let opened = (|| -> Result<Endpoint, String> {
        let device = cpal::default_host().default_output_device().ok_or("no speakers to record")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let (channels, rate) = (config.channels() as usize, config.sample_rate());
        log::info!("System audio: {device} at {rate} Hz, {channels} channel(s)");
        let (tx, rx) = channel::<Vec<f32>>();
        let (err_tx, err_rx) = channel::<String>();
        let mut resampler = Resampler::new(rate, SAMPLE_RATE);
        let stream = device
            .build_input_stream::<f32, _, _>(
                config.config(),
                move |data: &[f32], _| {
                    let out = resampler.process(&resample::to_mono(data, channels));
                    if !out.is_empty() {
                        let _ = tx.send(out);
                    }
                },
                move |e: cpal::Error| {
                    let _ = err_tx.send(e.to_string());
                },
                Some(Duration::from_secs(3)),
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((stream, rx, err_rx))
    })();
    let (stream, audio, errors) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Ok(());
        }
    };
    let _ = ready.send(Ok(false));
    while !stop.load(Ordering::Relaxed) {
        if let Ok(chunk) = audio.recv_timeout(Duration::from_millis(100)) {
            on_audio(&chunk);
        }
        if let Ok(e) = errors.try_recv() {
            drop(stream);
            return Err(e);
        }
    }
    drop(stream);
    Ok(())
}
