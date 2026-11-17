// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The meeting, docked to the side of the screen, after MeetingDock.swift:
//! it slides out of the edge the pill lives on (the right, when the pill is
//! at the top or bottom), runs the full height, and folds back into the edge
//! while the meeting carries on. Naming it, the live transcript, the
//! meeting's notes and the summary all happen here; the arrow at the top
//! hands over to the main window.
//!
//! It's `FnSpeak.exe --dock`, a process of its own like the main window, so
//! the tray's message loop never waits on drawing. The tray says what to
//! show in status.json (`meeting`); the transcript, notes and summary come
//! straight from notes.db, and what the dock asks for goes back as requests.

use super::kit::{self, Kind, Size};
use super::meetings::{action_items, segment_row, summary};
use super::theme::{self, alpha, fonts, icon, p, radius, space};
use crate::config::Settings;
use crate::ipc::{self, MeetingState};
use crate::meetings::controller::{TAB_NOTES, TAB_SUMMARY, TAB_TRANSCRIPT};
use crate::meetings::phase::Phase;
use crate::meetings::text;
use crate::notes::store::Store;
use crate::paths;
use crate::request::Request;
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Stroke, Vec2};
use fnspeak_core::notes::{Meeting, Segment};
use std::time::{Duration, Instant};

pub const WIDTH: f32 = 400.0;
/// How long sliding in or out takes.
const FOLD_TIME: f32 = 0.24;
/// How often the tray's status and the transcript are read.
const POLL: Duration = Duration::from_millis(200);
const TRANSCRIPT_EVERY: Duration = Duration::from_millis(700);
/// The pad is saved this long after the last keystroke.
const SAVE_AFTER: Duration = Duration::from_millis(500);

struct Dock {
    state: MeetingState,
    polled: Instant,
    store: Option<Store>,
    tab: &'static str,
    tab_seq: u64,
    /// The meeting being recorded or shown, with its transcript.
    meeting: Option<Meeting>,
    segments: Vec<Segment>,
    read: Instant,
    /// The meeting's pad, the meeting it belongs to, and whether it has
    /// edits not saved yet.
    pad: String,
    pad_for: Option<i64>,
    pad_dirty: bool,
    pad_edited: Instant,
    /// The title being typed before recording.
    draft: String,
    /// Where it sits: 0 folded into the edge, 1 out.
    out: f32,
    /// Folded, idle and nothing left to show, since then: time to close.
    done_since: Option<Instant>,
    on_left: bool,
    shares_edge_with_pill: bool,
    focused_setup: bool,
    applied_dark: Option<bool>,
}

fn tab_key(name: &str) -> &'static str {
    match name {
        TAB_NOTES => TAB_NOTES,
        TAB_SUMMARY => TAB_SUMMARY,
        _ => TAB_TRANSCRIPT,
    }
}

impl Dock {
    fn new(cc: &eframe::CreationContext) -> Dock {
        theme::install_fonts(&cc.egui_ctx);
        let position = Settings::load(&paths::settings_file()).overlay_position;
        let state = ipc::read_status().map(|s| s.meeting).unwrap_or_default();
        Dock {
            draft: state.title.clone(),
            tab: tab_key(&state.dock_tab),
            tab_seq: state.dock_tab_seq,
            state,
            polled: Instant::now(),
            store: Store::open(),
            meeting: None,
            segments: Vec::new(),
            read: Instant::now() - TRANSCRIPT_EVERY,
            pad: String::new(),
            pad_for: None,
            pad_dirty: false,
            pad_edited: Instant::now(),
            out: 0.0,
            done_since: None,
            on_left: position == "left",
            shares_edge_with_pill: position == "left" || position == "right",
            focused_setup: false,
            applied_dark: None,
        }
    }

    fn phase(&self) -> Phase {
        match self.state.phase.as_str() {
            "setup" => Phase::Setup,
            "starting" => Phase::Starting,
            "recording" => Phase::Recording,
            "processing" => Phase::Processing,
            _ => Phase::Idle,
        }
    }

    /// The meeting on show: the one recording or finishing, or the one just finished.
    fn meeting_id(&self) -> Option<i64> {
        self.state.id.or(self.state.finished_id)
    }

