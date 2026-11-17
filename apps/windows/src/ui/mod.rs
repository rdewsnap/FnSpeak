// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The main window, the settings window and onboarding, after
//! MainWindowController.swift, SettingsView.swift and Onboarding.swift.
//!
//! It's the same exe run with `--window`, so the tray process stays small
//! and steady. Changes are saved to settings.json at once and the tray is
//! told to read them again.

pub(crate) mod account;
pub(crate) mod data;
pub mod dock;
mod kit;
mod meetings;
mod notes;
mod onboarding;
mod pages;
pub(crate) mod settings;
mod theme;

use crate::config::Settings;
use crate::download::{self, Item, Task};
use crate::{audio, ipc, paths};
use data::Data;
use eframe::egui::{self, Align, Align2, CornerRadius, Layout, Rect, Sense, Stroke, Vec2};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use theme::{fonts, icon, p};
use windows::Win32::Foundation::HWND;

/// A page of the main window or a tab of the settings window, in the
/// Mac's order and with its names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Home,
    History,
    MeetingsPage,
    NotesPage,
    Style,
    General,
    Dictation,
    Cleanup,
    Vocabulary,
    Snippets,
    Context,
    Notes,
    Meetings,
    Integrations,
    Mcp,
    Phone,
    Account,
    Privacy,
    Advanced,
    About,
}

impl Tab {
    /// The top of the sidebar: what you use, as opposed to what you set once.
    pub const MAIN: [Tab; 6] = [Tab::Home, Tab::MeetingsPage, Tab::NotesPage, Tab::Vocabulary, Tab::Snippets, Tab::Style];
    pub const SETTINGS: [Tab; 13] = [
        Tab::General,
        Tab::Dictation,
        Tab::Cleanup,
        Tab::Context,
        Tab::Notes,
        Tab::Meetings,
        Tab::Integrations,
        Tab::Mcp,
        Tab::Phone,
        Tab::Account,
        Tab::Privacy,
        Tab::Advanced,
        Tab::About,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Tab::Home => "home",
            Tab::History => "history",
            Tab::MeetingsPage => "meetingsPage",
            Tab::NotesPage => "notesPage",
            Tab::Style => "style",
            Tab::General => "general",
            Tab::Dictation => "dictation",
            Tab::Cleanup => "cleanup",
            Tab::Vocabulary => "vocabulary",
            Tab::Snippets => "snippets",
            Tab::Context => "context",
            Tab::Notes => "notes",
            Tab::Meetings => "meetings",
            Tab::Integrations => "integrations",
            Tab::Mcp => "mcp",
            Tab::Phone => "phone",
            Tab::Account => "account",
            Tab::Privacy => "privacy",
            Tab::Advanced => "advanced",
            Tab::About => "about",
        }
    }

    pub fn from_key(key: &str) -> Option<Tab> {
        Tab::MAIN.iter().chain(Tab::SETTINGS.iter()).chain([Tab::History].iter()).copied().find(|t| t.key().eq_ignore_ascii_case(key))
    }

    pub fn title(self) -> &'static str {
        match self {
            Tab::Home => "Home",
            Tab::History => "History",
            Tab::MeetingsPage => "Meetings",
            Tab::NotesPage => "Notes",
            Tab::Style => "Style",
            Tab::General => "General",
            Tab::Dictation => "Dictation",
            Tab::Cleanup => "Cleanup",
            Tab::Vocabulary => "Vocabulary",
            Tab::Snippets => "Snippets",
            Tab::Context => "Context",
            Tab::Notes => "Notes",
            Tab::Meetings => "Meetings",
            Tab::Integrations => "Connectors",
            Tab::Mcp => "MCP",
            Tab::Phone => "iPhone",
            Tab::Account => "Account",
            Tab::Privacy => "Privacy",
            Tab::Advanced => "Advanced",
            Tab::About => "About",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Tab::Home => icon::HOME,
            Tab::History => icon::HISTORY,
            Tab::MeetingsPage => icon::RECORD,
            Tab::NotesPage | Tab::Notes => icon::NOTE,
            Tab::Style => icon::STYLE,
            Tab::General => icon::GEAR,
            Tab::Dictation => icon::MIC,
            Tab::Cleanup => icon::WAND,
            Tab::Vocabulary => icon::BOOK,
            Tab::Snippets => icon::SNIPPET,
            Tab::Context => icon::WINDOW,
            Tab::Meetings => icon::PEOPLE,
            Tab::Integrations => icon::PUZZLE,
            Tab::Mcp => icon::SPARKLE,
            Tab::Phone => icon::PHONE,
            Tab::Account => icon::PERSON,
            Tab::Privacy => icon::HAND,
            Tab::Advanced => icon::SLIDERS,
            Tab::About => icon::INFO,
        }
    }

    /// One line under the page title.
    pub fn subtitle(self) -> Option<&'static str> {
        Some(match self {
            Tab::Home | Tab::History | Tab::MeetingsPage | Tab::NotesPage | Tab::About => return None,
            Tab::Style => "How FnSpeak should write in each kind of app.",
            Tab::Snippets => "Say a snippet's trigger while dictating and its text is typed in its place.",
            Tab::General => "Startup, where FnSpeak shows up, and the pill.",
            Tab::Dictation => "The hotkey, how it's triggered, and your microphone.",
            Tab::Cleanup => "What tidies the transcript after it's heard.",
            Tab::Vocabulary => "Names and terms FnSpeak spells your way.",
            Tab::Context => "What FnSpeak reads to get names and tone right.",
            Tab::Notes => "The notes bar and where notes are kept.",
            Tab::Meetings => "Recording, transcripts and summaries.",
            Tab::Integrations => "Calendars, AI assistants and where your notes can go.",
            Tab::Mcp => "Let your AI search your notes, meetings and dictations.",
            Tab::Phone => "Dictate on your iPhone and let this PC turn it into text.",
            Tab::Account => "Optional. Everything works on this PC without one.",
            Tab::Privacy => "What stays on this PC, and what you can delete.",
            Tab::Advanced => "Speech engine, models and troubleshooting.",
        })
    }

    pub fn is_settings(self) -> bool {
        Tab::SETTINGS.contains(&self)
    }
}

