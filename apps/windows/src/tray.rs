// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The tray app: the notification-area icon and its menu, and the dictation
//! flow from AppDelegate.swift. Everything here runs on the main thread's
//! Win32 message loop. The hook, the microphone, the engine, UI Automation
//! and inserting each have threads of their own and report back by posting
//! messages, so nothing here waits on them for long.

use crate::account::session::{self, SignedIn};
use crate::config::Settings;
use crate::context::{self, Target};
use crate::engine::{self, Event, Job, Status, Worker};
use crate::hotkey::{self, Action, Config};
use crate::insert::{self, Method, Outcome};
use crate::links::{self, Link};
use crate::meetings::controller::{self as meeting, Controller as Meetings};
use crate::meetings::detector::CallCheck;
use crate::meetings::phase::MenuItem as MeetingItem;
use crate::notes::bar::{self, NotesBar, Phase as BarPhase};
use crate::notes::store::Store;
use crate::overlay::{self, CopyBar, Look, NoteState, Pill, Prompt, State};
use crate::phone::link::{self as phone, PhoneLink};
use crate::phone::protocol::{self as phone_protocol, Request as PhoneRequest};
use crate::request::Request;
use crate::sync::runner::{self as sync, Runner};
use crate::{audio, calendar, integrations, ipc, keyboard, paths, scheme, sounds, win};
use fnspeak_core::notes::NoteSource;
use fnspeak_ffi::{Context, Dictation};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 40;
const WM_ENGINE: u32 = WM_APP + 41;
const WM_INSERTED: u32 = WM_APP + 42;
const WM_MIC_ERROR: u32 = WM_APP + 43;
const WM_REQUEST: u32 = WM_APP + 44;

// Power and tray-icon notifications, from WinUser.h and shellapi.h.
const PBT_APMSUSPEND: u32 = 0x4;
const PBT_APMRESUMESUSPEND: u32 = 0x7;
const PBT_APMRESUMEAUTOMATIC: u32 = 0x12;
const NIN_SELECT_: u32 = WM_USER;
const NIN_KEYSELECT_: u32 = WM_USER + 1;
const NIN_BALLOONUSERCLICK_: u32 = WM_USER + 5;

const TIMER_LEVEL: usize = 10;
const TIMER_WATCH: usize = 11;
/// Search a moment after the notes bar's text stops changing.
const TIMER_BAR_SEARCH: usize = 12;
/// Put the bar away a moment after "Saved".
const TIMER_BAR_SAVED: usize = 13;
/// Keep the bar's microphone button in step with dictation.
const TIMER_BAR_MIC: usize = 14;
/// Look for a call to offer to record, every ten seconds as on the Mac.
const TIMER_DETECT: usize = 15;
/// Sync every minute while signed in, as SyncEngine does.
const TIMER_SYNC: usize = 16;
/// Look for changes to notes.db (from the window, a link, an AI tool) to sync.
const TIMER_SYNC_WATCH: usize = 17;
/// Work out what's on the calendar now, every minute as UpcomingMeetings does.
const TIMER_CALENDAR: usize = 18;
/// Fetch the calendars again.
const TIMER_CALENDAR_FETCH: usize = 19;

/// RegisterHotKey's id for the notes shortcut.
const NOTES_HOTKEY: i32 = 1;

// Menu commands.
const CMD_OPEN: usize = 100;
const CMD_SETTINGS: usize = 101;
const CMD_HISTORY: usize = 102;
const CMD_PAUSE: usize = 103;
const CMD_QUIT: usize = 104;
const CMD_ACCOUNT: usize = 105;
const CMD_CLEAR_RECENTS: usize = 106;
const CMD_NEW_NOTE: usize = 107;
const CMD_NOTES: usize = 108;
const CMD_SAVE_LAST: usize = 109;
const CMD_MEETING: usize = 111;
const CMD_MEETINGS: usize = 112;
const CMD_JOIN_RECORD: usize = 113;
const CMD_JOIN: usize = 114;
const CMD_MODE: usize = 120; // + index
const CMD_RECENT: usize = 200; // + index

/// Under ~0.3 s there's nothing to transcribe.
const MIN_SAMPLES: usize = 4_800;
const MODES: [(&str, &str); 4] = [("local", "Local cleanup"), ("cloud", "Cloud cleanup"), ("filterOnly", "Filter only"), ("raw", "Raw")];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Idle,
    Listening,
    Processing,
}

/// A dictation between release and insert.
struct Pending {
    context: Context,
    app_pid: u32,
    started_target: Arc<Mutex<Target>>,
    released: Instant,
}

/// A dictation in the menu's recent list.
struct Recent {
    id: u64,
    text: String,
}

/// What was last inserted, for swap-to-raw.
struct LastInsert {
    text: String,
    raw: String,
    pid: u32,
}

struct App {
    window: HWND,
    settings: Settings,
    worker: Worker,
    status: Status,
    pill: Box<Pill>,
    bar: Box<CopyBar>,
    phase: Phase,
    recording: Option<audio::Recording>,
    /// The context and focus of the dictation being recorded.
    current: Option<Pending>,
    pending: HashMap<u64, Pending>,
    next_id: u64,
    heard_speech: bool,
    silent_since: Option<Instant>,
    last_insert: Option<LastInsert>,
    last_dictation: Option<String>,
    recent: VecDeque<Recent>,
    next_recent: u64,
    /// Recent dictations already kept as notes, so none is saved twice.
    saved_dictations: HashSet<u64>,
    learned: Vec<(String, String)>,
    /// notes.db, for the notes FnSpeak saves from here.
    notes: Option<Store>,
    notes_bar: Box<NotesBar>,
    /// The notes shortcut as registered, so it's only redone when it changes.
    notes_hotkey: Option<crate::config::Hotkey>,
    notes_hotkey_problem: Option<String>,
    /// Links that arrived while the engine was loading.
    waiting_links: Vec<String>,
    meetings: Meetings,
    sync: Runner,
    sync_status: ipc::SyncStatus,
    /// notes.db as last seen, and when it was seen to change.
    notes_stamp: Option<(u64, std::time::SystemTime, u64, std::time::SystemTime)>,
    notes_changed_at: Option<Instant>,
    synced_once: bool,
    account_note: Option<ipc::AccountNote>,
    phone: PhoneLink,
    calendars: calendar::feeds::Runner,
    /// Each calendar's events from its last good fetch, by feed id.
    calendar_sources: HashMap<String, calendar::Source>,
    calendar_status: HashMap<String, ipc::FeedStatus>,
    calendar_upcoming: Vec<calendar::Upcoming>,
    calendar_today: Vec<calendar::Upcoming>,
    /// Meetings the pill offered and was told "not this one" (or took up).
    dismissed_prompts: HashSet<String>,
    /// Calendar events already offered as a call, so each is offered once.
    suggested_events: HashSet<String>,
    /// The calendar meeting the pill is offering now.
    prompt_meeting: Option<calendar::Upcoming>,
    icon_added: bool,
    taskbar_created: u32,
    msg_settings: u32,
    msg_reload: u32,
    msg_word_packs: u32,
    msg_reconfigure: u32,
    msg_clear_recents: u32,
    msg_suspend: u32,
    msg_show: u32,
    msg_pause: u32,
    msg_quit: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// Events from other threads, drained on WM_ENGINE / WM_INSERTED.
fn inbox() -> &'static Mutex<VecDeque<Inbox>> {
    static INBOX: OnceLock<Mutex<VecDeque<Inbox>>> = OnceLock::new();
    INBOX.get_or_init(Default::default)
}

enum Inbox {
    Engine(Event),
    Inserted {
        outcome: Outcome,
        text: String,
        raw: String,
        recent: String,
        pid: u32,
        watch: bool,
        copy_bar: bool,
    },
    /// From the window or a second launch, by WM_COPYDATA.
    Request(Request),
    /// From a meeting's audio threads.
    Meeting(meeting::Notice),
    /// From the sync thread.
    Sync(sync::Report),
    /// A sign-in the browser handed back, finished off this thread.
    SignedIn(Result<Option<SignedIn>, String>),
    /// From the phone link's threads.
    Phone(phone::Notice),
    /// From the calendar fetcher.
    Calendars(Vec<calendar::feeds::Fetched>),
}