    /// Read the tray's status, and what's new in notes.db.
    fn poll(&mut self, ctx: &egui::Context) {
        if self.polled.elapsed() < POLL {
            return;
        }
        self.polled = Instant::now();
        let Some(status) = ipc::read_status() else {
            // FnSpeak quit: the meeting's over, and so is the dock.
            self.save_pad();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let was = self.phase();
        self.state = status.meeting;
        if self.state.dock_tab_seq != self.tab_seq {
            self.tab_seq = self.state.dock_tab_seq;
            self.tab = tab_key(&self.state.dock_tab);
        }
        if self.phase() == Phase::Setup && was != Phase::Setup {
            self.draft = self.state.title.clone();
            self.focused_setup = false;
        }
        // Recording stopped: the summary is about to read the pad.
        if was == Phase::Recording && self.phase() != Phase::Recording {
            self.save_pad();
        }
        let id = self.meeting_id();
        if id != self.pad_for {
            self.save_pad();
            self.pad_for = id;
            self.segments.clear();
            self.meeting = None;
            self.read = Instant::now() - TRANSCRIPT_EVERY;
        }
        let live = self.phase() == Phase::Recording;
        if self.meeting.is_none() || self.read.elapsed() >= TRANSCRIPT_EVERY || !live {
            self.read_meeting();
        }
    }

    fn read_meeting(&mut self) {
        self.read = Instant::now();
        let (Some(store), Some(id)) = (&self.store, self.meeting_id()) else { return };
        let Some((meeting, segments)) = store.meeting(id) else { return };
        if self.meeting.is_none() && !self.pad_dirty {
            self.pad = meeting.notes_md.clone().unwrap_or_default();
        }
        self.meeting = Some(meeting);
        self.segments = segments;
    }

    fn save_pad(&mut self) {
        if !self.pad_dirty {
            return;
        }
        self.pad_dirty = false;
        let (Some(store), Some(id)) = (&self.store, self.pad_for) else { return };
        if let Err(e) = store.set_meeting_notes(id, &self.pad) {
            log::error!("Couldn't save the meeting's notes: {e}");
        }
    }

    fn has_content(&self) -> bool {
        self.phase() != Phase::Idle || self.state.finished_id.is_some() || self.state.error.is_some()
    }

    /// Slide toward where the tray wants it, and close once folded with
    /// nothing left to show.
    fn place(&mut self, ctx: &egui::Context) {
        let want = if self.state.dock_out && self.has_content() { 1.0 } else { 0.0 };
        let step = ctx.input(|i| i.stable_dt).min(0.1) / FOLD_TIME;
        let before = self.out;
        self.out = if want > self.out { (self.out + step).min(want) } else { (self.out - step).max(want) };
        if self.out != before || self.out != want {
            ctx.request_repaint();
        }
        let (left, top, right, bottom) = work_area();
        let scale = ctx.pixels_per_point();
        let (left, top, right, bottom) = (left as f32 / scale, top as f32 / scale, right as f32 / scale, bottom as f32 / scale);
        // Eased, so it decelerates into place like the Mac's spring.
        let shown = 1.0 - (1.0 - self.out).powi(3);
        let x = if self.on_left { left - WIDTH * (1.0 - shown) } else { right - WIDTH * shown };
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, top)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(WIDTH, bottom - top)));
        if want == 0.0 && self.out == 0.0 && self.phase() == Phase::Idle {
            let since = *self.done_since.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(600) {
                self.save_pad();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else {
            self.done_since = None;
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let dark = match Settings::load(&paths::settings_file()).appearance.as_str() {
            "light" => false,
            "dark" => true,
            _ => crate::win::apps_use_dark_theme(),
        };
        let palette = if dark { theme::DARK } else { theme::LIGHT };
        theme::set(palette);
        if self.applied_dark != Some(dark) {
            self.applied_dark = Some(dark);
            theme::style(ctx, palette);
        }
    }
}

/// The work area of the screen the pointer is on, in pixels.
fn work_area() -> (i32, i32, i32, i32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let r = info.rcWork;
        (r.left, r.top, r.right, r.bottom)
    }
}