pub const HELP_URL: &str = "https://github.com/rdewsnap/FnSpeak#readme";
pub const REPO_URL: &str = "https://github.com/rdewsnap/FnSpeak";
pub const RELEASES_URL: &str = "https://github.com/rdewsnap/FnSpeak/releases";

/// Which shortcut the recorder is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderFor {
    Dictation,
    Notes,
}

/// The hotkey recorder, after HotkeyRecorder.swift.
pub struct Recorder {
    pub target: RecorderFor,
    /// Keys down on the last look.
    down: [bool; 256],
    /// A modifier key down on its own; it becomes the shortcut if released
    /// without anything else.
    pending_modifier: Option<u32>,
    pub error: Option<String>,
    started: Instant,
}

pub struct App {
    pub settings: Settings,
    saved: Settings,
    pub data: Data,
    pub page: Tab,
    pub settings_page: Tab,
    pub settings_open: bool,
    pub onboarding: Option<onboarding::Onboarding>,
    pub status: Option<ipc::Status>,
    status_checked: Instant,
    pub downloads: HashMap<Item, Task>,
    pub meter: Option<audio::Recording>,
    pub meter_device: String,
    pub recorder: Option<Recorder>,
    pub pages: pages::State,
    pub notes_page: notes::State,
    pub meetings_page: meetings::State,
    pub tabs: settings::State,
    pub hardware: Option<data::Hardware>,
    pub running_apps: Vec<(String, String)>,
    pub account: account::Model,
    applied_dark: Option<bool>,
}