fn post_inbox(window: isize, item: Inbox, msg: u32) {
    inbox().lock().unwrap_or_else(|e| e.into_inner()).push_back(item);
    unsafe {
        let _ = PostMessageW(Some(HWND(window as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

fn hotkey_config(s: &Settings) -> Config {
    Config { hotkey: s.hotkey(), style: hotkey::Style::from_name(&s.trigger_style), escape_cancels: s.escape_cancels, keep: s.keep_hotkey }
}

fn look(s: &Settings) -> Look {
    Look { position: s.overlay_position.clone(), size: s.overlay_size.clone(), show_when_idle: s.show_pill_when_idle }
}

/// Hand a link to the tray that's already running. It may still be starting
/// (two links clicked at once), so give its window a moment to appear.
fn forward_link(url: String) -> i32 {
    let request = Request::Link { url };
    for _ in 0..50 {
        if ipc::send_request(&request) {
            return 0;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    log::error!("Couldn't hand a link to FnSpeak: it didn't answer");
    1
}

/// Run the tray app. `link` is a fnspeak:// link it was started with.
pub fn run(link: Option<String>) -> i32 {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // One tray app at a time. A second launch opens the window instead, or
    // hands over the link it was given.
    let mutex = unsafe { CreateMutexW(None, true, &ipc::mutex_name("Tray")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Some(url) = link {
            log::info!("FnSpeak is already running; handing it a link");
            return forward_link(url);
        }
        log::info!("FnSpeak is already running; opening its window");
        ipc::tell_tray(ipc::SHOW, 0);
        return 0;
    }
    win::join_kill_on_close_job();
    log::info!("FnSpeak {} starting", env!("CARGO_PKG_VERSION"));

    let window = match create_window() {
        Some(w) => w,
        None => {
            log::error!("Couldn't create the tray window");
            return 1;
        }
    };
    let mut settings = Settings::load(&paths::settings_file());
    // Pause lasts until FnSpeak quits, as on the Mac, so one forgotten
    // weeks ago can't leave the hotkey dead.
    if settings.paused {
        settings.paused = false;
        if let Err(e) = settings.save(&paths::settings_file()) {
            log::error!("Couldn't save settings: {e}");
        }
    }
    let window_value = window.0 as isize;
    let worker = Worker::spawn(move |event| post_inbox(window_value, Inbox::Engine(event), WM_ENGINE));
    let shared = keyboard::shared();
    shared.paused.store(settings.paused, Ordering::Relaxed);
    keyboard::start(window, hotkey_config(&settings));
    let pill = Pill::new(window, look(&settings));
    let bar = CopyBar::new(window);
    let notes_bar = NotesBar::new(window);
    unsafe {
        let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
    }
    let mut app = App {
        window,
        status: Status::Loading,
        pill,
        bar,
        phase: Phase::Idle,
        recording: None,
        current: None,
        pending: HashMap::new(),
        next_id: 1,
        heard_speech: false,
        silent_since: None,
        last_insert: None,
        last_dictation: None,
        recent: VecDeque::new(),
        next_recent: 1,
        saved_dictations: HashSet::new(),
        learned: Vec::new(),
        notes: Store::open(),
        notes_bar,
        notes_hotkey: None,
        notes_hotkey_problem: None,
        waiting_links: Vec::new(),
        meetings: Meetings::new(worker.clone(), Arc::new(move |notice| post_inbox(window_value, Inbox::Meeting(notice), WM_ENGINE))),
        sync: Runner::spawn(worker.clone(), move |report| post_inbox(window_value, Inbox::Sync(report), WM_ENGINE)),
        sync_status: ipc::SyncStatus::default(),
        notes_stamp: None,
        notes_changed_at: None,
        synced_once: false,
        account_note: None,
        phone: PhoneLink::new(Arc::new(move |notice| post_inbox(window_value, Inbox::Phone(notice), WM_ENGINE))),
        calendars: calendar::feeds::Runner::spawn(move |fetched| post_inbox(window_value, Inbox::Calendars(fetched), WM_ENGINE)),
        calendar_sources: HashMap::new(),
        calendar_status: HashMap::new(),
        calendar_upcoming: Vec::new(),
        calendar_today: Vec::new(),
        dismissed_prompts: HashSet::new(),
        suggested_events: HashSet::new(),
        prompt_meeting: None,
        icon_added: false,
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        msg_settings: ipc::message(ipc::SETTINGS_CHANGED),
        msg_reload: ipc::message(ipc::RELOAD_ENGINE),
        msg_word_packs: ipc::message(ipc::WORD_PACKS_CHANGED),
        msg_reconfigure: ipc::message(ipc::RECONFIGURE_CLEANUP),
        msg_clear_recents: ipc::message(ipc::CLEAR_RECENTS),
        msg_suspend: ipc::message(ipc::SUSPEND_HOTKEY),
        msg_show: ipc::message(ipc::SHOW),
        msg_pause: ipc::message(ipc::TOGGLE_PAUSE),
        msg_quit: ipc::message(ipc::QUIT),
        worker,
        settings,
    };
    app.update_icon();
    app.register_notes_hotkey();
    // Listening starts with the engine loading, as on the Mac; a phone that
    // calls meanwhile is told to try again in a minute.
    app.phone.set_enabled(app.settings.phone_link_enabled);
    // Old meetings are removed at launch, as on the Mac.
    meeting::purge_old(app.settings.meeting_retention_days);
    unsafe {
        SetTimer(Some(window), TIMER_DETECT, 10_000, None);
        SetTimer(Some(window), TIMER_SYNC, sync::INTERVAL.as_millis() as u32, None);
        SetTimer(Some(window), TIMER_SYNC_WATCH, 1000, None);
        SetTimer(Some(window), TIMER_CALENDAR, 60_000, None);
        SetTimer(Some(window), TIMER_CALENDAR_FETCH, calendar::feeds::FETCH_EVERY.as_millis() as u32, None);
    }
    app.fetch_calendars();
    app.write_status();
    // Engine start-up runs on its own threads; the tray is usable at once.
    app.worker.send(Job::Load(Box::new(app.settings.clone())));
    let first_run = !app.settings.onboarded;
    APP.with(|a| *a.borrow_mut() = Some(app));
    // A test copy on a data folder of its own leaves fnspeak:// links to
    // the installed FnSpeak.
    if paths::instance_tag().is_empty() {
        scheme::register();
    } else {
        log::info!("Running on a data folder of its own; fnspeak:// links stay with the installed FnSpeak");
    }
    if first_run {
        ipc::open_window("onboarding");
    }
    if let Some(url) = link {
        with_app(|a| a.on_link(url));
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    log::info!("FnSpeak quit");
    unsafe {
        if let Ok(m) = mutex {
            let _ = CloseHandle(m);
        }
    }
    0
}

fn create_window() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class_name = ipc::tray_class();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A hidden top-level window rather than a message-only one, so it
        // hears TaskbarCreated, session and power broadcasts.
        CreateWindowExW(WS_EX_TOOLWINDOW, &class_name, w!("FnSpeak tray"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance.into()), None)
            .ok()
    }
}

fn app_icon() -> HICON {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let size = GetSystemMetrics(SM_CXSMICON);
        LoadImageW(Some(instance.into()), windows::core::PCWSTR(std::ptr::dangling::<u16>()), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

fn fill_tip(buf: &mut [u16], text: &str) {
    for (slot, unit) in buf.iter_mut().zip(text.encode_utf16().chain(std::iter::once(0))) {
        *slot = unit;
    }
    if let Some(last) = buf.last_mut() {
        *last = 0;
    }
}

impl App {
    fn key_name(&self) -> String {
        self.settings.hotkey().display_name()
    }

    fn status_line(&self) -> String {
        if self.settings.paused {
            return "Paused".into();
        }
        let key = self.key_name();
        match &self.status {
            Status::Loading => "Loading speech model…".into(),
            Status::Ready { .. } => {
                if self.settings.trigger_style == "toggle" {
                    format!("Ready — press {key} to dictate")
                } else {
                    format!("Ready — hold {key} to dictate")
                }
            }
            Status::Failed(m) => format!("Problem: {m}"),
        }
    }

    // ---- The notification-area icon ----

    fn update_icon(&mut self) {
        let mut data =
            NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.window, uID: 1, ..Default::default() };
        if !self.settings.show_in_menu_bar {
            if self.icon_added {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &data);
                }
                self.icon_added = false;
            }
            return;
        }
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = app_icon();
        let tip = if self.meetings.is_recording() {
            "FnSpeak — Recording a meeting".to_string()
        } else if self.settings.paused {
            "FnSpeak — Paused".to_string()
        } else {
            format!("FnSpeak — {}", self.status_line())
        };
        fill_tip(&mut data.szTip, &tip);
        unsafe {
            if self.icon_added {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
            } else {
                self.icon_added = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
        }
    }

    fn remove_icon(&mut self) {
        let data =
            NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.window, uID: 1, ..Default::default() };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        }
        self.icon_added = false;
    }

    fn show_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            let add = |flags: MENU_ITEM_FLAGS, id: usize, text: &str| {
                let _ = AppendMenuW(menu, flags, id, &HSTRING::from(text));
            };
            add(MF_STRING, CMD_OPEN, "Open FnSpeak");
            add(MF_SEPARATOR, 0, "");
            // The meeting that's on or about to start (addUpcomingMeeting).
            let now = chrono::Utc::now().timestamp();
            if let Some(meeting) = calendar::next(&self.calendar_upcoming, now) {
                let title = if meeting.title.chars().count() > 40 {
                    format!("{}…", meeting.title.chars().take(39).collect::<String>())
                } else {
                    meeting.title.clone()
                };
                add(MF_STRING | MF_GRAYED, 0, &format!("{} · {}", title.replace('&', "&&"), meeting.when(now)));
                let recording = self.meetings.is_recording();
                if meeting.join_url.is_some() {
                    let service = meeting.service().map(|s| format!(" on {s}")).unwrap_or_default();
                    add(
                        MF_STRING | if recording { MF_GRAYED } else { MF_ENABLED },
                        CMD_JOIN_RECORD,
                        &format!("    Join{service} and Record"),
                    );
                    add(MF_STRING, CMD_JOIN, &format!("    Join{service}"));
                } else if !recording {
                    add(MF_STRING, CMD_JOIN_RECORD, "    Record This Meeting");
                }
                add(MF_SEPARATOR, 0, "");
            }
            add(MF_STRING | MF_GRAYED, 0, &self.status_line());
            if let Status::Ready { cleanup_warning: Some(w) } = &self.status {
                add(MF_STRING | MF_GRAYED, 0, w);
            }
            if let Some(last) = &self.last_dictation {
                add(MF_STRING | MF_GRAYED, 0, last);
            }
            add(MF_SEPARATOR, 0, "");
            for (i, (value, title)) in MODES.iter().enumerate() {
                let checked = if self.settings.mode == *value { MF_CHECKED } else { MF_UNCHECKED };
                add(MF_STRING | checked, CMD_MODE + i, title);
            }
            add(MF_SEPARATOR, 0, "");
            add(MF_STRING | if self.settings.paused { MF_CHECKED } else { MF_UNCHECKED }, CMD_PAUSE, "Pause dictation");
            add(MF_SEPARATOR, 0, "");
            // The notes items, as NotesController.addMenuItems has them.
            match self.notes_hotkey {
                Some(key) => add(MF_STRING, CMD_NEW_NOTE, &format!("New note ({})", key.display_name())),
                None => add(MF_STRING, CMD_NEW_NOTE, "New note"),
            }
            add(MF_STRING, CMD_NOTES, "Notes…");
            let can_save = self.recent.front().is_some_and(|r| !self.saved_dictations.contains(&r.id));
            add(MF_STRING | if can_save { MF_ENABLED } else { MF_GRAYED }, CMD_SAVE_LAST, "Save last dictation as note");
            add(MF_SEPARATOR, 0, "");
            // The meetings items, as MeetingController.addMenuItems has them.
            match self.meetings.phase.menu_item() {
                MeetingItem::Start | MeetingItem::ShowDock => add(MF_STRING, CMD_MEETING, "Start meeting…"),
                MeetingItem::Stop => add(MF_STRING, CMD_MEETING, "Stop meeting"),
                MeetingItem::Summarizing => add(MF_STRING | MF_GRAYED, 0, "Summarizing meeting…"),
            }
            add(MF_STRING, CMD_MEETINGS, "Meetings…");
            add(MF_SEPARATOR, 0, "");
            let recents = CreatePopupMenu().unwrap_or_default();
            if self.recent.is_empty() {
                let _ = AppendMenuW(recents, MF_STRING | MF_GRAYED, 0, w!("Nothing yet"));
            } else {
                for (i, item) in self.recent.iter().enumerate() {
                    let one_line = item.text.replace('\n', " ");
                    let title = if one_line.chars().count() > 48 {
                        format!("{}…", one_line.chars().take(47).collect::<String>())
                    } else {
                        one_line
                    };
                    let _ = AppendMenuW(recents, MF_STRING, CMD_RECENT + i, &HSTRING::from(title.replace('&', "&&")));
                }
                let _ = AppendMenuW(recents, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(recents, MF_STRING, CMD_HISTORY, w!("Show History…"));
                let _ = AppendMenuW(recents, MF_STRING, CMD_CLEAR_RECENTS, w!("Clear This List"));
            }
            let _ = AppendMenuW(menu, MF_POPUP, recents.0 as usize, w!("Recent dictations"));
            add(MF_SEPARATOR, 0, "");
            add(MF_STRING, CMD_ACCOUNT, "Account…");
            add(MF_STRING, CMD_SETTINGS, "Settings…");
            add(MF_STRING, CMD_QUIT, "Quit FnSpeak");

            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            // Without this the menu doesn't close when you click elsewhere.
            let _ = SetForegroundWindow(self.window);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, Some(0), self.window, None);
            let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            self.command(chosen.0 as usize);
        }
    }

    fn command(&mut self, id: usize) {
        match id {
            CMD_OPEN => ipc::open_window("home"),
            CMD_SETTINGS => ipc::open_window(if self.settings.settings_tab.is_empty() { "general" } else { &self.settings.settings_tab }),
            CMD_HISTORY => ipc::open_window("history"),
            CMD_ACCOUNT => ipc::open_window("account"),
            CMD_PAUSE => self.toggle_pause(),
            CMD_NEW_NOTE => self.new_note(),
            CMD_NOTES => ipc::open_window("notesPage"),
            CMD_MEETING => self.toggle_meeting(),
            CMD_MEETINGS => ipc::open_window("meetingsPage"),
            CMD_JOIN_RECORD | CMD_JOIN => {
                let now = chrono::Utc::now().timestamp();
                if let Some(meeting) = calendar::next(&self.calendar_upcoming, now).cloned() {
                    if id == CMD_JOIN {
                        if let Some(url) = &meeting.join_url {
                            crate::ui::data::open_url(url);
                        }
                    } else {
                        self.join_and_record(meeting);
                    }
                }
            }
            CMD_SAVE_LAST => {
                if let Some(id) = self.recent.front().map(|r| r.id) {
                    self.keep_dictation(id);
                }
            }
            CMD_CLEAR_RECENTS => self.recent.clear(),
            CMD_QUIT => self.quit(),
            id if (CMD_MODE..CMD_MODE + MODES.len()).contains(&id) => {
                self.settings.mode = MODES[id - CMD_MODE].0.into();
                self.save_settings();
                self.worker.send(Job::Reconfigure(Box::new(self.settings.clone())));
            }
            id if (CMD_RECENT..CMD_RECENT + 10).contains(&id) => {
                if let Some(text) = self.recent.get(id - CMD_RECENT).map(|r| r.text.clone()) {
                    std::thread::spawn(move || insert::copy_text(&text));
                }
            }
            _ => {}
        }
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&paths::settings_file()) {
            log::error!("Couldn't save settings: {e}");
        }
    }

    fn toggle_pause(&mut self) {
        // The window may have changed other settings since we read them.
        self.settings = Settings::load(&paths::settings_file());
        self.settings.paused = !self.settings.paused;
        self.save_settings();
        keyboard::shared().paused.store(self.settings.paused, Ordering::Relaxed);
        if self.settings.paused && self.phase == Phase::Listening {
            self.cancel_recording();
        }
        self.update_icon();
    }

    fn quit(&mut self) {
        self.cancel_recording();
        self.phone.shutdown();
        keyboard::stop();
        self.remove_icon();
        self.pill.show(State::Hidden);
        unsafe {
            let _ = ShowWindow(self.pill.window, SW_HIDE);
        }
        // Stop the cleanup servers and free the models before exiting,
        // with a few seconds' grace for a dictation in progress.
        self.worker.send(Job::Shutdown);
        unsafe {
            SetTimer(Some(self.window), 99, 5000, None);
        }
    }

    fn write_status(&self) {
        let (engine, message, warning) = match &self.status {
            Status::Loading => ("loading", String::new(), None),
            Status::Ready { cleanup_warning } => ("ready", String::new(), cleanup_warning.clone()),
            Status::Failed(m) => ("failed", m.clone(), None),
        };
        ipc::write_status(&ipc::Status {
            engine: engine.into(),
            message,
            cleanup_warning: warning,
            pid: std::process::id(),
            last_dictation: self.last_dictation.clone(),
            hook_installed: true,
            notes_hotkey_problem: self.notes_hotkey_problem.clone(),
            meeting: self.meetings.state(),
            sync: self.sync_status.clone(),
            account_note: self.account_note.clone(),
            phone_link: self.phone.status(),
            calendar: self.calendar_state(),
        });
    }

    // ---- The phone link ----

    fn on_phone(&mut self, notice: phone::Notice) {
        match notice {
            phone::Notice::Event(generation, event) => {
                self.phone.event(generation, event);
                self.write_status();
            }
            phone::Notice::Request(request, respond) => self.phone_request(request, respond),
        }
    }

    /// Answer a phone, as PhoneLink.handle does on the Mac.
    fn phone_request(&mut self, request: PhoneRequest, respond: crate::phone::listener::Respond) {
        let fail = |message: &str| phone_protocol::failure(message);
        let (audio, text_before, app_name) = match request {
            PhoneRequest::Ping => {
                return respond(
                    serde_json::json!({ "ok": true, "name": crate::phone::bonjour::computer_name(), "version": env!("CARGO_PKG_VERSION") }),
                );
            }
            PhoneRequest::Dictate { audio, text_before, app_name } => (audio, text_before, app_name),
        };
        match &self.status {
            Status::Loading => return respond(fail("FnSpeak on your PC is still loading the speech model. Try again in a minute.")),
            Status::Failed(m) => return respond(fail(&format!("FnSpeak on your PC can't dictate right now: {m}"))),
            Status::Ready { .. } => {}
        }
        // The PC's own dictation is transcribed while it's spoken, on the
        // same engine; a phone clip in the middle would hold up text someone
        // at the PC is waiting for. The phone still has its audio.
        if self.phase != Phase::Idle {
            return respond(fail("Your PC is taking a dictation right now. Try again in a moment."));
        }
        if audio.len() <= phone_protocol::MIN_SAMPLES {
            return respond(serde_json::json!({ "ok": true, "text": "", "raw": "" }));
        }
        let context = Context {
            app_id: phone_protocol::APP_ID.into(),
            app_name,
            window_title: String::new(),
            url: None,
            text_before,
            style: None,
            screen_names: Vec::new(),
            text_after: String::new(),
            last_insert: None,
        };
        let received = Instant::now();
        let ms = audio.len() / 16;
        self.worker.send(Job::DictateClip {
            audio,
            context: Box::new(context),
            done: Box::new(move |result| match result {
                Ok(dictation) => {
                    let cleaner = dictation.cleaner.clone().unwrap_or_else(|| "no model".into());
                    log::info!(
                        "Phone dictation ok: {ms} ms of audio, cleanup {} ms ({cleaner}), {} ms to text",
                        dictation.cleanup_ms,
                        received.elapsed().as_millis()
                    );
                    respond(serde_json::json!({ "ok": true, "text": dictation.insert, "raw": dictation.raw }));
                }
                Err(e) => {
                    log::error!("Phone dictation failed: {e}");
                    respond(phone_protocol::failure("Your PC couldn't transcribe that. Try again."));
                }
            }),
        });
    }

    // ---- Account and sync ----

    /// What a sync run needs from here.
    fn sync_snapshot(&self) -> sync::Snapshot {
        let state = self.meetings.state();
        sync::Snapshot { settings: self.settings.clone(), recording: state.id, meetings_idle: state.phase == "idle" }
    }

    /// Sync now, if signed in and the engine is up (SyncEngine.requestSync).
    fn request_sync(&mut self) {
        if self.settings.account_user_id.is_empty() || !matches!(self.status, Status::Ready { .. }) {
            return;
        }
        self.notes_changed_at = None;
        self.sync.request(self.sync_snapshot());
    }

    /// notes.db and its write-ahead log, as they are now.
    fn notes_stamp() -> Option<(u64, std::time::SystemTime, u64, std::time::SystemTime)> {
        let look = |name: &str| {
            std::fs::metadata(paths::data_dir().join(name)).ok().map(|m| (m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)))
        };
        let (db_len, db_time) = look("notes.db")?;
        let (wal_len, wal_time) = look("notes.db-wal").unwrap_or((0, std::time::UNIX_EPOCH));
        Some((db_len, db_time, wal_len, wal_time))
    }

    /// Every second: a change to notes.db from anywhere (the window, the
    /// notes bar, a link, an AI tool) syncs a few seconds after it settles,
    /// as the Mac's store revisions do.
    fn watch_notes(&mut self) {
        if self.settings.account_user_id.is_empty() || !self.settings.sync_enabled {
            return;
        }
        let now = Self::notes_stamp();
        if now != self.notes_stamp {
            let first = self.notes_stamp.is_none();
            self.notes_stamp = now;
            if !first {
                self.notes_changed_at = Some(Instant::now());
            }
        }
        if self.notes_changed_at.is_some_and(|t| t.elapsed() >= sync::DEBOUNCE) {
            self.request_sync();
        }
    }

    fn on_sync(&mut self, report: sync::Report) {
        self.sync_status = report.status;
        if report.wrote {
            // Its own writes aren't changes of yours to sync again.
            self.notes_stamp = Self::notes_stamp();
            self.notes_changed_at = None;
        }
        if report.token_rejected && !self.settings.account_user_id.is_empty() {
            log::info!("Server rejected the account token; signing out");
            self.settings = Settings::load(&paths::settings_file());
            session::sign_out(&mut self.settings);
            self.save_settings();
            self.sync.signed_out();
            self.worker.send(Job::Reconfigure(Box::new(self.settings.clone())));
            self.note_account(&crate::account::text::ServerError::SignedOut.to_string(), true);
        }
        self.write_status();
    }

    fn note_account(&mut self, text: &str, error: bool) {
        let seq = self.account_note.as_ref().map(|n| n.seq + 1).unwrap_or(1);
        self.account_note = Some(ipc::AccountNote { text: text.into(), error, seq });
        self.write_status();
    }

    /// The browser handing back a sign-in: an emailed link brings its token,
    /// Google's nudge brings none and the sign-in is collected from the
    /// server. Finished off this thread.
    fn on_sign_in(&mut self, token: Option<String>) {
        if !self.settings.account_user_id.is_empty() && session::is_signed_in() {
            log::info!("A sign-in link arrived while signed in; ignored");
            return;
        }
        let settings = self.settings.clone();
        let window = self.window.0 as isize;
        let _ = std::thread::Builder::new().name("sign-in".into()).spawn(move || {
            let result = match token {
                Some(token) => session::complete(&settings, &token).map(Some).map_err(|e| e.to_string()),
                None => session::google_finish(&settings).map_err(|e| e.to_string()),
            };
            post_inbox(window, Inbox::SignedIn(result), WM_ENGINE);
        });
    }

    fn signed_in(&mut self, result: Result<Option<SignedIn>, String>) {
        match result {
            Ok(Some(signed_in)) => {
                // The window may have changed settings since they were read.
                self.settings = Settings::load(&paths::settings_file());
                match session::store(&mut self.settings, &signed_in) {
                    Ok(()) => {
                        self.save_settings();
                        self.worker.send(Job::Reconfigure(Box::new(self.settings.clone())));
                        self.note_account(&format!("Signed in as {}.", signed_in.me.user.email), false);
                        self.request_sync();
                        ipc::open_window("account");
                    }
                    Err(e) => self.note_account(&e, true),
                }
            }
            Ok(None) => {}
            Err(e) => {
                log::error!("Sign-in from a link failed: {e}");
                self.note_account(&e, true);
                ipc::open_window("account");
            }
        }
    }

    // ---- Settings from the window ----

    fn settings_changed(&mut self) {
        let old = std::mem::replace(&mut self.settings, Settings::load(&paths::settings_file()));
        let s = &self.settings.clone();
        keyboard::shared().paused.store(s.paused, Ordering::Relaxed);
        keyboard::set_config(hotkey_config(s));
        self.pill.set_look(look(s));
        crate::logging::set_level(&s.log_level);
        if s.paused && !old.paused && self.phase == Phase::Listening {
            self.cancel_recording();
        }
        let speech_changed = s.speech_engine != old.speech_engine;
        let cleanup_changed = s.mode != old.mode
            || s.cloud_provider != old.cloud_provider
            || s.cloud_model != old.cloud_model
            || s.cloud_light_model != old.cloud_light_model
            || s.custom_base_url != old.custom_base_url
            || s.cleanup_model != old.cleanup_model
            || s.fast_cleanup_model != old.fast_cleanup_model
            || s.llama_server_path != old.llama_server_path;
        // These don't touch the cleaner: rebuilding it for each click of
        // the history stepper would restart llama-server every time.
        // (Word packs say so themselves: WORD_PACKS_CHANGED.)
        let refresh = s.history_days != old.history_days;
        if s.meeting_retention_days != old.meeting_retention_days {
            meeting::purge_old(s.meeting_retention_days);
        }
        // Signed in or out, or onto another server, in the window. The token
        // isn't in settings, so FnSpeak Cloud cleanup is rebuilt with the new one.
        let account_changed = s.account_user_id != old.account_user_id || s.server_url != old.server_url;
        if account_changed {
            if s.account_user_id.is_empty() {
                self.sync.signed_out();
                self.sync_status = ipc::SyncStatus::default();
            } else {
                self.request_sync();
            }
        } else if (s.sync_enabled && !old.sync_enabled)
            || s.sync_glossary != old.sync_glossary
            || s.sync_team_snippets != old.sync_team_snippets
        {
            self.request_sync();
        }
        let cleanup_changed = cleanup_changed || (account_changed && s.cloud_provider == "fnspeak");
        if speech_changed || matches!(self.status, Status::Failed(_)) {
            self.worker.send(Job::Load(Box::new(s.clone())));
        } else if cleanup_changed {
            self.worker.send(Job::Reconfigure(Box::new(s.clone())));
        } else if refresh {
            self.worker.send(Job::Refresh(Box::new(s.clone())));
        }
        let feed_ids = |s: &Settings| s.calendar_feeds.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
        // A calendar added or removed; a name filled in from its feed isn't news.
        if feed_ids(s) != feed_ids(&old) {
            self.fetch_calendars();
        } else if s.calendar_ignored_accounts != old.calendar_ignored_accounts {
            self.refresh_calendar();
            if s.index_calendar {
                self.index_calendar();
            }
        }
        if s.index_calendar && !old.index_calendar {
            self.index_calendar();
        } else if !s.index_calendar && old.index_calendar {
            self.worker.send(Job::ReplaceCalendarTerms(Vec::new()));
        }
        if s.phone_link_enabled != old.phone_link_enabled {
            self.phone.set_enabled(s.phone_link_enabled);
            self.write_status();
        }
        self.update_icon();
        self.register_notes_hotkey();
    }

    // ---- Dictation ----

    fn start_recording(&mut self) -> bool {
        // A new dictation replaces the one waiting to be copied.
        self.bar.hide();
        // Whatever the user did to the last dictation, they're done with it.
        self.finish_watching();
        // The hotkey can't start one while paused, but the pill's Dictate can.
        if self.settings.paused {
            self.pill.show(State::Message("Dictation is paused".into()));
            return false;
        }
        let front = context::foreground();
        if self.settings.is_excluded(&front.app_id) {
            self.pill.show(State::Message(format!("Dictation is off in {}", front.app_name)));
            return false;
        }
        let read_field = self.settings.read_focused_field && !self.settings.is_excluded(&front.app_id);
        let style = self.settings.writing_style(&front.app_id).and_then(|s| engine::writing_style(&s));
        let context = Context {
            app_id: front.app_id.clone(),
            app_name: front.app_name.clone(),
            window_title: front.window_title.clone(),
            url: None,
            text_before: String::new(),
            style,
            screen_names: Vec::new(),
            text_after: String::new(),
            last_insert: None,
        };
        // The text before the cursor and what has focus come from UI
        // Automation, which can be slow; the engine thread waits for them
        // briefly before starting, with the audio queued behind.
        let started_target = Arc::new(Mutex::new(Target::Unknown));
        let (ctx_tx, ctx_rx) = channel::<Context>();
        {
            let mut context = context.clone();
            let target_slot = started_target.clone();
            std::thread::spawn(move || {
                if read_field {
                    // As much as ContextReader.swift reads on the Mac.
                    context.text_before = context::text_before(2000, context::CONTEXT_BUDGET);
                }
                let _ = ctx_tx.send(context);
                *target_slot.lock().unwrap_or_else(|e| e.into_inner()) = context::target(context::CONTEXT_BUDGET);
            });
        }
        self.worker.send(Job::BeginWith(ctx_rx, Box::new(context.clone())));

        let worker = self.worker.clone();
        let window = self.window.0 as isize;
        match audio::start(
            &self.settings.microphone_id,
            move |chunk| worker.send(Job::Push(chunk)),
            move |_| unsafe {
                let _ = PostMessageW(Some(HWND(window as *mut _)), WM_MIC_ERROR, WPARAM(0), LPARAM(0));
            },
        ) {
            Ok(recording) => {
                self.recording = Some(recording);
                self.current = Some(Pending { context, app_pid: front.pid, started_target, released: Instant::now() });
                self.heard_speech = false;
                self.silent_since = None;
                keyboard::shared().heard_speech.store(false, Ordering::Relaxed);
                if self.sounds_wanted() {
                    sounds::play(&self.settings.start_sound, self.settings.sound_volume);
                }
                self.phase = Phase::Listening;
                self.pill.show(State::Listening { hands_free: self.settings.trigger_style == "toggle", key: self.key_name() });
                unsafe {
                    SetTimer(Some(self.window), TIMER_LEVEL, 33, None);
                }
                true
            }
            Err(e) => {
                log::error!("Couldn't start recording: {e}");
                self.worker.send(Job::Cancel);
                self.pill.show(State::Error("Couldn't start the microphone".into()));
                false
            }
        }
    }

    /// The start and stop sounds, unless a meeting's system audio would
    /// record them into its transcript.
    fn sounds_wanted(&self) -> bool {
        self.settings.sounds_enabled && !self.meetings.hears_own_sounds()
    }

    fn stop_level_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_LEVEL);
        }
    }

    fn cancel_recording(&mut self) {
        if let Some(recording) = self.recording.take() {
            recording.stop();
        }
        self.stop_level_timer();
        self.worker.send(Job::Cancel);
        self.current = None;
        if self.phase == Phase::Listening {
            self.phase = Phase::Idle;
        }
        self.pill.show(State::Hidden);
    }

    fn finish_recording(&mut self) {
        let released = Instant::now();
        self.stop_level_timer();
        let Some(recording) = self.recording.take() else { return };
        let meter = recording.meter.clone();
        let (audio_data, rest) = recording.stop();
        log::debug!(
            "Recorded {:.1} s, loudest {:.3}, in {:.1} s of holding",
            audio_data.len() as f32 / audio::SAMPLE_RATE as f32,
            meter.peak(),
            self.current.as_ref().map(|c| c.released.elapsed().as_secs_f32()).unwrap_or_default()
        );
        if !rest.is_empty() {
            self.worker.send(Job::Push(rest));
        }
        if self.sounds_wanted() {
            sounds::play(&self.settings.stop_sound, self.settings.sound_volume);
        }
        self.phase = Phase::Idle;
        let Some(mut current) = self.current.take() else {
            self.worker.send(Job::Cancel);
            return self.pill.show(State::Hidden);
        };
        if audio_data.len() <= MIN_SAMPLES {
            self.worker.send(Job::Cancel);
            return self.pill.show(State::Hidden);
        }
        // Not one non-zero sample: the microphone is muted, or Windows'
        // privacy settings are handing FnSpeak silence. Say so rather than
        // let the dictation vanish.
        if meter.peak() == 0.0 {
            self.worker.send(Job::Cancel);
            log::warn!("The microphone gave nothing but silence");
            return self.pill.show(State::Error("No sound from the microphone".into()));
        }
        match &self.status {
            Status::Ready { .. } => {}
            Status::Failed(m) => {
                self.worker.send(Job::Cancel);
                return self.pill.show(State::Error(engine::reason(m)));
            }
            Status::Loading => {
                self.worker.send(Job::Cancel);
                return self.pill.show(State::Message("Still loading the speech model".into()));
            }
        }
        self.pill.show(State::Working);
        self.phase = Phase::Processing;
        let id = self.next_id;
        self.next_id += 1;
        current.released = released;
        let context = current.context.clone();
        self.pending.insert(id, current);
        self.worker.send(Job::Finish { audio: audio_data, context: Box::new(context), send_command: self.settings.allow_send_command, id });
    }

    fn on_level(&mut self) {
        let Some(recording) = &self.recording else { return };
        let level = recording.meter.level();
        self.pill.set_level(level);
        if level > 0.12 {
            self.heard_speech = true;
            keyboard::shared().heard_speech.store(true, Ordering::Relaxed);
            self.silent_since = None;
            return;
        }
        if self.phase != Phase::Listening || !self.settings.auto_stop_enabled || !self.heard_speech {
            return;
        }
        // Only a pause after speech counts, not the quiet before you start.
        let since = *self.silent_since.get_or_insert_with(Instant::now);
        if since.elapsed().as_secs_f64() >= self.settings.auto_stop_seconds {
            keyboard::recording_ended();
            self.finish_recording();
        }
    }

    fn on_dictated(&mut self, id: u64, result: Result<Dictation, String>) {
        let pending = self.pending.remove(&id);
        if self.pending.is_empty() && self.phase == Phase::Processing {
            self.phase = Phase::Idle;
        }
        let dictation = match result {
            Ok(d) => d,
            Err(e) => {
                log::error!("Dictation failed: {e}");
                return self.pill.show(State::Error(engine::reason(&e)));
            }
        };
        let Some(pending) = pending else { return };
        // The notes bar has the keyboard: the words go into it, as the Mac's
        // insertDictation does, not through the clipboard.
        let into_bar = self.notes_bar.wants_dictation();
        // With a cleanup mode on, no cleaner means the model was too slow or
        // failed and the instant filter's text was used instead.
        let missing = if self.settings.mode == "filterOnly" { "no model" } else { "fell back to the filter" };
        let cleaner =
            dictation
                .cleaner
                .clone()
                .unwrap_or_else(|| if dictation.skipped_cleanup { "nothing to clean up".into() } else { missing.into() });
        log::info!(
            "Dictation ok: stt {} ms after release ({} ms while talking), cleanup {} ms ({cleaner}), {} ms from release to text",
            dictation.stt_ms,
            dictation.stt_live_ms,
            dictation.cleanup_ms,
            pending.released.elapsed().as_millis()
        );
        log::debug!("Dictation of {} characters", dictation.text.chars().count());
        self.last_dictation = Some(format!("Last: {} ms ({cleaner})", dictation.total_ms));
        self.write_status();
        let send = dictation.press_enter && self.settings.allow_send_command;
        if dictation.insert.is_empty() {
            // "Send it" on its own sends what's already typed.
            if send && !into_bar {
                insert::press_return();
            }
            return self.pill.show(State::Hidden);
        }
        if into_bar {
            self.notes_bar.insert_dictation(&dictation.insert);
            self.notes_bar.started_mic = false;
            self.pill.show(State::Pasted);
            if std::mem::take(&mut self.notes_bar.save_after_dictation) {
                self.submit_note();
            }
            return;
        }
        // Where it goes is decided off this thread: asking UI Automation
        // what has focus can take a moment.
        let method = Method::from_name(self.settings.insertion_override(&pending.context.app_id));
        let watch = self.settings.learn_from_corrections && dictation.expanded_snippets == 0;
        let window = self.window.0 as isize;
        let started = *pending.started_target.lock().unwrap_or_else(|e| e.into_inner());
        let start_pid = pending.app_pid;
        let text = dictation.insert.clone();
        let raw = dictation.raw.clone();
        // The menu's recent dictations list what was said, before snippets
        // expanded, as the Mac's does.
        let recent = dictation.text.clone();
        std::thread::spawn(move || {
            let front = context::foreground();
            let now = if context::is_shell_window(&front.class) { Target::Nothing } else { context::target(context::CONTEXT_BUDGET) };
            let same_app = start_pid != 0 && start_pid == front.pid;
            if context::has_nowhere_to_go(started, now, same_app) {
                log::info!("Nothing to paste into; showing the copy bar");
                post_inbox(
                    window,
                    Inbox::Inserted {
                        outcome: Outcome::Copied,
                        text: text.trim().to_string(),
                        raw,
                        recent,
                        pid: front.pid,
                        watch: false,
                        copy_bar: true,
                    },
                    WM_INSERTED,
                );
                return;
            }
            let outcome = insert::insert_text(&text, method, send);
            log::info!("Inserted into {} ({}): {outcome:?}", front.app_name, front.app_id);
            post_inbox(window, Inbox::Inserted { outcome, text, raw, recent, pid: front.pid, watch, copy_bar: false }, WM_INSERTED);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn on_inserted(&mut self, outcome: Outcome, text: String, raw: String, recent: String, pid: u32, watch: bool, copy_bar: bool) {
        self.add_recent(&recent);
        if copy_bar {
            self.pill.show(State::Hidden);
            self.bar.show(&text);
            return;
        }
        match outcome {
            Outcome::Pasted => {
                self.last_insert = Some(LastInsert { text: text.clone(), raw, pid });
                keyboard::shared().swap_pid.store(pid, Ordering::Relaxed);
                if watch {
                    context::watch(&text);
                    unsafe {
                        SetTimer(Some(self.window), TIMER_WATCH, 1000, None);
                    }
                }
                self.pill.show(State::Pasted);
            }
            Outcome::Copied => {
                // The app in front runs as administrator, which Windows
                // keeps a normal app from typing into.
                self.pill.show(State::Message("Copied — that app runs as administrator, so press Ctrl+V".into()));
                self.bar.show(text.trim());
            }
            Outcome::Failed => self.pill.show(State::Error("Couldn't paste. The text is in History".into())),
        }
    }

    fn add_recent(&mut self, text: &str) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let id = self.next_recent;
        self.next_recent += 1;
        let long = crate::notes::text::word_count(&text) >= self.settings.dictation_note_min_words.max(1) as usize;
        self.recent.push_front(Recent { id, text });
        self.recent.truncate(5);
        // With the setting on, long dictations are kept as notes as well.
        if self.settings.save_dictations_as_notes && long {
            self.keep_dictation(id);
        }
    }

    /// Keep a recent dictation as a note, once. False if it couldn't be saved.
    fn keep_dictation(&mut self, id: u64) -> bool {
        if !self.saved_dictations.insert(id) {
            return true;
        }
        let Some(text) = self.recent.iter().find(|r| r.id == id).map(|r| r.text.clone()) else { return false };
        let saved = self.save_note(&text, NoteSource::Dictation).is_ok();
        if !saved {
            self.saved_dictations.remove(&id);
        }
        saved
    }

    /// The copy bar's "Add to notes": keep a dictation that had nowhere to
    /// go. If it was already kept as a long dictation, that one counts
    /// (NotesController.addDictation).
    fn add_copy_bar_to_notes(&mut self) {
        if self.bar.note == NoteState::Added {
            return;
        }
        let text = self.bar.text.clone();
        let item = self.recent.iter().find(|r| r.text.trim() == text).map(|r| r.id);
        let saved = match item {
            Some(id) if self.saved_dictations.contains(&id) => true,
            _ => {
                let saved = self.save_note(&text, NoteSource::Dictation).is_ok();
                if let (true, Some(id)) = (saved, item) {
                    self.saved_dictations.insert(id);
                }
                saved
            }
        };
        self.bar.mark_note(saved);
    }

    fn swap_to_raw(&mut self) {
        let Some(last) = &self.last_insert else { return };
        if last.raw.is_empty() || win::window_pid(win::foreground()) != last.pid {
            return;
        }
        let count = insert::caret_length(&last.text);
        let raw = last.raw.clone();
        self.last_insert = Some(LastInsert { text: raw.clone(), raw: raw.clone(), pid: last.pid });
        let watch = self.settings.learn_from_corrections;
        std::thread::spawn(move || {
            insert::replace_previous(count, &raw);
            if watch {
                context::watch(&raw);
            }
        });
    }

    fn finish_watching(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_WATCH);
        }
        let worker = self.worker.clone();
        let learn = self.settings.learn_from_corrections;
        std::thread::spawn(move || {
            if let Some((inserted, edited)) = context::watch_finish() {
                if learn {
                    worker.send(Job::LearnFromEdit { inserted, edited });
                }
            }
        });
    }

    fn on_watch_tick(&mut self) {
        if !self.settings.learn_from_corrections {
            return;
        }
        let worker = self.worker.clone();
        std::thread::spawn(move || {
            if let Some((inserted, edited)) = context::watch_tick() {
                worker.send(Job::LearnFromEdit { inserted, edited });
            }
        });
    }

    fn on_learned(&mut self, learned: Vec<(String, String)>) {
        if !self.pill.is_idle() {
            return;
        }
        let names = learned.iter().map(|(_, c)| c.as_str()).collect::<Vec<_>>().join(", ");
        self.learned = learned;
        self.pill.show(State::Learned(format!("Learned {names}")));
    }

    fn on_hotkey(&mut self, action: Action) {
        log::debug!("Hotkey: {action:?}");
        match action {
            Action::Start => {
                if !self.start_recording() {
                    keyboard::recording_ended();
                }
            }
            Action::Finish => self.finish_recording(),
            Action::Cancel => self.cancel_recording(),
            Action::HandsFree => {
                log::debug!("Hotkey: double-tap, hands-free");
                self.pill.show(State::Listening { hands_free: true, key: self.key_name() });
            }
            Action::SwapToRaw => self.swap_to_raw(),
            Action::Paused => self.pill.show(State::Message("Dictation is paused".into())),
        }
    }

    fn on_overlay_click(&mut self, code: usize) {
        match code {
            overlay::CLICK_UNDO => {
                let learned = std::mem::take(&mut self.learned);
                self.worker.send(Job::Forget(learned));
                self.pill.show(State::Hidden);
            }
            overlay::CLICK_DICTATE => {
                if self.phase == Phase::Idle {
                    self.start_hands_free();
                }
            }
            overlay::CLICK_NOTE => self.new_note(),
            overlay::CLICK_ADD_NOTE => self.add_copy_bar_to_notes(),
            overlay::CLICK_MEETING => self.start_meeting(None),
            overlay::CLICK_PROMPT_RECORD => {
                if let Some(title) = self.meetings.prompt() {
                    self.meetings.dismiss_call();
                    self.start_meeting(Some(title));
                } else if let Some(meeting) = self.prompt_meeting.take() {
                    self.join_and_record(meeting);
                }
            }
            overlay::CLICK_PROMPT_DISMISS => {
                if self.meetings.prompt().is_some() {
                    self.meetings.dismiss_call();
                } else if let Some(meeting) = self.prompt_meeting.take() {
                    self.dismissed_prompts.insert(meeting.id);
                }
                self.meeting_changed();
            }
            overlay::CLICK_MEETING_PILL => {
                self.meetings.toggle_dock();
                self.meeting_changed();
            }
            overlay::CLICK_COPY => {
                let text = self.bar.text.clone();
                if insert::copy_text(&text) == Outcome::Copied {
                    self.bar.mark_copied();
                }
            }
            overlay::CLICK_CLOSE_BAR => self.bar.hide(),
            _ => {}
        }
    }

    /// A hands-free dictation into whatever app is in front, finished with
    /// the hotkey or by going quiet.
    fn start_hands_free(&mut self) -> bool {
        if !self.start_recording() {
            return false;
        }
        keyboard::recording_started_elsewhere();
        self.pill.show(State::Listening { hands_free: true, key: self.key_name() });
        true
    }

    /// Start a dictation, or finish the one being recorded: the Mac's
    /// toggleNoteDictation, for links.
    fn toggle_dictation(&mut self) {
        if self.phase == Phase::Listening {
            keyboard::recording_ended();
            self.finish_recording();
        } else {
            self.start_hands_free();
        }
    }

    // ---- Requests, links and notes ----

    fn on_request(&mut self, request: Request) {
        match request {
            Request::Link { url } => self.on_link(url),
            Request::NewNote => self.new_note(),
            Request::Retitle { id, current } => {
                self.worker.send(Job::Retitle { id, current, export_folder: self.settings.notes_export_folder.clone() })
            }
            Request::StartMeeting { title } => self.start_meeting(title),
            Request::StopMeeting => self.stop_meeting(),
            Request::CancelMeetingSetup => {
                self.meetings.cancel_setup();
                self.meeting_changed();
            }
            Request::FoldDock => {
                self.meetings.fold_dock();
                self.meeting_changed();
            }
            Request::Summarize { id } => {
                self.meetings.summarize(id);
                self.meeting_changed();
            }
            Request::SyncNow => self.request_sync(),
            Request::RefreshCalendars => {
                self.settings = Settings::load(&paths::settings_file());
                self.fetch_calendars();
            }
            Request::ResetPhonePairing => {
                self.phone.reset_pairing(self.settings.phone_link_enabled);
                self.write_status();
            }
            Request::Share { kind, id, team } => {
                if !self.settings.account_user_id.is_empty() {
                    let kind = if kind == "meeting" { sync::Kind::Meeting } else { sync::Kind::Note };
                    self.sync.share(kind, id, team, self.sync_snapshot());
                }
            }
            Request::NoteSaved { id, created } => {
                if let Some(note) = self.notes.as_ref().and_then(|s| s.note(id)) {
                    if created {
                        integrations::note_created(&note);
                    } else {
                        integrations::note_updated(&note);
                    }
                }
            }
        }
    }

    // ---- Meetings ----

    /// Show where the meeting is: status.json for the dock and the window,
    /// the pill, the dock itself, and the icon's tooltip.
    fn meeting_changed(&mut self) {
        match self.meetings.recording_since() {
            Some(since) => self.pill.show_meeting(since),
            None => self.pill.end_meeting(),
        }
        self.update_prompt();
        let state = self.meetings.state();
        if state.dock_out {
            ipc::open_dock();
        }
        self.write_status();
        self.update_icon();
    }

    /// Start a meeting, or show the one under way. The calendar event on
    /// now names it and says who's in it.
    fn start_meeting(&mut self, title: Option<String>) {
        let event = self.current_event();
        match self.meetings.request_start(title, &self.settings, &self.status, event) {
            meeting::Outcome::Message(m) => self.pill.show(State::Message(m)),
            meeting::Outcome::Error(m) => self.pill.show(State::Error(m)),
            meeting::Outcome::Nothing => {}
        }
        self.meeting_changed();
    }

    fn stop_meeting(&mut self) {
        self.meetings.stop();
        self.meeting_changed();
    }

    /// Every ten seconds while nothing is recording: look for a call, off
    /// this thread, when that's on.
    fn look_for_call(&mut self) {
        if !self.settings.meeting_auto_detect {
            if self.meetings.prompt().is_some() {
                self.meetings.withdraw_call();
                self.meeting_changed();
            }
            return;
        }
        if self.meetings.phase != crate::meetings::phase::Phase::Idle {
            return;
        }
        let window = self.window.0 as isize;
        let _ = std::thread::Builder::new().name("call-check".into()).spawn(move || {
            let check = crate::meetings::detector::check();
            post_inbox(window, Inbox::Meeting(meeting::Notice::CallChecked(check)), WM_ENGINE);
        });
    }

    /// Offer a call on the pill and in a notification, as MeetingDetector
    /// does, or stop offering one that ended. During a calendar event a
    /// call app in use is enough, and the event is offered by name, once.
    fn call_checked(&mut self, check: CallCheck) {
        if let Some(event) = self.current_event() {
            self.meetings.during_event();
            if let (Some(app), false) = (check.in_use, self.suggested_events.contains(&event.id)) {
                self.suggested_events.insert(event.id.clone());
                log::info!("A call app is in use during a calendar event");
                self.meetings.offer_event(&event.title, event.end);
                self.balloon(
                    "In a meeting? Start recording",
                    &format!(
                        "“{}” is on your calendar and {app} looks like a call. FnSpeak can transcribe it and write a summary.",
                        event.title
                    ),
                );
            }
            return self.meeting_changed();
        }
        if let crate::meetings::detect::Change::Offer(title) = self.meetings.call_checked(check.in_call) {
            log::info!("Looks like a call: {title}");
            let app = title.trim_end_matches(" call");
            self.balloon(
                "In a meeting? Start recording",
                &format!("{app} looks like a call. FnSpeak can transcribe it and write a summary."),
            );
        }
        self.meeting_changed();
    }

    // ---- Calendars ----

    /// The calendars in use, with their encrypted addresses read back.
    fn calendar_feeds(&self) -> Vec<(String, String)> {
        self.settings.calendars_in_use().filter_map(|f| calendar::feeds::read_url(&f.id).map(|url| (f.id.clone(), url))).collect()
    }

    /// Fetch every calendar in use, off this thread.
    fn fetch_calendars(&mut self) {
        let feeds = self.calendar_feeds();
        // Calendars removed since are forgotten now.
        let ids: Vec<String> = self.settings.calendar_feeds.iter().map(|f| f.id.clone()).collect();
        self.calendar_sources.retain(|id, _| ids.contains(id));
        self.calendar_status.retain(|id, _| ids.contains(id));
        if feeds.is_empty() {
            self.refresh_calendar();
            return;
        }
        self.calendars.fetch(feeds);
    }

    fn on_calendars(&mut self, fetched: Vec<calendar::feeds::Fetched>) {
        for f in fetched {
            let status =
                self.calendar_status.entry(f.id.clone()).or_insert_with(|| ipc::FeedStatus { id: f.id.clone(), ..Default::default() });
            status.checked_at = Some(f.at);
            match f.result {
                Ok((source, name)) => {
                    status.name = name;
                    status.events = Some(source.events.len());
                    status.error = None;
                    self.calendar_sources.insert(f.id, source);
                }
                // What was fetched before stays in use; the error is shown.
                Err(e) => status.error = Some(e),
            }
        }
        self.refresh_calendar();
        if self.settings.index_calendar {
            self.index_calendar();
        }
    }

    /// Names from the calendars for the vocabulary, as PersonalIndexer does.
    fn index_calendar(&mut self) {
        let sources = self.sources_in_use();
        let names = calendar::names(&sources, chrono::Utc::now());
        self.worker.send(Job::ReplaceCalendarTerms(names));
    }

    fn sources_in_use(&self) -> Vec<calendar::Source> {
        self.settings.calendars_in_use().filter_map(|f| self.calendar_sources.get(&f.id).cloned()).collect()
    }

    fn current_event(&self) -> Option<calendar::Current> {
        calendar::current(&self.sources_in_use(), chrono::Utc::now())
    }

    /// Work out what's on and next from the last fetch, every minute as
    /// UpcomingMeetings does, and show it.
    fn refresh_calendar(&mut self) {
        let sources = self.sources_in_use();
        let now = chrono::Utc::now();
        self.calendar_upcoming = calendar::upcoming(&sources, now, 8.0, 3);
        let midnight = chrono::Local::now()
            .date_naive()
            .succ_opt()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .and_then(|t| chrono::TimeZone::from_local_datetime(&chrono::Local, &t).earliest());
        let hours = midnight.map(|m| (m.timestamp() - now.timestamp()) as f64 / 3600.0).unwrap_or(8.0);
        self.calendar_today = calendar::upcoming(&sources, now, hours, 6);
        self.meeting_changed();
    }

    /// The meeting on the calendar worth offering on the pill: on now or
    /// starting within ten minutes, and not waved away (updateMeetingPrompt).
    fn calendar_prompt(&self) -> Option<calendar::Upcoming> {
        let now = chrono::Utc::now().timestamp();
        calendar::next(&self.calendar_upcoming, now)
            .filter(|m| !self.dismissed_prompts.contains(&m.id) && (m.is_now(now) || m.start - now <= 10 * 60))
            .cloned()
    }

    /// What the idle pill offers: a call that was just noticed, or else the
    /// meeting that's on or about to start.
    fn update_prompt(&mut self) {
        self.prompt_meeting = None;
        if self.meetings.phase != crate::meetings::phase::Phase::Idle {
            return self.pill.set_prompt(None);
        }
        if let Some(title) = self.meetings.prompt() {
            return self.pill.set_prompt(Some(Prompt { title, when: String::new(), action: "Record".into() }));
        }
        let Some(meeting) = self.calendar_prompt() else { return self.pill.set_prompt(None) };
        let now = chrono::Utc::now().timestamp();
        let action = if meeting.join_url.is_some() { "Join and Record" } else { "Record" };
        self.pill.set_prompt(Some(Prompt { title: meeting.title.clone(), when: meeting.when(now), action: action.into() }));
        self.prompt_meeting = Some(meeting);
    }

    /// Open a meeting's call link, if it has one, and record it.
    fn join_and_record(&mut self, meeting: calendar::Upcoming) {
        self.dismissed_prompts.insert(meeting.id.clone());
        if let Some(url) = &meeting.join_url {
            crate::ui::data::open_url(url);
        }
        self.start_meeting(Some(meeting.title));
    }

    fn calendar_state(&self) -> ipc::CalendarStatus {
        let mut feeds: Vec<ipc::FeedStatus> = self
            .settings
            .calendar_feeds
            .iter()
            .map(|f| self.calendar_status.get(&f.id).cloned().unwrap_or_else(|| ipc::FeedStatus { id: f.id.clone(), ..Default::default() }))
            .collect();
        feeds.dedup_by(|a, b| a.id == b.id);
        ipc::CalendarStatus { feeds, upcoming: self.calendar_upcoming.clone(), today: self.calendar_today.clone() }
    }

    /// A notification from the tray icon. Clicking it starts the meeting.
    fn balloon(&mut self, title: &str, text: &str) {
        if !self.icon_added {
            return;
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO | NIIF_RESPECT_QUIET_TIME,
            ..Default::default()
        };
        fill_tip(&mut data.szInfoTitle, title);
        fill_tip(&mut data.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    /// The menu's meeting item.
    fn toggle_meeting(&mut self) {
        if self.meetings.is_recording() {
            self.stop_meeting();
        } else {
            self.start_meeting(None);
        }
    }

    /// A fnspeak:// link. As on the Mac, links wait while the engine loads,
    /// since a link can be what started FnSpeak.
    fn on_link(&mut self, url: String) {
        if self.status == Status::Loading {
            self.waiting_links.push(url);
            return;
        }
        // Only the command is logged: a link's text can be anything.
        let host =
            url.get(8..).unwrap_or_default().trim_start_matches('/').split(['/', '?', '#']).next().unwrap_or_default().to_lowercase();
        let Some(link) = links::parse(&url) else {
            log::info!("Unknown link: fnspeak://{host}");
            return;
        };
        if link.is_command() && !self.settings.url_commands_enabled {
            log::info!("Ignored fnspeak://{host} link: links are off in Settings");
            return;
        }
        log::info!("Link: fnspeak://{host}");
        match link {
            Link::Note(text) => {
                let _ = self.save_note(&text, NoteSource::Quick);
            }
            Link::Dictate => self.toggle_dictation(),
            Link::Open(page) => ipc::open_window(&page),
            Link::StartMeeting(title) => self.start_meeting(title),
            Link::StopMeeting => self.stop_meeting(),
            Link::OpenMeeting(id) => ipc::open_window(&format!("meeting:{id}")),
            Link::SignIn { token } => self.on_sign_in(token),
            Link::Pair(fields) => self.on_pair(fields),
        }
    }

    /// A pairing code opened on this PC. The code is for the phone to scan
    /// (the Mac ignores one opened on it), so show where this PC's own is.
    /// Nothing in it is logged or kept.
    fn on_pair(&mut self, _fields: Vec<(String, String)>) {
        log::info!("A pairing link arrived; pairing codes are for the iPhone to scan, so opening the iPhone tab");
        ipc::open_window("phone");
    }

    /// Save text as a note now, titled by its first line, then have the
    /// cleanup model write a better title when that's on, as the notes bar
    /// does on the Mac. The note's id, or why it couldn't be saved.
    fn save_note(&mut self, text: &str, source: NoteSource) -> Result<i64, String> {
        let Some(store) = &self.notes else { return Err("notes aren't available".into()) };
        let note = store
            .create_text(text, source, &self.settings.notes_export_folder)
            .inspect_err(|e| log::error!("Couldn't save a note: {e}"))?;
        log::info!("Saved note {}", note.id);
        integrations::note_created(&note);
        if self.settings.notes_auto_title {
            self.worker.send(Job::Retitle { id: note.id, current: note.title, export_folder: self.settings.notes_export_folder.clone() });
        }
        Ok(note.id)
    }

    // ---- The notes bar ----

    /// The notes shortcut, registered with Windows rather than watched by the
    /// keyboard hook, as NotesHotkey.swift uses RegisterEventHotKey. Not when
    /// it's the dictation hotkey too, or a lone modifier key.
    fn register_notes_hotkey(&mut self) {
        let key = self.settings.notes_hotkey();
        let wanted = (!self.settings.notes_hotkey_conflicts() && !key.is_modifier_only()).then_some(key);
        if wanted == self.notes_hotkey && self.notes_hotkey_problem.is_none() {
            return;
        }
        unsafe {
            let _ = UnregisterHotKey(Some(self.window), NOTES_HOTKEY);
        }
        self.notes_hotkey = None;
        self.notes_hotkey_problem = None;
        if let Some(key) = wanted {
            let modifiers = HOT_KEY_MODIFIERS(key.register_modifiers()) | MOD_NOREPEAT;
            match unsafe { RegisterHotKey(Some(self.window), NOTES_HOTKEY, modifiers, key.vk) } {
                Ok(()) => self.notes_hotkey = Some(key),
                Err(e) => {
                    log::warn!("Couldn't register the notes shortcut {}: {e}", key.display_name());
                    self.notes_hotkey_problem = Some(format!("{} is in use by another app. Pick another shortcut.", key.display_name()));
                }
            }
        }
        self.write_status();
    }

    fn bar_look(&self) -> bar::Look {
        let dark = match self.settings.appearance.as_str() {
            "dark" => true,
            "light" => false,
            _ => win::apps_use_dark_theme(),
        };
        bar::Look { position: self.settings.notes_bar_position.clone(), overlay_position: self.settings.overlay_position.clone(), dark }
    }

    /// The shortcut: open the bar already listening. Pressed again it stops
    /// listening, so the words land in the bar, and once more puts it away
    /// (NotesBar.shortcutPressed).
    fn notes_shortcut(&mut self, pressed: Instant) {
        let open = self.notes_bar.has_focus();
        if !self.settings.notes_auto_listen {
            return if open { self.hide_notes_bar(true) } else { self.show_notes_bar(false, pressed) };
        }
        if open {
            if self.phase == Phase::Listening {
                self.notes_mic();
            } else {
                self.hide_notes_bar(true);
            }
            return;
        }
        self.show_notes_bar(true, pressed);
    }

    /// New note, from the pill, the menu or the window: the bar, listening
    /// when that's on.
    fn new_note(&mut self) {
        self.show_notes_bar(true, Instant::now());
    }

    fn show_notes_bar(&mut self, listen: bool, pressed: Instant) {
        let look = self.bar_look();
        self.notes_bar.show(&look, pressed);
        unsafe {
            SetTimer(Some(self.window), TIMER_BAR_MIC, 200, None);
        }
        if listen && self.settings.notes_auto_listen && self.phase != Phase::Listening {
            self.toggle_dictation();
            self.notes_bar.started_mic = self.phase == Phase::Listening;
        }
        self.notes_bar.set_listening(self.phase == Phase::Listening);
    }

    fn hide_notes_bar(&mut self, restore_focus: bool) {
        // A dictation the bar started has nowhere to go once it's gone.
        if self.notes_bar.started_mic && self.phase == Phase::Listening {
            keyboard::recording_ended();
            self.cancel_recording();
        }
        self.notes_bar.started_mic = false;
        self.notes_bar.save_after_dictation = false;
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_BAR_MIC);
            let _ = KillTimer(Some(self.window), TIMER_BAR_SEARCH);
        }
        self.notes_bar.hide(restore_focus);
    }

    /// The bar's microphone: start or finish a dictation into it.
    fn notes_mic(&mut self) {
        self.toggle_dictation();
        self.notes_bar.set_listening(self.phase == Phase::Listening);
    }

    fn on_notes_bar(&mut self, code: usize) {
        match code {
            bar::BAR_SUBMIT => self.submit_note(),
            bar::BAR_CLOSE => self.hide_notes_bar(true),
            bar::BAR_MIC => self.notes_mic(),
            bar::BAR_OPEN => self.open_bar_hit(),
            bar::BAR_TEXT => unsafe {
                if self.notes_bar.query().is_some() {
                    SetTimer(Some(self.window), TIMER_BAR_SEARCH, 120, None);
                }
            },
            // Clicked away from an empty bar: put it away. With text in it,
            // leave it up so nothing is lost.
            bar::BAR_DEACTIVATED
                if self.notes_bar.is_visible() && self.notes_bar.phase == BarPhase::Editing && self.notes_bar.text().trim().is_empty() =>
            {
                self.hide_notes_bar(false);
            }
            _ => {}
        }
    }

    fn search_bar(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_BAR_SEARCH);
        }
        let Some(query) = self.notes_bar.query() else { return };
        let hits = self.notes.as_ref().map(|s| s.search(&query, 5)).unwrap_or_default();
        self.notes_bar.set_hits(hits);
    }

    /// Enter in the bar (NotesBar.submit).
    fn submit_note(&mut self) {
        if self.notes_bar.query().is_some() {
            return self.open_bar_hit();
        }
        // Still talking: finish the dictation first, and save when it lands.
        if self.notes_bar.phase == BarPhase::Editing && self.phase == Phase::Listening {
            self.notes_bar.save_after_dictation = true;
            self.notes_bar.started_mic = false;
            return self.notes_mic();
        }
        let text = self.notes_bar.text().trim().to_string();
        if text.is_empty() || self.notes_bar.phase != BarPhase::Editing {
            return;
        }
        self.notes_bar.set_phase(BarPhase::Saving);
        match self.save_note(&text, NoteSource::Quick) {
            Ok(_) => {
                self.notes_bar.set_phase(BarPhase::Saved);
                unsafe {
                    SetTimer(Some(self.window), TIMER_BAR_SAVED, 600, None);
                }
            }
            Err(e) => {
                self.notes_bar.set_phase(BarPhase::Editing);
                self.notes_bar.set_error(Some(format!("Couldn't save: {e}")));
            }
        }
    }

    /// Open the chosen search hit: a note on the Notes page, a meeting on
    /// the Meetings page.
    fn open_bar_hit(&mut self) {
        let Some(hit) = self.notes_bar.selected_hit() else { return };
        let page = match (hit.note_id, hit.meeting_id) {
            (Some(id), _) => format!("note:{id}"),
            (None, Some(id)) => format!("meeting:{id}"),
            (None, None) => "notesPage".into(),
        };
        self.notes_bar.reset();
        self.hide_notes_bar(false);
        ipc::open_window(&page);
    }

    fn on_engine(&mut self, event: Event) {
        match event {
            Event::Status(status) => {
                if let Status::Ready { cleanup_warning: Some(w) } = &status {
                    log::warn!("{w}");
                }
                self.status = status;
                self.update_icon();
                self.write_status();
                if self.status != Status::Loading {
                    for url in std::mem::take(&mut self.waiting_links) {
                        self.on_link(url);
                    }
                }
                // Calendar names fetched while the engine loaded go in now.
                if matches!(self.status, Status::Ready { .. }) && self.settings.index_calendar && !self.calendar_sources.is_empty() {
                    self.index_calendar();
                }
                // The first time the engine is up, sync (SyncEngine.start).
                if matches!(self.status, Status::Ready { .. }) && !self.synced_once {
                    self.synced_once = true;
                    self.request_sync();
                }
            }
            Event::Dictated { id, result } => self.on_dictated(id, result),
            Event::Learned(learned) => self.on_learned(learned),
            Event::MeetingStarted(result) => {
                self.meetings.started(result, &self.settings);
                self.meeting_changed();
            }
            Event::MeetingFinished { id, result, kept } => {
                self.meetings.finished(id, result, kept, &self.settings);
                self.meeting_changed();
                // The finished meeting goes up now.
                self.request_sync();
            }
            Event::Summarized { id, result } => {
                self.meetings.summarized(id, result);
                self.meeting_changed();
            }
            Event::ShutDown => unsafe {
                PostQuitMessage(0);
            },
        }
    }

    /// The machine is going to sleep, the session locked or was taken over:
    /// drop the recording, and forget which keys were down.
    fn interrupted(&mut self, why: &str) {
        log::info!("{why}: stopping any recording and resetting the hotkey");
        if self.phase == Phase::Listening {
            self.cancel_recording();
        }
        keyboard::reset();
    }
}

