// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where things live, the Windows counterpart of ModelLocator.swift.
//!
//!   %APPDATA%\FnSpeak                settings and the databases (roams with the profile)
//!   %LOCALAPPDATA%\FnSpeak\Models    speech and cleanup models (big, so kept local)
//!   %LOCALAPPDATA%\FnSpeak\Logs      fnspeak.log
//!
//! FNSPEAK_DATA_DIR and FNSPEAK_MODELS_DIR move them, to keep a test run
//! away from your real history. A copy run with FNSPEAK_DATA_DIR also keeps
//! its logs in that folder and stays apart from the installed FnSpeak (see
//! `instance_tag`).

use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn data_dir() -> PathBuf {
    env_dir("FNSPEAK_DATA_DIR").unwrap_or_else(|| env_dir("APPDATA").unwrap_or_else(std::env::temp_dir).join("FnSpeak"))
}

fn local_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir).join("FnSpeak")
}

pub fn models_dir() -> PathBuf {
    env_dir("FNSPEAK_MODELS_DIR").unwrap_or_else(|| local_dir().join("Models"))
}

pub fn logs_dir() -> PathBuf {
    match env_dir("FNSPEAK_DATA_DIR") {
        Some(dir) => dir.join("Logs"),
        None => local_dir().join("Logs"),
    }
}

/// Empty for the installed FnSpeak. For a copy run with FNSPEAK_DATA_DIR,
/// a short tag from that folder, added to the names of its single-instance
/// locks, its tray window and its window titles: two copies on different
/// data then never hand each other links or "open the window", and can run
/// side by side (two test copies syncing, say).
pub fn instance_tag() -> String {
    match env_dir("FNSPEAK_DATA_DIR") {
        Some(dir) => {
            // FNV-1a: short, stable across runs, no dependency.
            let hash = dir.to_string_lossy().to_lowercase().bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
            format!("{hash:08x}")
        }
        None => String::new(),
    }
}

/// `base`, made this copy's own when it runs on a data folder of its own.
pub fn instance_name(base: &str, separator: &str) -> String {
    match instance_tag() {
        tag if tag.is_empty() => base.to_string(),
        tag => format!("{base}{separator}{tag}"),
    }
}

pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

/// The folder FnSpeak.exe is in.
pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

fn contents(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
    entries.sort();
    entries
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A Parakeet sherpa-onnx export: a folder with tokens.txt and an encoder.
pub fn parakeet_model() -> Option<PathBuf> {
    contents(&models_dir()).into_iter().find(|dir| name(dir).to_lowercase().contains("parakeet") && dir.join("tokens.txt").exists())
}

/// First `ggml-*.bin` Whisper model, preferring large-v3-turbo.
pub fn whisper_model() -> Option<PathBuf> {
    let files: Vec<PathBuf> = contents(&models_dir()).into_iter().filter(|f| name(f).starts_with("ggml-") && name(f).ends_with(".bin")).collect();
    files.iter().find(|f| name(f).contains("large-v3-turbo")).cloned().or_else(|| files.first().cloned())
}

/// Every GGUF in the models folder.
pub fn cleanup_model_candidates() -> Vec<PathBuf> {
    contents(&models_dir()).into_iter().filter(|f| name(f).to_lowercase().ends_with(".gguf")).collect()
}

/// A model trained for cleanup, under the app's current or former name.
pub fn is_fine_tune(path: &Path) -> bool {
    let n = name(path).to_lowercase();
    n.contains("fnspeak") || n.contains("fnspeak")
}

/// What "Automatic" picks: a FnSpeak fine-tune if present, else any GGUF.
pub fn automatic_cleanup_model() -> Option<PathBuf> {
    let files = cleanup_model_candidates();
    files.iter().find(|f| is_fine_tune(f)).cloned().or_else(|| files.first().cloned())
}

/// The cleanup model: the one chosen in settings, else the automatic one.
pub fn cleanup_model(chosen: &str) -> Option<PathBuf> {
    let files = cleanup_model_candidates();
    if !chosen.is_empty() {
        if let Some(f) = files.iter().find(|f| name(f) == chosen) {
            return Some(f.clone());
        }
    }
    automatic_cleanup_model()
}

/// The fast model for simple dictations, if one is chosen and still on disk.
pub fn fast_cleanup_model(chosen: &str, main: Option<&Path>) -> Option<PathBuf> {
    if chosen.is_empty() {
        return None;
    }
    cleanup_model_candidates().into_iter().find(|f| name(f) == chosen && Some(f.as_path()) != main)
}

/// The model meeting summaries are written with when the cleanup model is
/// cleanup-only: the largest general GGUF in the folder.
pub fn summary_model(main: Option<&Path>) -> Option<PathBuf> {
    let main = main?;
    if !is_fine_tune(main) {
        return None;
    }
    cleanup_model_candidates()
        .into_iter()
        .filter(|f| !is_fine_tune(f))
        .max_by_key(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0))
}

/// Where the app unpacks the llama.cpp release it downloads.
pub fn downloaded_llama_server_dir() -> PathBuf {
    models_dir().join("llama-server")
}

/// llama-server.exe: the one chosen in settings (an advanced override),
/// else one bundled next to FnSpeak.exe, else the one the app downloaded,
/// else one dropped in the models folder, else on PATH.
pub fn llama_server(chosen: &str) -> Option<PathBuf> {
    if !chosen.is_empty() && Path::new(chosen).is_file() {
        return Some(PathBuf::from(chosen));
    }
    let mut candidates = vec![
        exe_dir().join("llama").join("llama-server.exe"),
        exe_dir().join("llama-server.exe"),
        downloaded_llama_server_dir().join("llama-server.exe"),
        models_dir().join("llama-server.exe"),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join("llama-server.exe")));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// The word packs: FNSPEAK_WORDPACKS_DIR, the `wordpacks` folder next to
/// the exe, or the repo's wordpacks/packs when run from a build tree.
pub fn word_packs_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = env_dir("FNSPEAK_WORDPACKS_DIR") {
        candidates.push(dir);
    }
    candidates.push(exe_dir().join("wordpacks"));
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("wordpacks").join("packs"));
    candidates.into_iter().find(|d| d.is_dir())
}

/// The speaker-embedding model the Mac downloads, for meetings.
pub const SPEAKER_MODEL_NAME: &str = "3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx";

pub fn speaker_model() -> PathBuf {
    models_dir().join(SPEAKER_MODEL_NAME)
}

/// `C:\Users\me\…` written as `~\…`, the way the Mac shows paths.
pub fn tilde(path: &Path) -> String {
    let text = path.display().to_string();
    match std::env::var("USERPROFILE") {
        Ok(home) if !home.is_empty() && text.to_lowercase().starts_with(&home.to_lowercase()) => format!("~{}", &text[home.len()..]),
        _ => text,
    }
}