impl App {
    fn new(cc: &eframe::CreationContext, page: Option<String>) -> App {
        theme::install_fonts(&cc.egui_ctx);
        let settings = Settings::load(&paths::settings_file());
        let onboarding = (page.as_deref() == Some("onboarding")).then(onboarding::Onboarding::new);
        let mut app = App {
            saved: settings.clone(),
            settings,
            data: Data::open(),
            page: Tab::Home,
            settings_page: Tab::General,
            settings_open: false,
            onboarding,
            status: ipc::read_status(),
            status_checked: Instant::now(),
            downloads: HashMap::new(),
            meter: None,
            meter_device: String::new(),
            recorder: None,
            pages: pages::State::default(),
            notes_page: notes::State::default(),
            meetings_page: meetings::State::default(),
            tabs: settings::State::default(),
            hardware: None,
            running_apps: Vec::new(),
            account: account::Model::default(),
            applied_dark: None,
        };
        app.settings_page = Tab::from_key(&app.settings.settings_tab).filter(|t| t.is_settings()).unwrap_or(Tab::General);
        if let Some(page) = &page {
            app.open_page(page);
        }
        app
    }

    /// A page asked for by key: a tab's, `note:<id>` for one note, or
    /// `meeting:<id>` for one meeting.
    fn open_page(&mut self, key: &str) {
        if let Some(id) = key.strip_prefix("note:").and_then(|id| id.parse().ok()) {
            self.go(Tab::NotesPage);
            notes::select(self, id);
        } else if let Some(id) = key.strip_prefix("meeting:").and_then(|id| id.parse().ok()) {
            self.go(Tab::MeetingsPage);
            meetings::select(self, id);
        } else if let Some(tab) = Tab::from_key(key) {
            self.go(tab);
        }
    }

    /// Go anywhere: settings tabs open the settings window, pages the main one.
    pub fn go(&mut self, tab: Tab) {
        if self.page == Tab::NotesPage && tab != Tab::NotesPage && !tab.is_settings() {
            notes::flush(self);
        }
        if self.page == Tab::MeetingsPage && tab != Tab::MeetingsPage && !tab.is_settings() {
            meetings::flush(self);
        }
        if tab.is_settings() {
            self.settings_page = tab;
            self.settings_open = true;
            if self.settings.settings_tab != tab.key() {
                self.settings.settings_tab = tab.key().into();
            }
        } else {
            self.page = tab;
        }
    }

    /// Save settings that changed and tell the tray.
    pub fn commit(&mut self) {
        if self.settings != self.saved {
            if let Err(e) = self.settings.save(&paths::settings_file()) {
                log::error!("Couldn't save settings: {e}");
            }
            self.saved = self.settings.clone();
            ipc::tell_tray(ipc::SETTINGS_CHANGED, 0);
        }
    }

    /// The tray's engine state, looked at every second.
    fn refresh_status(&mut self) {
        if self.status_checked.elapsed() > Duration::from_secs(1) {
            self.status = ipc::read_status();
            self.status_checked = Instant::now();
            // Another process (the tray menu) may have changed settings.
            let disk = Settings::load(&paths::settings_file());
            if disk != self.saved {
                let keep_tab = self.settings.settings_tab.clone();
                self.settings = disk.clone();
                self.settings.settings_tab = keep_tab;
                self.saved = disk;
            }
        }
    }

    pub fn engine_state(&self) -> &str {
        match &self.status {
            None => "stopped",
            Some(s) => s.engine.as_str(),
        }
    }