unsafe extern "system" fn window_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            // NOTIFYICON_VERSION_4 puts the event in the low word of lParam.
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_CONTEXTMENU | WM_RBUTTONUP => {
                    with_app(|a| a.show_menu());
                }
                WM_LBUTTONUP | NIN_SELECT_ | NIN_KEYSELECT_ => {
                    with_app(|a| a.show_menu());
                }
                WM_LBUTTONDBLCLK => ipc::open_window("home"),
                NIN_BALLOONUSERCLICK_ => {
                    with_app(|a| a.start_meeting(None));
                }
                _ => {}
            }
            LRESULT(0)
        }
        keyboard::WM_HOTKEY_ACTION => {
            if let Some(action) = keyboard::action_from(wparam.0) {
                with_app(|a| a.on_hotkey(action));
            }
            LRESULT(0)
        }
        keyboard::WM_HOTKEY_BLOCKED => {
            with_app(|a| a.pill.show(State::Message("FnSpeak can't hear the hotkey in apps running as administrator".into())));
            LRESULT(0)
        }
        overlay::WM_OVERLAY_CLICK => {
            with_app(|a| a.on_overlay_click(wparam.0));
            LRESULT(0)
        }
        bar::WM_NOTES_BAR => {
            with_app(|a| a.on_notes_bar(wparam.0));
            LRESULT(0)
        }
        // The notes shortcut, unless the hotkey recorder is listening for keys.
        WM_HOTKEY if wparam.0 as i32 == NOTES_HOTKEY => {
            if !keyboard::shared().suspended.load(Ordering::Relaxed) {
                let pressed = Instant::now();
                with_app(|a| a.notes_shortcut(pressed));
            }
            LRESULT(0)
        }
        WM_ENGINE | WM_INSERTED | WM_REQUEST => {
            let items: Vec<Inbox> = inbox().lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
            for item in items {
                match item {
                    Inbox::Engine(event) => {
                        with_app(|a| a.on_engine(event));
                    }
                    Inbox::Inserted { outcome, text, raw, recent, pid, watch, copy_bar } => {
                        with_app(|a| a.on_inserted(outcome, text, raw, recent, pid, watch, copy_bar));
                    }
                    Inbox::Request(request) => {
                        with_app(|a| a.on_request(request));
                    }
                    Inbox::Meeting(meeting::Notice::CallChecked(call)) => {
                        with_app(|a| a.call_checked(call));
                    }
                    Inbox::Meeting(notice) => {
                        with_app(|a| {
                            a.meetings.notice(notice);
                            a.meeting_changed();
                        });
                    }
                    Inbox::Sync(report) => {
                        with_app(|a| a.on_sync(report));
                    }
                    Inbox::SignedIn(result) => {
                        with_app(|a| a.signed_in(result));
                    }
                    Inbox::Calendars(fetched) => {
                        with_app(|a| a.on_calendars(fetched));
                    }
                    Inbox::Phone(notice) => {
                        // A request that arrives as the tray goes away is
                        // dropped, and its connection tells the phone so.
                        with_app(|a| a.on_phone(notice));
                    }
                }
            }
            LRESULT(0)
        }
        // A request from the window or a second launch. The sender waits
        // for the answer, so it's queued and dealt with after.
        WM_COPYDATA => match ipc::received_request(lparam) {
            Some(request) => {
                post_inbox(window.0 as isize, Inbox::Request(request), WM_REQUEST);
                LRESULT(1)
            }
            None => LRESULT(0),
        },
        WM_MIC_ERROR => {
            // The microphone went away mid-recording: keep what was heard.
            with_app(|a| {
                if a.phase == Phase::Listening {
                    keyboard::recording_ended();
                    let short = a.recording.as_ref().map(|r| r.meter.peak() == 0.0).unwrap_or(true);
                    a.finish_recording();
                    if short {
                        a.pill.show(State::Error("The microphone was disconnected".into()));
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_LEVEL => {
                    with_app(|a| a.on_level());
                }
                TIMER_WATCH => {
                    with_app(|a| a.on_watch_tick());
                }
                TIMER_BAR_SEARCH => {
                    with_app(|a| a.search_bar());
                }
                TIMER_BAR_SAVED => {
                    let _ = KillTimer(Some(window), TIMER_BAR_SAVED);
                    with_app(|a| {
                        if a.notes_bar.phase == BarPhase::Saved {
                            a.hide_notes_bar(true);
                        }
                    });
                }
                TIMER_DETECT => {
                    with_app(|a| a.look_for_call());
                }
                TIMER_SYNC => {
                    with_app(|a| a.request_sync());
                }
                TIMER_SYNC_WATCH => {
                    with_app(|a| a.watch_notes());
                }
                TIMER_CALENDAR => {
                    with_app(|a| a.refresh_calendar());
                }
                TIMER_CALENDAR_FETCH => {
                    with_app(|a| a.fetch_calendars());
                }
                TIMER_BAR_MIC => {
                    with_app(|a| a.notes_bar.set_listening(a.phase == Phase::Listening));
                }
                99 => PostQuitMessage(0),
                _ => {}
            }
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            const WTS_CONSOLE_CONNECT: usize = 1;
            const WTS_CONSOLE_DISCONNECT: usize = 2;
            const WTS_REMOTE_CONNECT: usize = 3;
            const WTS_REMOTE_DISCONNECT: usize = 4;
            const WTS_SESSION_LOCK: usize = 7;
            const WTS_SESSION_UNLOCK: usize = 8;
            match wparam.0 {
                WTS_SESSION_LOCK => {
                    with_app(|a| a.interrupted("The session was locked"));
                }
                WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
                    with_app(|a| a.interrupted("The session was disconnected"));
                }
                WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => {
                    keyboard::reset();
                    keyboard::reinstall();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            match wparam.0 as u32 {
                PBT_APMSUSPEND => {
                    with_app(|a| a.interrupted("Going to sleep"));
                }
                PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => {
                    keyboard::reset();
                    keyboard::reinstall();
                }
                _ => {}
            }
            LRESULT(1)
        }
        // `taskkill` without /F, or anything else asking politely.
        WM_CLOSE => {
            with_app(|a| a.quit());
            LRESULT(0)
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            with_app(|a| {
                a.remove_icon();
                a.worker.send(Job::Shutdown);
            });
            std::thread::sleep(Duration::from_millis(500));
            LRESULT(0)
        }
        _ => {
            let handled = with_app(|a| {
                if msg == a.taskbar_created {
                    // Explorer restarted: the icon has to be added again.
                    a.icon_added = false;
                    a.update_icon();
                    true
                } else if msg == a.msg_settings {
                    a.settings_changed();
                    true
                } else if msg == a.msg_clear_recents {
                    a.recent.clear();
                    true
                } else if msg == a.msg_reconfigure {
                    a.settings = Settings::load(&paths::settings_file());
                    a.worker.send(Job::Reconfigure(Box::new(a.settings.clone())));
                    true
                } else if msg == a.msg_reload {
                    a.settings = Settings::load(&paths::settings_file());
                    a.worker.send(Job::Load(Box::new(a.settings.clone())));
                    true
                } else if msg == a.msg_word_packs {
                    // A pack turned on or off in the window: apply this PC's
                    // column, and send the change to the other devices now.
                    a.worker.send(Job::Refresh(Box::new(a.settings.clone())));
                    a.request_sync();
                    true
                } else if msg == a.msg_suspend {
                    keyboard::shared().suspended.store(wparam.0 != 0, Ordering::Relaxed);
                    true
                } else if msg == a.msg_show {
                    ipc::open_window("home");
                    true
                } else if msg == a.msg_quit {
                    a.quit();
                    true
                } else if msg == a.msg_pause {
                    a.toggle_pause();
                    true
                } else {
                    false
                }
            });
            if handled == Some(true) {
                LRESULT(0)
            } else {
                DefWindowProcW(window, msg, wparam, lparam)
            }
        }
    }
}
