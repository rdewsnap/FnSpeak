// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Test hooks that run without the tray or the window, so a build can be
//! checked from a terminal. They use the same settings, models and code as
//! the app.

use crate::audio;
use crate::config::Settings;
use crate::engine;
use crate::insert;
use crate::paths;
use crate::resample::{self, Resampler};
use crate::win;
use fnspeak_ffi::Context;
use std::time::{Duration, Instant};

pub fn handles(flag: &str) -> bool {
    matches!(
        flag,
        "--transcribe"
            | "--list-devices"
            | "--record-test"
            | "--system-audio-test"
            | "--inject-test"
            | "--fetch-models"
            | "--test-connection"
            | "--quit"
            | "--help"
            | "-h"
            | "--version"
    )
}

pub fn run(args: &[String]) -> i32 {
    win::attach_console();
    crate::logging::init("cli");
    let result = match args[0].as_str() {
        "--transcribe" => {
            let files: Vec<&String> = args[1..].iter().take_while(|a| !a.starts_with("--")).collect();
            let repeat = flag_value(args, "--repeat").unwrap_or(1.0).max(1.0) as usize;
            if files.is_empty() {
                Err("usage: FnSpeak.exe --transcribe <file.wav>... [--batch] [--repeat N]".to_string())
            } else {
                transcribe(&files, args.iter().any(|a| a == "--batch"), repeat)
            }
        }
        "--list-devices" => {
            list_devices();
            Ok(())
        }
        "--record-test" => record_test(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5.0)),
        "--system-audio-test" => system_audio_test(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5.0)),
        "--inject-test" => {
            let text = args.get(1).cloned().unwrap_or_else(|| "Hello from FnSpeak.".into());
            let delay = flag_value(args, "--delay").unwrap_or(3.0);
            if args.iter().any(|a| a == "--foreground") {
                inject_foreground(&text, delay)
            } else {
                inject_self_test(&text)
            }
        }
        "--fetch-models" => fetch_models(&args[1..]),
        "--test-connection" => test_connection(),
        "--quit" => {
            if crate::ipc::tell_tray(crate::ipc::QUIT, 0) {
                println!("asked FnSpeak to quit");
                Ok(())
            } else {
                Err("FnSpeak isn't running".to_string())
            }
        }
        "--version" => {
            println!("FnSpeak {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            println!("{}", HELP);
            Ok(())
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

const HELP: &str = "FnSpeak for Windows

  FnSpeak.exe                          run the tray app
  FnSpeak.exe --window [page]          open the main window (home, history, dictation, cleanup, …)
  FnSpeak.exe --transcribe FILE.wav... transcribe WAV files the way the app would
              [--batch] [--repeat N]   (--batch: in one go; --repeat: each file N times)
  FnSpeak.exe --list-devices           list microphones
  FnSpeak.exe --system-audio-test 5    record what plays for a meeting, report level and sound
  FnSpeak.exe --record-test SECONDS    record from the chosen microphone, print level and transcript
  FnSpeak.exe --inject-test TEXT       paste TEXT into a test window with the app's insert code
              [--foreground --delay S] or into whatever window is in front after S seconds
  FnSpeak.exe --quit                   quit the running tray app
  FnSpeak.exe --test-connection        try the saved cloud cleanup provider and key, as Settings does
  FnSpeak.exe --fetch-models [speech whisper cleanup llama-server speakers | all]
                                       download models (speech when none are named;
                                       cleanup brings llama-server with it)";

fn fetch_models(names: &[String]) -> Result<(), String> {
    use crate::download::{self, Item, LlamaBuild, State};
    let mut items: Vec<Item> = if names.is_empty() {
        vec![Item::Parakeet]
    } else if names.iter().any(|n| n == "all") {
        vec![Item::Parakeet, Item::Whisper, Item::Speakers, Item::Cleanup]
    } else {
        names.iter().map(|n| Item::from_name(n).ok_or(format!("no model called {n}"))).collect::<Result<_, _>>()?
    };
    // The cleanup model is no use without something to run it.
    if items.contains(&Item::Cleanup) && !items.contains(&Item::LlamaServer) {
        items.push(Item::LlamaServer);
    }
    for item in items {
        if item.is_present() {
            println!("already have {}", item.title());
            continue;
        }
        if item == Item::LlamaServer {
            println!("llama.cpp {}, {} build", download::LLAMA_CPP_BUILD, LlamaBuild::for_this_pc().name());
        }
        println!("downloading {} ({}) from {}", item.title(), item.size(), item.source());
        download::fetch_blocking(item, |state| match state {
            State::Downloading(Some(f)) => println!("  {:.0}%", f * 100.0),
            State::Unpacking => println!("  unpacking"),
            _ => {}
        })?;
        println!("  done");
    }
    println!("models are in {}", paths::models_dir().display());
    Ok(())
}

/// Settings → Cleanup → Test connection, with the saved provider and key.
fn test_connection() -> Result<(), String> {
    let settings = Settings::load(&paths::settings_file());
    let key = crate::secret::read(&settings.cloud_provider).unwrap_or_default();
    let endpoint = if settings.cloud_provider == "custom" { settings.custom_base_url.as_str() } else { "its usual endpoint" };
    println!("testing {} at {endpoint} ({} key saved)", settings.cloud_provider, if key.is_empty() { "no" } else { "a" });
    let started = Instant::now();
    let result = crate::ui::settings::test_connection(&settings, key)
        .recv_timeout(Duration::from_secs(60))
        .map_err(|_| "no answer within a minute".to_string())?;
    println!("{} after {} ms", result.as_deref().unwrap_or_else(|e| e), started.elapsed().as_millis());
    result.map(|_| ())
}

fn flag_value(args: &[String], flag: &str) -> Option<f64> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok())
}