    /// The engine's state in words, for the sidebar and Home (EngineSummary).
    pub fn summary_short(&self) -> &'static str {
        if self.settings.paused {
            return "Paused";
        }
        match &self.status {
            None => "Not running",
            Some(s) => match s.engine.as_str() {
                "loading" => "Loading…",
                "failed" => "Needs attention",
                _ if s.cleanup_warning.is_some() => "Ready, filter only",
                _ => "Ready",
            },
        }
    }

    pub fn summary_color(&self) -> egui::Color32 {
        let pal = p();
        if self.settings.paused {
            return pal.text_faint;
        }
        match &self.status {
            None => pal.critical,
            Some(s) => match s.engine.as_str() {
                "loading" => pal.warning,
                "failed" => pal.critical,
                _ if s.cleanup_warning.is_some() => pal.warning,
                _ => pal.good,
            },
        }
    }

    /// Start a model download; the tray reloads when it lands.
    pub fn download(&mut self, item: Item) {
        if self.downloads.get(&item).is_some_and(|t| matches!(t.state(), download::State::Downloading(_) | download::State::Unpacking)) {
            return;
        }
        let task = download::start(item, |item, ok| {
            if ok && matches!(item, Item::Parakeet | Item::Whisper) {
                ipc::tell_tray(ipc::RELOAD_ENGINE, 0);
            }
            // Cleanup pieces only need the cleaner rebuilt, not the speech model.
            if ok && matches!(item, Item::Cleanup | Item::General | Item::LlamaServer) {
                ipc::tell_tray(ipc::RECONFIGURE_CLEANUP, 0);
            }
        });
        self.downloads.insert(item, task);
    }

    pub fn download_state(&self, item: Item) -> download::State {
        self.downloads.get(&item).map(Task::state).unwrap_or(download::State::Idle)
    }

    pub fn cancel_download(&mut self, item: Item) {
        if let Some(task) = self.downloads.remove(&item) {
            task.cancel();
        }
    }

    /// Run the microphone level meter while the Dictation tab is open.
    pub fn meter_level(&mut self) -> f32 {
        if self.meter.is_none() || self.meter_device != self.settings.microphone_id {
            if let Some(old) = self.meter.take() {
                old.stop();
            }
            self.meter_device = self.settings.microphone_id.clone();
            self.meter = audio::start(&self.meter_device, |_| {}, |_| {}).ok();
        }
        self.meter.as_ref().map(|m| m.meter.level()).unwrap_or(0.0)
    }

    pub fn stop_meter(&mut self) {
        if let Some(m) = self.meter.take() {
            m.stop();
        }
    }

    pub fn start_recorder(&mut self, target: RecorderFor) {
        // The tray's hook would otherwise act on (and hold back) the keys
        // pressed, and its notes shortcut open the bar.
        ipc::tell_tray(ipc::SUSPEND_HOTKEY, 1);
        let mut down = [false; 256];
        for (vk, slot) in down.iter_mut().enumerate() {
            *slot = key_down(vk as u32);
        }
        self.recorder = Some(Recorder { target, down, pending_modifier: None, error: None, started: Instant::now() });
    }

    pub fn stop_recorder(&mut self) {
        if self.recorder.take().is_some() {
            ipc::tell_tray(ipc::SUSPEND_HOTKEY, 0);
        }
    }

    /// Look at the keyboard and capture the next shortcut: a key with
    /// modifiers, a function key, or a lone modifier key tapped on its own.
    fn poll_recorder(&mut self) {
        use crate::config::{mods, vk, Hotkey};
        let Some(rec) = self.recorder.as_mut() else { return };
        let side_specific = [vk::LSHIFT, vk::RSHIFT, vk::LCONTROL, vk::RCONTROL, vk::LMENU, vk::RMENU, vk::LWIN, vk::RWIN];
        let held_mods = |except: u32| -> u32 {
            side_specific.iter().filter(|&&k| k != except && key_down(k)).filter_map(|&k| Hotkey::modifier_bit(k)).fold(0, |a, b| a | b)
        };
        let mut captured = None;
        for code in 8u32..255 {
            // Mouse buttons and the side-agnostic modifier codes.
            if matches!(code, 0x10..=0x12) {
                continue;
            }
            let now = key_down(code);
            let was = rec.down[code as usize];
            rec.down[code as usize] = now;
            if now == was || rec.started.elapsed() < Duration::from_millis(150) {
                continue;
            }
            if Hotkey::is_modifier_key(code) {
                if now {
                    rec.pending_modifier = (held_mods(code) == 0).then_some(code);
                } else if rec.pending_modifier == Some(code) {
                    captured = Some(Hotkey { vk: code, modifiers: 0 });
                }
                continue;
            }
            if !now {
                continue;
            }
            rec.pending_modifier = None;
            if code == vk::ESCAPE {
                self.stop_recorder();
                return;
            }
            let modifiers = held_mods(code) & mods::ALL;
            match Hotkey::problem(code, modifiers) {
                Some(problem) => rec.error = Some(problem.into()),
                None => captured = Some(Hotkey { vk: code, modifiers }),
            }
        }
        if let Some(key) = captured {
            let target = rec.target;
            self.stop_recorder();
            match target {
                RecorderFor::Dictation => self.settings.set_custom_hotkey(key),
                // Windows can't register a lone modifier key as a shortcut.
                RecorderFor::Notes if key.is_modifier_only() => {
                    self.tabs.notes_shortcut_error = Some("Use a key with modifiers, like Ctrl+Alt+Space.".into())
                }
                RecorderFor::Notes => {
                    self.tabs.notes_shortcut_error = None;
                    self.settings.set_notes_hotkey(key);
                }
            }
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let dark = match self.settings.appearance.as_str() {
            "light" => false,
            "dark" => true,
            _ => ctx.system_theme().map(|t| t == egui::Theme::Dark).unwrap_or(false),
        };
        let palette = if dark { theme::DARK } else { theme::LIGHT };
        theme::set(palette);
        if self.applied_dark != Some(dark) {
            self.applied_dark = Some(dark);
            theme::style(ctx, palette);
        }
    }
}

