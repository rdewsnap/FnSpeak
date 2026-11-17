// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! How the tray app and the main window talk. They're two processes: the
//! window writes settings.json and posts a registered message to the tray's
//! hidden window; the tray writes status.json for the window to show.
//! Anything that needs more than a number, from the window or from a second
//! launch of FnSpeak.exe, goes as a `Request` in a WM_COPYDATA.

use crate::paths;
use crate::request::{self, Request};
use serde::{Deserialize, Serialize};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW, RegisterWindowMessageW, SendMessageTimeoutW, ASFW_ANY,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_COPYDATA,
};

/// The tray's hidden window class, this copy's own (paths::instance_tag).
pub fn tray_class() -> HSTRING {
    HSTRING::from(paths::instance_name("FnSpeakTray", "."))
}

/// A single-instance lock's name, this copy's own.
pub fn mutex_name(what: &str) -> HSTRING {
    HSTRING::from(paths::instance_name(&format!("Local\\FnSpeak.{what}"), "."))
}

/// Settings changed; read them again.
pub const SETTINGS_CHANGED: &str = "FnSpeak.SettingsChanged";
/// Load the speech model and cleanup again (a model arrived, Reload models).
pub const RELOAD_ENGINE: &str = "FnSpeak.ReloadEngine";
/// A word pack was turned on or off in the window (word-packs.json):
/// apply this PC's choices and sync them.
pub const WORD_PACKS_CHANGED: &str = "FnSpeak.WordPacksChanged";
/// History was cleared in the window: empty the menu's recent dictations.
pub const CLEAR_RECENTS: &str = "FnSpeak.ClearRecents";
/// Build the cleaner again (an API key was saved; it isn't in settings.json).
pub const RECONFIGURE_CLEANUP: &str = "FnSpeak.ReconfigureCleanup";
/// wParam 1: the hotkey recorder is listening, leave keys alone. 0: done.
pub const SUSPEND_HOTKEY: &str = "FnSpeak.SuspendHotkey";
/// A second copy was started: open the main window.
pub const SHOW: &str = "FnSpeak.Show";
/// Quit the tray app (`FnSpeak.exe --quit`).
pub const QUIT: &str = "FnSpeak.Quit";
/// Toggle pause from the window.
pub const TOGGLE_PAUSE: &str = "FnSpeak.TogglePause";

pub fn message(name: &str) -> u32 {
    unsafe { RegisterWindowMessageW(&HSTRING::from(name)) }
}

pub fn tray_window() -> Option<HWND> {
    unsafe { FindWindowW(&tray_class(), None) }.ok().filter(|h| !h.0.is_null())
}

/// Post a registered message to the tray. False if it isn't running.
pub fn tell_tray(name: &str, wparam: usize) -> bool {
    let Some(tray) = tray_window() else { return false };
    unsafe { PostMessageW(Some(tray), message(name), WPARAM(wparam), LPARAM(0)) }.is_ok()
}

/// Hand `request` to the tray. False if it isn't running or didn't take it.
/// WM_COPYDATA has to be sent rather than posted; the tray only queues the
/// request before answering, and a hung tray times out instead of hanging us.
pub fn send_request(request: &Request) -> bool {
    let Some(tray) = tray_window() else { return false };
    let bytes = request.encode();
    let data = COPYDATASTRUCT { dwData: request::MAGIC, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
    let mut pid = 0u32;
    let mut answer = 0usize;
    unsafe {
        GetWindowThreadProcessId(tray, Some(&mut pid));
        // Some requests bring a window of the tray's forward; let it.
        let _ = AllowSetForegroundWindow(pid);
        let sent = SendMessageTimeoutW(
            tray,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            2000,
            Some(&mut answer),
        );
        sent.0 != 0 && answer != 0
    }
}

/// The request in a WM_COPYDATA the tray received, if it's one of ours.
///
/// # Safety
/// `lparam` must be the lParam of a WM_COPYDATA being handled right now.
pub unsafe fn received_request(lparam: LPARAM) -> Option<Request> {
    let data = (lparam.0 as *const COPYDATASTRUCT).as_ref()?;
    if data.dwData != request::MAGIC || data.lpData.is_null() || data.cbData as usize > request::MAX_BYTES {
        return None;
    }
    Request::decode(std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize))
}

/// What the tray reports for the window to show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    /// `loading`, `ready` or `failed`.
    pub engine: String,
    pub message: String,
    pub cleanup_warning: Option<String>,
    /// The tray's process id, to tell a stale file from a live one.
    pub pid: u32,
    /// "Last: 410 ms (local:qwen)", as in the Mac's menu.
    pub last_dictation: Option<String>,
    /// The keyboard hook is in place.
    pub hook_installed: bool,
    /// Why the notes shortcut couldn't be registered, if it couldn't.
    pub notes_hotkey_problem: Option<String>,
    pub meeting: MeetingState,
    pub sync: SyncStatus,
    /// What happened to a sign-in the tray finished (from a fnspeak://signin
    /// link), for the Account tab.
    pub account_note: Option<AccountNote>,
    pub phone_link: PhoneLinkStatus,
    pub calendar: CalendarStatus,
}