/// What a click asked for, done once drawing is over.
enum Action {
    Request(Request),
    Stop,
    OpenApp,
    Tick(usize, bool),
}

impl eframe::App for Dock {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);
        self.poll(&ctx);
        self.place(&ctx);
        let mut actions = Vec::new();
        let pal = p();
        // Square against the screen edge, rounded on the side facing in.
        let r = radius::LARGE;
        let corners = if self.on_left { CornerRadius { nw: 0, sw: 0, ne: r, se: r } } else { CornerRadius { nw: r, sw: r, ne: 0, se: 0 } };
        // The pill rides on this edge; keep text out from under it.
        let pill_room = if self.shares_edge_with_pill { 14 } else { 0 };
        let margin = if self.on_left {
            egui::Margin { left: pill_room, ..Default::default() }
        } else {
            egui::Margin { right: pill_room, ..Default::default() }
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.raised).stroke(Stroke::new(1.0, pal.line)).corner_radius(corners).inner_margin(margin))
            .show(ui, |ui| {
                self.content(ui, &mut actions);
            });
        for action in actions {
            self.run(&ctx, action);
        }
        if self.pad_dirty && self.pad_edited.elapsed() >= SAVE_AFTER {
            self.save_pad();
        }
        ctx.request_repaint_after(POLL);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_pad();
    }
}