fn key_down(vk: u32) -> bool {
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// A sidebar row: an icon and a title; selected is an accent wash.
pub fn sidebar_row(ui: &mut egui::Ui, title: &str, symbol: &str, selected: bool, external: bool) -> egui::Response {
    let pal = p();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    let fill = if selected {
        theme::alpha(pal.accent, 0.14)
    } else if response.hovered() {
        theme::alpha(pal.text, 0.06)
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(theme::radius::SMALL), fill);
    let icon_color = if selected { pal.accent } else { pal.text_soft };
    ui.painter().text(egui::pos2(rect.left() + 18.0, rect.center().y), Align2::CENTER_CENTER, symbol, fonts::icon(13.0), icon_color);
    let font = if selected { fonts::medium() } else { fonts::body() };
    ui.painter().text(egui::pos2(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, title, font, pal.text);
    if external {
        let color = if response.hovered() { pal.text_soft } else { pal.text_faint };
        ui.painter().text(egui::pos2(rect.right() - 12.0, rect.center().y), Align2::CENTER_CENTER, icon::OUT, fonts::icon(9.0), color);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl App {
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let pal = p();
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            kit::glyph(ui, icon::KEYBOARD, 16.0, pal.text);
            ui.add_space(-1.0);
            kit::heading(ui, "FnSpeak");
        });
        ui.add_space(12.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
            for tab in Tab::MAIN {
                // History is reached from Home, so Home stays lit while it's open.
                let selected = self.page == tab || (tab == Tab::Home && self.page == Tab::History);
                if sidebar_row(ui, tab.title(), tab.symbol(), selected, false).clicked() {
                    self.go(tab);
                }
            }
        });
        ui.add_space(14.0);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 0)).show(ui, |ui| pages::setup_checklist(self, ui));

        let bottom = 26.0 * 3.0 + 2.0 + 4.0 + 36.0;
        let space_left = ui.available_height() - bottom;
        if space_left > 0.0 {
            ui.add_space(space_left);
        }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
            if sidebar_row(ui, Tab::Integrations.title(), Tab::Integrations.symbol(), false, false).clicked() {
                self.go(Tab::Integrations);
            }
            if sidebar_row(ui, "Settings", icon::GEAR, false, false).clicked() {
                let page = self.settings_page;
                self.go(page);
            }
            if sidebar_row(ui, "Help", icon::HELP, false, true).clicked() {
                data::open_url(HELP_URL);
            }
        });
        ui.add_space(4.0);
        // One line on how things are, at the bottom; clicking goes Home.
        let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
        ui.painter().circle_filled(egui::pos2(rect.left() + 19.5, rect.center().y), 3.5, self.summary_color());
        ui.painter().text(
            egui::pos2(rect.left() + 30.0, rect.center().y),
            Align2::LEFT_CENTER,
            self.summary_short(),
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
            pal.text_soft,
        );
        ui.painter().text(
            egui::pos2(rect.right() - 16.0, rect.center().y),
            Align2::RIGHT_CENTER,
            env!("CARGO_PKG_VERSION"),
            egui::FontId::new(11.0, egui::FontFamily::Proportional),
            pal.text_faint,
        );
        if response.on_hover_text(format!("FnSpeak {}", env!("CARGO_PKG_VERSION"))).clicked() {
            self.go(Tab::Home);
        }
    }

    fn main_window(&mut self, ui: &mut egui::Ui) {
        let pal = p();
        egui::Panel::left("sidebar")
            .exact_size(theme::SIDEBAR_WIDTH)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal.sunk))
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.sunk).inner_margin(egui::Margin {
                left: 0,
                right: theme::PANEL_MARGIN as i8,
                top: theme::PANEL_MARGIN as i8,
                bottom: theme::PANEL_MARGIN as i8,
            }))
            .show(ui, |ui| {
                // The pages sit in a rounded panel with a hairline edge.
                egui::Frame::new()
                    .fill(pal.page)
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(theme::radius::LARGE))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.top_bar(ui);
                        // Notes and Meetings are a list and the chosen one
                        // side by side, so they take the whole panel rather
                        // than the page column.
                        if self.page == Tab::NotesPage {
                            notes::page(self, ui);
                        } else if self.page == Tab::MeetingsPage {
                            meetings::page(self, ui);
                        } else {
                            centered_column(ui, |ui| self.page_body(ui));
                        }
                    });
            });
    }

    /// The appearance menu at the top right, like the Mac's toolbar.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let pal = p();
        let rect = ui.max_rect();
        let button = Rect::from_min_size(egui::pos2(rect.right() - 40.0, rect.top() + 8.0), Vec2::splat(26.0));
        let response = ui.interact(button, ui.scope_id().with("appearance"), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(button, CornerRadius::same(theme::radius::SMALL), theme::alpha(pal.text, 0.07));
        }
        ui.painter().text(button.center(), Align2::CENTER_CENTER, icon::SUN, fonts::icon(13.0), pal.text_soft);
        let response = response.on_hover_text("Appearance");
        egui::Popup::menu(&response).show(|ui| {
            for (value, label) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
                if ui.selectable_label(self.settings.appearance == value, label).clicked() {
                    self.settings.appearance = value.into();
                }
            }
        });
    }

    fn page_body(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Tab::Home => pages::home(self, ui),
            Tab::History => pages::history(self, ui),
            tab => {
                kit::page_header(ui, tab.title(), tab.subtitle());
                match tab {
                    Tab::Vocabulary => pages::vocabulary(self, ui),
                    Tab::Snippets => pages::snippets(self, ui),
                    Tab::Style => pages::style(self, ui),
                    _ => {}
                }
            }
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let viewport = egui::ViewportId::from_hash_of("settings");
        let builder =
            egui::ViewportBuilder::default().with_title("Settings").with_inner_size([820.0, 620.0]).with_min_inner_size([760.0, 500.0]);
        ctx.show_viewport_immediate(viewport, builder, |ui, _class| {
            if ui.input(|i| i.viewport().close_requested()) {
                self.settings_open = false;
                self.stop_meter();
                self.stop_recorder();
            }
            let pal = p();
            egui::Panel::left("settings-sidebar")
                .exact_size(theme::SETTINGS_SIDEBAR_WIDTH)
                .resizable(false)
                .frame(egui::Frame::new().fill(pal.sunk).inner_margin(egui::Margin::symmetric(8, 0)).stroke(Stroke::new(1.0, pal.line)))
                .show(ui, |ui| {
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        kit::heading(ui, "Settings");
                    });
                    ui.add_space(10.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for tab in Tab::SETTINGS {
                        if sidebar_row(ui, tab.title(), tab.symbol(), self.settings_page == tab, false).clicked()
                            && self.settings_page != tab
                        {
                            self.stop_meter();
                            self.stop_recorder();
                            self.go(tab);
                        }
                    }
                });
            egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.page)).show(ui, |ui| {
                centered_column(ui, |ui| {
                    let tab = self.settings_page;
                    kit::page_header(ui, tab.title(), tab.subtitle());
                    settings::tab(self, ui, tab);
                });
            });
        });
    }
}