/// Any WAV hound reads, as 16 kHz mono.
fn read_wav(path: &str) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("couldn't read {path}: {e}"))?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().filter_map(Result::ok).map(|s| s as f32 / scale).collect()
        }
    };
    let mono = resample::to_mono(&samples, spec.channels as usize);
    Ok(Resampler::new(spec.sample_rate, audio::SAMPLE_RATE).process(&mono))
}

fn load_engine() -> Result<std::sync::Arc<fnspeak_ffi::FnSpeakEngine>, String> {
    // A Ctrl+C mid-run mustn't leave llama-server behind.
    win::join_kill_on_close_job();
    let settings = Settings::load(&paths::settings_file());
    println!("speech engine: {}  cleanup: {}  models: {}", settings.speech_engine, settings.mode, paths::models_dir().display());
    let started = Instant::now();
    let (engine, warning) = engine::load(&settings)?;
    println!("engine loaded in {} ms", started.elapsed().as_millis());
    if let Some(w) = warning {
        println!("note: {w}");
    }
    Ok(engine)
}

fn context() -> Context {
    Context {
        app_id: "notepad.exe".into(),
        app_name: "Notepad".into(),
        window_title: "Untitled - Notepad".into(),
        url: None,
        text_before: String::new(),
        style: None,
        screen_names: Vec::new(),
        text_after: String::new(),
        last_insert: None,
    }
}

fn print_dictation(d: &fnspeak_ffi::Dictation, wall: Duration) {
    println!("raw:     {}", d.raw);
    println!("cleaned: {}", d.text);
    if d.insert != d.text {
        println!("insert:  {:?}", d.insert);
    }
    println!(
        "timings: stt {} ms after the end ({} ms while it played), cleanup {} ms ({}), total {} ms, wall {} ms",
        d.stt_ms,
        d.stt_live_ms,
        d.cleanup_ms,
        d.cleaner.clone().unwrap_or_else(|| if d.skipped_cleanup { "nothing to clean up".into() } else { "no model".into() }),
        d.total_ms,
        wall.as_millis()
    );
}

/// Transcribe files with one engine, `repeat` times each, so the first run
/// (model just loaded) and the warm ones can be told apart. By default the
/// audio goes in in quarter-second chunks the way the microphone delivers
/// it, so the live path is what's tested.
fn transcribe(paths: &[&String], batch: bool, repeat: usize) -> Result<(), String> {
    let clips: Vec<(&String, Vec<f32>)> = paths.iter().map(|p| read_wav(p).map(|a| (*p, a))).collect::<Result<_, _>>()?;
    let engine = load_engine()?;
    for (path, audio) in &clips {
        for run in 1..=repeat {
            println!(
                "\n{path} (run {run}): {:.2} s at 16 kHz, peak level {:.2}",
                audio.len() as f32 / audio::SAMPLE_RATE as f32,
                resample::level(audio)
            );
            let started = Instant::now();
            let dictation = if batch {
                engine.dictate(audio.clone(), context()).map_err(|e| e.to_string())?
            } else {
                engine.begin_dictation(context()).map_err(|e| e.to_string())?;
                for chunk in audio.chunks(audio::CHUNK_SAMPLES) {
                    engine.push_audio(chunk.to_vec()).map_err(|e| e.to_string())?;
                }
                engine.finish_dictation().map_err(|e| e.to_string())?
            };
            print_dictation(&dictation, started.elapsed());
        }
    }
    engine.shutdown();
    Ok(())
}

fn list_devices() {
    let settings = Settings::load(&paths::settings_file());
    let default = audio::default_input_name();
    println!("Microphones (* is the Windows default, > is the one FnSpeak uses):");
    for input in audio::inputs() {
        let chosen = if settings.microphone_id == input.id || (settings.microphone_id.is_empty() && Some(&input.name) == default.as_ref()) {
            ">"
        } else {
            " "
        };
        let star = if Some(&input.name) == default.as_ref() { "*" } else { " " };
        println!(" {chosen}{star} {}\n      id: {}", input.name, input.id);
    }
}