impl Dock {
    fn run(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Request(request) => {
                ipc::send_request(&request);
                self.polled = Instant::now() - POLL;
            }
            Action::Stop => {
                // The pad has to be on the meeting before the summary is written.
                self.save_pad();
                ipc::send_request(&Request::StopMeeting);
                self.polled = Instant::now() - POLL;
            }
            Action::OpenApp => {
                let page = self.meeting_id().map(|id| format!("meeting:{id}")).unwrap_or_else(|| "meetingsPage".into());
                ipc::send_request(&Request::FoldDock);
                ipc::open_window(&page);
            }
            Action::Tick(index, done) => {
                let (Some(store), Some(id)) = (&self.store, self.meeting_id()) else { return };
                if let Some(item) = self.meeting.as_mut().and_then(|m| m.action_items.get_mut(index)) {
                    item.done = done;
                }
                if let Err(e) = store.set_action_item_done(id, index, done) {
                    log::error!("Couldn't tick an action item: {e}");
                }
            }
        }
        ctx.request_repaint();
    }

    fn content(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Frame::new()
            .inner_margin(egui::Margin { left: space::M as i8, right: space::M as i8, top: space::M as i8, bottom: 0 })
            .show(ui, |ui| self.top_bar(ui, actions));
        let pad = egui::Margin::same(space::XL as i8);
        match self.phase() {
            Phase::Setup => {
                egui::Frame::new().inner_margin(pad).show(ui, |ui| self.setup(ui, actions));
            }
            Phase::Starting => {
                egui::Frame::new()
                    .inner_margin(egui::Margin { left: space::XL as i8, right: space::XL as i8, top: space::L as i8, bottom: 0 })
                    .show(ui, |ui| self.title_block(ui));
                waiting(ui, "Starting…");
            }
            Phase::Recording | Phase::Processing => self.meeting_view(ui, actions),
            Phase::Idle if self.state.finished_id.is_some() => self.meeting_view(ui, actions),
            Phase::Idle => {
                egui::Frame::new().inner_margin(pad).show(ui, |ui| self.failure(ui, actions));
            }
        }
    }

    /// The arrow points into the screen, where the app opens; the fold
    /// button points at the edge the dock folds into.
    fn top_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let recording = self.phase() == Phase::Recording;
        let fold_tip = if recording { "Fold away. Recording carries on." } else { "Fold away" };
        let (open_glyph, fold_glyph) = if self.on_left { ("\u{E76C}", "\u{E90C}") } else { ("\u{E76B}", "\u{E90D}") };
        let (mut open, mut fold) = (false, false);
        ui.horizontal(|ui| {
            let (first, second) = if self.on_left {
                ((fold_glyph, fold_tip), (open_glyph, "Open in FnSpeak"))
            } else {
                ((open_glyph, "Open in FnSpeak"), (fold_glyph, fold_tip))
            };
            let a = square_button(ui, first.0, first.1).clicked();
            let b = ui.with_layout(Layout::right_to_left(Align::Center), |ui| square_button(ui, second.0, second.1).clicked()).inner;
            (open, fold) = if self.on_left { (b, a) } else { (a, b) };
        });
        if open {
            actions.push(Action::OpenApp);
        }
        if fold {
            actions.push(Action::Request(Request::FoldDock));
        }
    }

    fn title(&self) -> String {
        let name = self.meeting.as_ref().map(|m| m.title.clone()).unwrap_or_else(|| self.state.title.clone());
        if name.trim().is_empty() {
            "Meeting".into()
        } else {
            name
        }
    }

    fn title_block(&self, ui: &mut egui::Ui) {
        let pal = p();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            ui.add(egui::Label::new(RichText::new(self.title()).font(fonts::title()).color(pal.text)).wrap());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                match self.phase() {
                    Phase::Recording => {
                        kit::dot(ui, pal.critical, 8.0);
                        let since = self.state.started_at.unwrap_or_else(super::data::now);
                        let elapsed = (super::data::now() - since).max(0) * 1000;
                        ui.label(
                            RichText::new(text::timestamp(elapsed))
                                .font(egui::FontId::new(12.5, egui::FontFamily::Monospace))
                                .color(pal.text_soft),
                        );
                    }
                    Phase::Processing => {
                        ui.label(RichText::new("Stopped").font(fonts::support()).color(pal.text_soft));
                    }
                    _ => {
                        if let Some(meeting) = &self.meeting {
                            use chrono::TimeZone;
                            let when = chrono::Local
                                .timestamp_opt(meeting.started_at, 0)
                                .single()
                                .map(|t| t.format("%b %-d, %Y at %-I:%M %p").to_string())
                                .unwrap_or_default();
                            ui.label(RichText::new(when).font(fonts::support()).color(pal.text_soft));
                        }
                    }
                }
                if let Some(people) = self.meeting.as_ref().and_then(|m| text::people(&m.participants)) {
                    ui.label(RichText::new(people).font(fonts::support()).color(pal.text_soft));
                }
            });
        });
    }

    fn setup(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let pal = p();
        ui.spacing_mut().item_spacing.y = space::L;
        ui.label(RichText::new("New meeting").font(fonts::title()).color(pal.text));
        let field = kit::field(ui, &mut self.draft, &crate::meetings::controller::default_title(), ui.available_width());
        if !self.focused_setup {
            // The title is waiting to be typed.
            field.request_focus();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focused_setup = true;
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // "From your calendar" and who's on it, as far as there's room.
        if self.state.from_calendar || !self.state.participants.is_empty() {
            let people = &self.state.participants;
            let shown = people.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            let who = match people.len() {
                0 => "From your calendar".to_string(),
                1..=3 => format!("With {shown}"),
                n => format!("With {shown} and {} more", n - 3),
            };
            ui.horizontal(|ui| {
                kit::glyph(ui, icon::CALENDAR, 12.0, pal.text_soft);
                kit::note(ui, &who);
            });
        }
        kit::note(
            ui,
            if self.state.system_audio {
                "Records your microphone and the call's audio. Only the transcript is kept."
            } else {
                "Records your microphone only."
            },
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            if kit::primary(ui, "Start recording").clicked() || enter {
                let title = self.draft.trim();
                actions.push(Action::Request(Request::StartMeeting {
                    title: Some(if title.is_empty() { crate::meetings::controller::default_title() } else { title.to_string() }),
                }));
            }
            if kit::button(ui, "Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                actions.push(Action::Request(Request::CancelMeetingSetup));
            }
        });
    }

    /// It didn't start. Say so here, by the edge, and offer another go.
    fn failure(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let pal = p();
        ui.spacing_mut().item_spacing.y = space::L;
        ui.label(RichText::new("The meeting didn't start").font(fonts::title()).color(pal.text));
        if let Some(error) = &self.state.error {
            ui.horizontal(|ui| {
                kit::glyph(ui, icon::WARNING, 12.0, pal.warning);
                kit::colored_note(ui, error, pal.warning);
            });
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            if kit::primary(ui, "Try again").clicked() {
                actions.push(Action::Request(Request::StartMeeting { title: None }));
            }
            if kit::button(ui, "Close").clicked() {
                actions.push(Action::Request(Request::FoldDock));
            }
        });
    }

    fn meeting_view(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let pal = p();
        let side = egui::Margin { left: space::XL as i8, right: space::XL as i8, top: space::L as i8, bottom: 0 };
        egui::Frame::new().inner_margin(side).show(ui, |ui| {
            self.title_block(ui);
            ui.add_space(space::L);
            // Underlined tabs, as in the main window's pages.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XL;
                for (key, label) in [(TAB_NOTES, "My notes"), (TAB_TRANSCRIPT, "Transcript"), (TAB_SUMMARY, "Summary")] {
                    let selected = self.tab == key;
                    let font = egui::FontId::new(14.0, if selected { fonts::semibold() } else { egui::FontFamily::Proportional });
                    let response = ui.add(
                        egui::Label::new(RichText::new(label).font(font).color(if selected { pal.text } else { pal.text_soft }))
                            .sense(egui::Sense::click()),
                    );
                    if selected {
                        let r = response.rect;
                        ui.painter().hline(r.x_range(), r.bottom() + space::S, Stroke::new(2.0, pal.text));
                    }
                    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.tab = key;
                    }
                }
            });
            ui.add_space(space::S + 2.0);
        });
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().rect_filled(line, CornerRadius::ZERO, pal.line);
        let footer_height = self.footer_height();
        let body_height = (ui.available_height() - footer_height).max(60.0);
        ui.allocate_ui(Vec2::new(ui.available_width(), body_height), |ui| {
            ui.set_min_height(body_height);
            match self.tab {
                TAB_NOTES => self.notes_tab(ui),
                TAB_SUMMARY => self.summary_tab(ui, actions),
                _ => self.transcript_tab(ui),
            }
        });
        self.footer(ui, actions);
    }

    fn transcript_tab(&self, ui: &mut egui::Ui) {
        let recording = self.phase() == Phase::Recording;
        egui::ScrollArea::vertical().id_salt("dock-transcript").auto_shrink([false, false]).stick_to_bottom(recording).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(space::XL as i8)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                if self.segments.is_empty() {
                    kit::note(ui, if recording { "The transcript appears here as people speak." } else { "Nothing was transcribed." });
                }
                for segment in &self.segments {
                    segment_row(ui, segment);
                }
            });
        });
    }

    /// One pad for the meeting: type anything, any time. It's saved with the
    /// meeting as it's typed and read when the summary is written.
    fn notes_tab(&mut self, ui: &mut egui::Ui) {
        let hint = if self.phase() == Phase::Recording {
            "Jot anything down. Your notes stay with this meeting and help shape its summary."
        } else {
            "No notes for this meeting. Anything you add is used the next time it's summarized."
        };
        egui::ScrollArea::vertical().id_salt("dock-notes").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin { left: space::XL as i8, right: space::XL as i8, top: space::L as i8, bottom: space::L as i8 })
                .show(ui, |ui| {
                    let size = Vec2::new(ui.available_width(), (ui.available_height() - 4.0).max(200.0));
                    let edit = egui::TextEdit::multiline(&mut self.pad)
                        .hint_text(hint)
                        .font(egui::FontId::new(13.5, egui::FontFamily::Proportional))
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .min_size(size);
                    if ui.add(edit).changed() {
                        self.pad_dirty = true;
                        self.pad_edited = Instant::now();
                    }
                });
        });
    }

    fn summary_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let pal = p();
        match self.phase() {
            Phase::Recording => {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(space::XL as i8))
                    .show(ui, |ui| kit::note(ui, "The summary and action items are written when you stop."));
            }
            Phase::Processing => waiting(ui, "Finishing the transcript and writing the summary. This can take a minute."),
            _ => {
                egui::ScrollArea::vertical().id_salt("dock-summary").auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin::same(space::XL as i8)).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = space::L;
                        if let Some(error) = &self.state.error {
                            ui.horizontal(|ui| {
                                kit::glyph(ui, icon::WARNING, 12.0, pal.warning);
                                kit::colored_note(ui, error, pal.warning);
                            });
                        }
                        let Some(meeting) = &self.meeting else { return };
                        match text::written_summary(meeting.summary_md.as_deref()) {
                            Some(md) => summary(ui, md, !meeting.action_items.is_empty()),
                            // The placeholder says what's missing and what to do.
                            None => kit::note(
                                ui,
                                meeting
                                    .summary_md
                                    .as_deref()
                                    .map(|s| s.trim_matches('_'))
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("This meeting has no summary. The transcript is saved."),
                            ),
                        }
                        if !meeting.action_items.is_empty() {
                            kit::heading(ui, "Action items");
                            if let Some((index, done)) = action_items(ui, &meeting.action_items) {
                                actions.push(Action::Tick(index, done));
                            }
                        }
                    });
                });
            }
        }
    }

    fn footer_height(&self) -> f32 {
        match self.phase() {
            Phase::Recording => 70.0 + if self.state.system_audio_note.is_some() || self.state.error.is_some() { 40.0 } else { 0.0 },
            Phase::Idle => 70.0,
            _ => 0.0,
        }
    }

    fn footer(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let pal = p();
        let phase = self.phase();
        if phase == Phase::Processing {
            return;
        }
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().rect_filled(line, CornerRadius::ZERO, pal.line);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(space::XL as i8, space::L as i8)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            if phase == Phase::Recording {
                for note in [&self.state.system_audio_note, &self.state.error].into_iter().flatten() {
                    kit::colored_note(ui, note, pal.warning);
                }
                if kit::button_kind(ui, "\u{25A0}  Stop", Kind::Destructive, Size::Regular, true)
                    .on_hover_text("Stop recording and write the summary")
                    .clicked()
                {
                    actions.push(Action::Stop);
                }
            } else if phase == Phase::Idle {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    if kit::primary(ui, "Open in FnSpeak").clicked() {
                        actions.push(Action::OpenApp);
                    }
                    if kit::button(ui, "Done").clicked() {
                        actions.push(Action::Request(Request::FoldDock));
                    }
                });
            }
        });
    }
}