/// The page column, 600 points plus gutters, centred.
fn centered_column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().min(theme::PAGE_WIDTH + theme::GUTTER * 2.0);
    let left = ((ui.available_width() - width) / 2.0).max(0.0);
    let rect = Rect::from_min_size(ui.cursor().min + Vec2::new(left, 0.0), Vec2::new(width, ui.available_height()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)), add);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);
        self.refresh_status();
        self.poll_recorder();
        account::tick(self, &ctx);
        if let Some(page) = ipc::take_requested_page() {
            self.open_page(&page);
        }
        if let Some(mut flow) = self.onboarding.take() {
            let finished = onboarding::show(self, &mut flow, ui);
            if !finished {
                self.onboarding = Some(flow);
            } else {
                self.page = Tab::Home;
                // From the onboarding window's size to the main window's.
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(940.0, 560.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1000.0, 700.0)));
            }
        } else {
            self.main_window(ui);
            if self.settings_open {
                self.settings_window(&ctx);
            }
        }
        self.commit();
        // Keep downloads, the meter and the recorder moving.
        let busy = self.meter.is_some()
            || self.recorder.is_some()
            || self.downloads.values().any(|t| matches!(t.state(), download::State::Downloading(_) | download::State::Unpacking));
        ctx.request_repaint_after(if busy { Duration::from_millis(50) } else { Duration::from_millis(1000) });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_meter();
        self.stop_recorder();
        notes::flush(self);
        meetings::flush(self);
        self.commit();
    }
}