/// Record what plays, as a meeting does, and say how loud it was and how
/// much arrived: loopback sends nothing while nothing plays.
fn system_audio_test(seconds: f64) -> Result<(), String> {
    use std::sync::{Arc, Mutex};
    let heard = Arc::new(Mutex::new((0usize, 0f32)));
    let sink = heard.clone();
    let loopback = crate::meetings::loopback::start(
        move |chunk| {
            let mut h = sink.lock().unwrap_or_else(|e| e.into_inner());
            h.0 += chunk.len();
            h.1 = h.1.max(chunk.iter().fold(0f32, |m, s| m.max(s.abs())));
        },
        |e| eprintln!("system audio stopped: {e}"),
    )?;
    println!(
        "recording {seconds:.1} s of system audio ({})…",
        if loopback.excludes_own_sounds { "FnSpeak's own sounds left out" } else { "FnSpeak's own sounds included" }
    );
    std::thread::sleep(Duration::from_secs_f64(seconds));
    loopback.stop();
    let (samples, peak) = *heard.lock().unwrap_or_else(|e| e.into_inner());
    println!("{:.1} s of audio arrived in {seconds:.1} s, peak {peak:.3}", samples as f64 / audio::SAMPLE_RATE as f64);
    Ok(())
}

fn record_test(seconds: f64) -> Result<(), String> {
    let settings = Settings::load(&paths::settings_file());
    println!(
        "recording {seconds:.1} s from {}…",
        if settings.microphone_id.is_empty() { "the Windows default microphone" } else { &settings.microphone_id }
    );
    let recording = audio::start(&settings.microphone_id, |_| {}, |e| eprintln!("microphone error: {e}"))?;
    let meter = recording.meter.clone();
    let started = Instant::now();
    while started.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(Duration::from_millis(250));
        let bars = (meter.level() * 30.0) as usize;
        println!("  level {:.2} {}", meter.level(), "#".repeat(bars));
    }
    let (audio_data, _) = recording.stop();
    println!(
        "captured {:.2} s, peak level {:.2}, RMS {:.4} (silence is under {:.4})",
        audio_data.len() as f32 / audio::SAMPLE_RATE as f32,
        meter.peak(),
        resample::rms(&audio_data),
        0.004
    );
    if audio_data.len() < 4_800 {
        return Err("too short to transcribe".into());
    }
    let engine = load_engine()?;
    let started = Instant::now();
    let d = engine.dictate(audio_data, context()).map_err(|e| e.to_string())?;
    print_dictation(&d, started.elapsed());
    engine.shutdown();
    Ok(())
}

fn inject_foreground(text: &str, delay: f64) -> Result<(), String> {
    println!("pasting into the window in front in {delay:.1} s…");
    std::thread::sleep(Duration::from_secs_f64(delay));
    let front = crate::context::foreground();
    println!("target: {} ({}) \"{}\"", front.app_name, front.app_id, front.window_title);
    let outcome = insert::insert_text(text, insert::Method::Paste, false);
    println!("outcome: {outcome:?}");
    Ok(())
}

/// Paste into a window of our own with a plain edit control, then read the
/// control back and check the clipboard was put back as it was.
fn inject_self_test(text: &str) -> Result<(), String> {
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::*;

    let original = "FnSpeak clipboard check";
    if insert::copy_text(original) != insert::Outcome::Copied {
        return Err("couldn't set up the clipboard".into());
    }
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let window = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("#32770"),
            w!("FnSpeak paste test"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            520,
            240,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
            10,
            10,
            480,
            160,
            Some(window),
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        // A process started from a terminal in the background isn't allowed
        // to take the foreground; joining the current foreground thread's
        // input makes it so.
        let front_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, front_thread, true);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(Some(edit));
        let _ = AttachThreadInput(me, front_thread, false);

        let edit_value = edit.0 as isize;
        let text_owned = text.to_string();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let front_is_ours = win::foreground().0 as isize != 0 && win::window_text(win::foreground()) == "FnSpeak paste test";
            let outcome = insert::insert_text(&text_owned, insert::Method::Paste, false);
            // The clipboard goes back 0.6 s after the paste.
            std::thread::sleep(Duration::from_millis(900));
            let edit = HWND(edit_value as *mut _);
            let mut buf = vec![0u16; 4096];
            let n = SendMessageW(edit, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0 as usize;
            let got = String::from_utf16_lossy(&buf[..n]);
            let _ = PostMessageW(Some(GetParent(edit).unwrap_or_default()), WM_CLOSE, WPARAM(0), LPARAM(0));
            (front_is_ours, outcome, got)
        });
        let mut msg = MSG::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_CLOSE || (msg.hwnd == window && msg.message == WM_SYSCOMMAND) {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if worker.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let (front_is_ours, outcome, got) = worker.join().map_err(|_| "the paste thread panicked")?;
        let _ = DestroyWindow(window);
        let clipboard_after = read_clipboard_text();
        println!("test window had focus: {front_is_ours}");
        println!("outcome: {outcome:?}");
        println!("edit control now says: {got:?}");
        println!("clipboard put back: {}", clipboard_after.as_deref() == Some(original));
        if got.replace("\r\n", "\n") == text && clipboard_after.as_deref() == Some(original) {
            println!("PASS");
            Ok(())
        } else {
            Err("the text didn't arrive, or the clipboard wasn't restored".into())
        }
    }
}

fn read_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(13).ok().and_then(|h| {
            let ptr = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(HGLOBAL(h.0));
            Some(s)
        });
        let _ = CloseClipboard();
        text
    }
}
