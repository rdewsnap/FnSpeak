// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The log file, %LOCALAPPDATA%\FnSpeak\Logs\fnspeak.log. The app's lines
//! and the core's go to the same place. It records what FnSpeak did and how
//! long it took, never what was said: dictated text is only ever logged at
//! debug level, and only its length.

use crate::paths;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

/// Started again from empty past this size.
const MAX_BYTES: u64 = 5 * 1024 * 1024;

struct FileLogger {
    file: Mutex<Option<File>>,
    process: &'static str,
}

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // The level lives in log's max level, so set_level changes it live.
        if metadata.level() > log::max_level() {
            return false;
        }
        // Our own crates only; the HTTP and audio libraries are chatty.
        let target = metadata.target();
        target.starts_with("fnspeak") || target.starts_with("FnSpeak")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let core = if record.target().starts_with("fnspeak_core") || record.target().starts_with("fnspeak_ffi") { " core:" } else { "" };
        let line = format!("{now} [{}] {}{core} {}\n", self.process, record.level(), record.args());
        if let Some(file) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.write_all(line.as_bytes());
        }
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        if let Some(file) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.flush();
        }
    }
}

fn level_from(name: &str) -> log::LevelFilter {
    match name {
        "error" => log::LevelFilter::Warn,
        "debug" => log::LevelFilter::Debug,
        _ => log::LevelFilter::Info,
    }
}

/// Start logging for this process. `process` tags each line, since the
/// tray app and the window share the file.
pub fn init(process: &'static str) {
    let dir = paths::logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("fnspeak.log");
    if process == "app" && std::fs::metadata(&path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("fnspeak.old.log"));
    }
    let file = OpenOptions::new().create(true).append(true).open(&path).ok();
    let configured = crate::config::Settings::load(&paths::settings_file()).log_level;
    let level = std::env::var("FNSPEAK_LOG").map(|l| level_from(&l)).unwrap_or_else(|_| level_from(&configured));
    let logger: &'static FileLogger = Box::leak(Box::new(FileLogger { file: Mutex::new(file), process }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
    // A panic is otherwise only on stderr, which nobody sees in a windowed
    // app. Log where it happened; the message is left out, since it can
    // quote what was dictated.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown".into());
        log::error!("panicked at {place}");
        log::logger().flush();
        previous(info);
    }));
}

/// Settings → Advanced → Log level changed: apply it now, as the Mac does.
/// FNSPEAK_LOG, when set, still wins.
pub fn set_level(name: &str) {
    if std::env::var_os("FNSPEAK_LOG").is_none() {
        log::set_max_level(level_from(name));
    }
}

pub fn path() -> std::path::PathBuf {
    paths::logs_dir().join("fnspeak.log")
}
