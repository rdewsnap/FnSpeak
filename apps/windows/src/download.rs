//! Downloads the models FnSpeak needs into the models folder, the Windows
//! counterpart of ModelDownloader.swift. Nothing is fetched until the user
//! asks. A download goes to `<name>.part` first and picks up where it left
//! off if it was interrupted, so a dropped connection doesn't cost the
//! whole 650 MB again.

use crate::paths;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Whisper,
    Cleanup,
    Parakeet,
    Speakers,
    /// The general model, for meeting summaries when the cleanup model is
    /// cleanup-only. The same file the cleanup download fetches.
    General,
}

impl Item {
    pub fn from_name(name: &str) -> Option<Item> {
        match name {
            "whisper" => Some(Item::Whisper),
            "cleanup" => Some(Item::Cleanup),
            "parakeet" => Some(Item::Parakeet),
            "speakers" => Some(Item::Speakers),
            "general" => Some(Item::General),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Item::Whisper => "whisper",
            Item::Cleanup => "cleanup",
            Item::Parakeet => "parakeet",
            Item::Speakers => "speakers",
            Item::General => "general",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Item::Whisper => "Speech model (Whisper large-v3-turbo)",
            Item::Cleanup => "Cleanup model (Qwen3 4B)",
            Item::Parakeet => "Speech model (Parakeet)",
            Item::Speakers => "Speaker model (CAM++)",
            Item::General => "Summary model (Qwen3 4B)",
        }
    }