fn square_button(ui: &mut egui::Ui, glyph: &str, tip: &str) -> egui::Response {
    let pal = p();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
    let fill = if response.hovered() { theme::mix(pal.raised, pal.text, 0.06) } else { pal.raised };
    ui.painter().rect_filled(rect, CornerRadius::same(radius::SMALL), fill);
    ui.painter().rect_stroke(rect, CornerRadius::same(radius::SMALL), Stroke::new(1.0, pal.line), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, fonts::icon(11.0), pal.text);
    response.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn waiting(ui: &mut egui::Ui, words: &str) {
    egui::Frame::new().inner_margin(egui::Margin::same(space::XL as i8)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            ui.add(egui::Spinner::new().size(14.0).color(alpha(p().text, 0.6)));
            kit::note(ui, words);
        });
    });
}

/// Run the dock until there's nothing left to show.
pub fn run() -> i32 {
    // One dock at a time.
    let mutex = unsafe { windows::Win32::System::Threading::CreateMutexW(None, true, &ipc::mutex_name("Dock")) };
    if unsafe { windows::Win32::Foundation::GetLastError() } == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
        return 0;
    }
    let (_, top, right, bottom) = work_area();
    let title = ipc::dock_title();
    let viewport = egui::ViewportBuilder::default()
        .with_title(&title)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        // Off the edge to start with; it slides in.
        .with_position(egui::pos2(right as f32 + 50.0, top as f32))
        .with_inner_size([WIDTH, (bottom - top) as f32])
        // Don't take the keyboard from the call.
        .with_active(false);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let result = eframe::run_native(&title, options, Box::new(|cc| Ok(Box::new(Dock::new(cc)))));
    drop(mutex);
    match result {
        Ok(()) => 0,
        Err(e) => {
            log::error!("The meeting dock failed: {e}");
            1
        }
    }
}