/// What the calendars say, for Home, the Meetings tab and Connectors. Not
/// the addresses: those stay encrypted in the Keys folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalendarStatus {
    pub feeds: Vec<FeedStatus>,
    /// On now or within eight hours, three at most (UpcomingMeetings.meetings).
    pub upcoming: Vec<crate::calendar::Upcoming>,
    /// What's left of today (UpcomingMeetings.today).
    pub today: Vec<crate::calendar::Upcoming>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FeedStatus {
    pub id: String,
    /// The calendar's own name, from the feed.
    pub name: String,
    /// Events in the last and next month, when the last fetch worked.
    pub events: Option<usize>,
    pub error: Option<String>,
    /// When it was last fetched, Unix seconds.
    pub checked_at: Option<i64>,
}

/// Where the phone link is, for the iPhone tab. The window reads the
/// pairing key itself; it isn't written here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PhoneLinkStatus {
    /// `off`, `starting`, `listening` or `failed`.
    pub state: String,
    pub port: Option<u16>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AccountNote {
    pub text: String,
    pub error: bool,
    /// Goes up with each note, so the window can tell a new one.
    pub seq: u64,
}

/// Where sync is, for the Account tab (SyncEngine's published state).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncStatus {
    pub syncing: bool,
    /// When notes and meetings last synced, Unix seconds.
    pub last_synced: Option<i64>,
    pub last_error: Option<String>,
    /// Sync isn't part of the account's plan: what the server said about it.
    pub plan_note: Option<String>,
}

/// Where meetings are, for the dock and the Meetings page, which are
/// processes of their own. The tray records; they show and edit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MeetingState {
    /// `idle`, `setup`, `starting`, `recording` or `processing`.
    pub phase: String,
    /// The meeting being recorded or finished.
    pub id: Option<i64>,
    /// Its title, or the one the dock suggests while asking.
    pub title: String,
    /// When recording started, Unix seconds.
    pub started_at: Option<i64>,
    /// The meeting the dock shows once recording is over.
    pub finished_id: Option<i64>,
    pub error: Option<String>,
    /// Why the other side of the call isn't being recorded, when it isn't.
    pub system_audio_note: Option<String>,
    /// System audio will be recorded (the setup screen says so).
    pub system_audio: bool,
    /// The dock should be out of the edge rather than folded into it.
    pub dock_out: bool,
    /// The tab the tray last picked for the dock, and a count that goes up
    /// each time it picks one, so the dock can tell a new pick from an old.
    pub dock_tab: String,
    pub dock_tab_seq: u64,
    /// Meetings whose summary is being written again.
    pub summarizing: Vec<i64>,
    /// The last summary that couldn't be written: the meeting and why.
    pub summary_problem: Option<(i64, String)>,
    /// The meeting is for the calendar event on now, with these people.
    pub from_calendar: bool,
    pub participants: Vec<String>,
}

fn status_file() -> std::path::PathBuf {
    paths::data_dir().join("status.json")
}

pub fn write_status(status: &Status) {
    let _ = std::fs::create_dir_all(paths::data_dir());
    if let Ok(text) = serde_json::to_string(status) {
        let tmp = status_file().with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, status_file());
        }
    }
}

/// The tray's status, or None when it isn't running.
pub fn read_status() -> Option<Status> {
    tray_window()?;
    std::fs::read_to_string(status_file()).ok().and_then(|t| serde_json::from_str(&t).ok())
}

fn page_file() -> std::path::PathBuf {
    paths::data_dir().join("open-page")
}

/// The page a running window should switch to, taken once.
pub fn take_requested_page() -> Option<String> {
    let page = std::fs::read_to_string(page_file()).ok()?;
    let _ = std::fs::remove_file(page_file());
    Some(page.trim().to_string()).filter(|p| !p.is_empty())
}

/// Open the main window on `page`, or bring the open one forward and
/// switch it there.
pub fn open_window(page: &str) {
    let _ = std::fs::create_dir_all(paths::data_dir());
    let _ = std::fs::write(page_file(), page);
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if let Some(existing) = window_handle() {
        crate::ui::bring_forward(existing);
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut command = std::process::Command::new(exe);
    command.arg("--window").arg(page);
    {
        use std::os::windows::process::CommandExt;
        // Out of the tray's job, so quitting the tray doesn't close an open
        // window mid-edit.
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        command.creation_flags(CREATE_BREAKAWAY_FROM_JOB);
    }
    if let Err(e) = command.spawn() {
        log::error!("Couldn't open the main window: {e}");
    }
}

/// The meeting dock's window title.
pub fn dock_title() -> String {
    paths::instance_name("FnSpeak meeting", " ")
}

/// Start the meeting dock unless it's running. It follows the tray's
/// status from there, and closes itself when there's nothing to show.
pub fn open_dock() {
    if unsafe { FindWindowW(None, &HSTRING::from(dock_title())) }.is_ok_and(|h| !h.0.is_null()) {
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    // In the tray's job, unlike the main window: the dock is part of the
    // meeting, and goes when FnSpeak does.
    if let Err(e) = std::process::Command::new(exe).arg("--dock").spawn() {
        log::error!("Couldn't open the meeting dock: {e}");
    }
}

/// The main window's title: "FnSpeak", with the tag for a test copy.
pub fn window_title() -> String {
    paths::instance_name("FnSpeak", " ")
}

/// The main window, if one is open.
pub fn window_handle() -> Option<HWND> {
    unsafe { FindWindowW(None, &HSTRING::from(window_title())) }.ok().filter(|h| {
        !h.0.is_null()
            && !crate::win::class_name(*h).starts_with("FnSpeakTray")
            && crate::win::class_name(*h) != "FnSpeakPill"
            && crate::win::class_name(*h) != "FnSpeakCopyBar"
    })
}