    /// Shown next to the button, so nobody starts 2.5 GB by accident.
    pub fn size(self) -> &'static str {
        match self {
            Item::Whisper => "550 MB",
            Item::Cleanup | Item::General => "2.5 GB",
            Item::Parakeet => "650 MB",
            Item::Speakers => "28 MB",
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Item::Whisper | Item::Cleanup | Item::General => "huggingface.co",
            Item::Parakeet | Item::Speakers => "github.com",
        }
    }

    pub fn url(self) -> String {
        match self {
            Item::Whisper => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin".into(),
            Item::Cleanup | Item::General => "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/main/Qwen3-4B-Instruct-2507-Q4_K_M.gguf".into(),
            Item::Parakeet => "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2".into(),
            // "recongition" is how the release tag is spelled upstream.
            Item::Speakers => format!("https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/{}", paths::SPEAKER_MODEL_NAME),
        }
    }

    /// What the download is saved as in the models folder.
    pub fn file_name(self) -> &'static str {
        match self {
            Item::Whisper => "ggml-large-v3-turbo-q5_0.bin",
            Item::Cleanup | Item::General => "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
            Item::Parakeet => "parakeet.tar.bz2",
            Item::Speakers => paths::SPEAKER_MODEL_NAME,
        }
    }

    /// Whether a usable model of this kind is already on disk.
    pub fn is_present(self) -> bool {
        match self {
            Item::Whisper => paths::whisper_model().is_some(),
            Item::Cleanup => !paths::cleanup_model_candidates().is_empty(),
            Item::Parakeet => paths::parakeet_model().is_some(),
            Item::Speakers => paths::speaker_model().exists(),
            Item::General => paths::models_dir().join(Item::Cleanup.file_name()).exists(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    /// 0…1, or None while the size isn't known yet.
    Downloading(Option<f64>),
    Unpacking,
    Failed(String),
    Done,
}

/// A running download, shared with whoever shows its progress.
#[derive(Clone)]
pub struct Task {
    pub state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
}

impl Task {
    pub fn state(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Start downloading on a thread of its own.
pub fn start(item: Item, on_done: impl FnOnce(Item, bool) + Send + 'static) -> Task {
    let task = Task { state: Arc::new(Mutex::new(State::Downloading(None))), cancel: Arc::new(AtomicBool::new(false)) };
    let worker = task.clone();
    std::thread::Builder::new()
        .name(format!("download-{}", item.key()))
        .spawn(move || {
            log::info!("Downloading {} model from {}", item.key(), item.source());
            let result = fetch(item, &worker);
            let ok = result.is_ok();
            let set = |s: State| *worker.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
            match result {
                Ok(()) => {
                    log::info!("Downloaded {} model", item.key());
                    set(State::Done);
                }
                Err(e) if worker.cancel.load(Ordering::Relaxed) => {
                    log::info!("Download of {} model cancelled", item.key());
                    let _ = e;
                    set(State::Idle);
                }
                Err(e) => {
                    log::error!("Downloading {} model failed: {e}", item.key());
                    set(State::Failed(e));
                }
            }
            on_done(item, ok);
        })
        .expect("download thread");
    task
}

/// Download in the calling thread, for the CLI.
pub fn fetch_blocking(item: Item, report: impl Fn(&State)) -> Result<(), String> {
    let task = Task { state: Arc::new(Mutex::new(State::Downloading(None))), cancel: Arc::new(AtomicBool::new(false)) };
    let watcher = task.clone();
    let handle = std::thread::spawn(move || fetch(item, &watcher));
    let mut last = State::Idle;
    while !handle.is_finished() {
        let now = task.state();
        if now != last {
            report(&now);
            last = now;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    handle.join().map_err(|_| "the download thread panicked".to_string())?
}

fn fetch(item: Item, task: &Task) -> Result<(), String> {
    let folder = paths::models_dir();
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let destination = folder.join(item.file_name());
    let part = folder.join(format!("{}.part", item.file_name()));
    download_to(&item.url(), &part, task)?;
    let _ = std::fs::remove_file(&destination);
    std::fs::rename(&part, &destination).map_err(|e| e.to_string())?;
    if item == Item::Parakeet {
        *task.state.lock().unwrap_or_else(|e| e.into_inner()) = State::Unpacking;
        let unpacked = unpack_parakeet(&destination, &folder);
        let _ = std::fs::remove_file(&destination);
        unpacked?;
    }
    Ok(())
}

fn download_to(url: &str, part: &Path, task: &Task) -> Result<(), String> {
    let have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(None)
        .user_agent(concat!("FnSpeak/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut request = client.get(url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let mut response = request.send().map_err(|e| format!("Couldn't reach {}: {e}", host(url)))?;
    let status = response.status();
    // 206 picks up where the .part left off; 200 means start again.
    let resuming = status.as_u16() == 206;
    if !status.is_success() {
        if status.as_u16() == 416 && have > 0 {
            // The .part is already complete.
            return Ok(());
        }
        return Err(format!("The server answered {}.", status.as_u16()));
    }
    let total = response.content_length().map(|len| if resuming { len + have } else { len });
    let mut file = std::fs::OpenOptions::new().create(true).append(resuming).write(true).truncate(!resuming).open(part).map_err(|e| e.to_string())?;
    let mut written = if resuming { have } else { 0 };
    let mut buffer = vec![0u8; 256 * 1024];
    let mut shown = -1.0;
    loop {
        if task.cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let n = response.read(&mut buffer).map_err(|e| format!("The download stopped: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        written += n as u64;
        let fraction = total.map(|t| written as f64 / t as f64);
        // Publishing every chunk would redraw far too often.
        if fraction.map(|f| f - shown >= 0.005).unwrap_or(true) {
            shown = fraction.unwrap_or(shown);
            *task.state.lock().unwrap_or_else(|e| e.into_inner()) = State::Downloading(fraction);
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    if let Some(total) = total {
        if written < total {
            return Err("The download ended early. Try again to pick up where it left off.".into());
        }
    }
    Ok(())
}

fn host(url: &str) -> &str {
    url.split("//").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url)
}

/// Parakeet comes as an archive of a folder; unpack it next to the others
/// as `parakeet-tdt-0.6b-v2`.
pub fn unpack_parakeet(archive: &Path, folder: &Path) -> Result<(), String> {
    let scratch = folder.join("parakeet-unpack");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
        let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(file)));
        tar.unpack(&scratch).map_err(|_| "Couldn't unpack the download.".to_string())?;
        let inner: PathBuf = std::fs::read_dir(&scratch)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.is_dir())
            .ok_or("Couldn't unpack the download.")?;
        if !inner.join("tokens.txt").exists() {
            return Err("The download doesn't look like a Parakeet model.".into());
        }
        let destination = folder.join("parakeet-tdt-0.6b-v2");
        let _ = std::fs::remove_dir_all(&destination);
        std::fs::rename(&inner, &destination).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
}
