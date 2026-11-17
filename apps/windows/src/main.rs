// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! FnSpeak for Windows.
//!
//! One exe, several modes:
//!   FnSpeak.exe                      the tray app: hotkey, microphone, pill, engine
//!   FnSpeak.exe --window [page]      the main window (Home, History, Settings…)
//!   FnSpeak.exe --dock               a meeting's dock, started by the tray
//!   FnSpeak.exe --transcribe a.wav   transcribe a file the way the app would
//!   FnSpeak.exe --list-devices       list microphones
//!   FnSpeak.exe --record-test 5      record from the chosen mic, report level and text
//!   FnSpeak.exe --inject-test "hi"   paste text with the app's own insert code
//!   FnSpeak.exe fnspeak://…          a link, handed to the running tray app
//!
//! The tray app is a plain Win32 message loop. The window is egui, in a
//! process of its own, so opening and closing it never disturbs the hotkey.

#![cfg_attr(windows, windows_subsystem = "windows")]
// The binary is called FnSpeak, so that's the exe name people see.
#![allow(non_snake_case)]

// Plain logic, tested on every platform. Elsewhere only the tests use it.
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod account;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod config;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod hotkey;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod integrations;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod links;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod mcp_setup;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod meetings;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod notes;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod phone;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod request;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod resample;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod sync;

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod calendar;
#[cfg(windows)]
mod cli;
#[cfg(windows)]
mod context;
#[cfg(windows)]
mod download;
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod hardware;
#[cfg(windows)]
mod insert;
#[cfg(windows)]
mod ipc;
#[cfg(windows)]
mod keyboard;
#[cfg(windows)]
mod logging;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod paths;
#[cfg(windows)]
mod scheme;
#[cfg(windows)]
mod secret;
#[cfg(windows)]
mod sounds;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("--window") | Some("--settings") => {
            logging::init("window");
            ui::run(args.get(1).cloned())
        }
        Some("--dock") => {
            logging::init("dock");
            ui::dock::run()
        }
        Some(flag) if cli::handles(flag) => cli::run(&args),
        // A fnspeak:// link: handed to the running tray, or this becomes it.
        Some(url) if links::is_link(url) => {
            logging::init("app");
            tray::run(Some(url.to_string()))
        }
        _ => {
            logging::init("app");
            tray::run(None)
        }
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("FnSpeak's Windows app only runs on Windows. The Mac app is in apps/mac.");
    std::process::exit(1);
}