pub fn run(page: Option<String>) -> i32 {
    // One window at a time: a second launch brings the first forward.
    let mutex = unsafe { windows::Win32::System::Threading::CreateMutexW(None, true, &ipc::mutex_name("Window")) };
    if unsafe { windows::Win32::Foundation::GetLastError() } == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
        if let Some(page) = &page {
            let _ = std::fs::write(paths::data_dir().join("open-page"), page);
        }
        if let Some(window) = ipc::window_handle() {
            bring_forward(window);
        }
        return 0;
    }
    let onboarding = page.as_deref() == Some("onboarding");
    let size = if onboarding { [540.0, 480.0] } else { [1000.0, 700.0] };
    let min = if onboarding { [540.0, 480.0] } else { [940.0, 560.0] };
    let title = ipc::window_title();
    let mut viewport = egui::ViewportBuilder::default().with_title(&title).with_inner_size(size).with_min_inner_size(min);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let result = eframe::run_native(&title, options, Box::new(move |cc| Ok(Box::new(App::new(cc, page)))));
    drop(mutex);
    match result {
        Ok(()) => 0,
        Err(e) => {
            log::error!("The window failed: {e}");
            1
        }
    }
}

/// The app icon for the title bar: 64×64 RGBA made by
/// scripts/make-icon-windows.ps1 alongside the .ico.
fn window_icon() -> Option<egui::IconData> {
    let rgba = include_bytes!("../../assets/fnspeak-64.rgba").to_vec();
    (rgba.len() == 64 * 64 * 4).then_some(egui::IconData { rgba, width: 64, height: 64 })
}

pub fn bring_forward(window: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW};
    unsafe {
        let _ = ShowWindow(window, if IsIconic(window).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(window);
    }
}
