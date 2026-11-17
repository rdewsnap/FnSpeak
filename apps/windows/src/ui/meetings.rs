// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Meetings page, after MeetingsListView.swift and
//! MeetingDetailView.swift: past meetings by day (or search results) down
//! the left, the chosen one on the right with its summary, action items,
//! notes and transcript. A meeting being recorded fills in as it goes.
//!
//! Meetings are read and edited straight from notes.db; recording and
//! writing a summary need the engine, so those go to the tray. The pieces
//! that draw a summary, action items and transcript lines are shared with
//! the dock (dock.rs).

use super::kit::{self, Kind, Size};
use super::notes::markdown_preview;
use super::pages::model_download_row;
use super::theme::{alpha, fonts, icon, p, radius};
use super::{data, App};
use crate::download::Item;
use crate::ipc::{self, MeetingState};
use crate::meetings::text;
use crate::request::Request;
use chrono::{Local, TimeZone};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Rect, RichText, Sense, Stroke, UiBuilder, Vec2,
};
use fnspeak_core::notes::{ActionItem, HitKind, Meeting, MeetingStatus, Segment};
use std::time::{Duration, Instant};

/// How often the list is read again, for meetings the tray started,
/// finished or summarized meanwhile.
const RELOAD_EVERY: Duration = Duration::from_millis(1500);
/// A meeting being recorded: how often its transcript is read again.
const LIVE_EVERY: Duration = Duration::from_millis(1000);
/// The pad is saved this long after the last keystroke.
const SAVE_AFTER: Duration = Duration::from_millis(800);
const LIST_WIDTH: f32 = 270.0;
const LIMIT: usize = 500;

#[derive(Default)]
pub struct State {
    meetings: Vec<Meeting>,
    loaded: Option<Instant>,
    query: String,
    searched: Option<String>,
    /// While searching: matching meetings in order, with what matched.
    matches: Vec<(i64, String)>,
    selection: Option<i64>,
    detail: Option<Detail>,
    confirm_delete: bool,
    /// "Summary copied", for a moment.
    flash: Option<(String, Instant)>,
    problem: Option<String>,
}

/// The open meeting as it is on screen.
struct Detail {
    meeting: Meeting,
    segments: Vec<Segment>,
    title: String,
    /// The meeting's pad, as it's being edited here.
    notes: String,
    /// What the pad said when the summary on screen was written.
    summarized_notes: String,
    notes_dirty: bool,
    edited: Instant,
    read: Instant,
    /// Participants being edited, comma separated.
    participants: Option<String>,
    /// A summary was asked for and hasn't come back yet.
    summarizing: bool,
}

impl Detail {
    fn new(meeting: Meeting, segments: Vec<Segment>) -> Detail {
        let notes = meeting.notes_md.clone().unwrap_or_default();
        Detail {
            title: meeting.title.clone(),
            summarized_notes: notes.clone(),
            notes,
            meeting,
            segments,
            notes_dirty: false,
            edited: Instant::now(),
            read: Instant::now(),
            participants: None,
            summarizing: false,
        }
    }
}

/// What a click asked for, done once drawing is over.
enum Action {
    Select(i64),
    Start,
    Rename,
    Participants(Vec<String>),
    Tick(usize, bool),
    Summarize,
    Delete,
    Export,
    Copy(String, &'static str),
}

/// Open the page on one meeting, for a link or a search hit elsewhere.
pub fn select(app: &mut App, id: i64) {
    flush(app);
    app.meetings_page.query.clear();
    app.meetings_page.selection = Some(id);
    app.meetings_page.loaded = None;
}

/// Save the pad's edits now, before leaving the meeting.
pub fn flush(app: &mut App) {
    let Some(store) = app.data.notes() else { return };
    let Some(detail) = app.meetings_page.detail.as_mut().filter(|d| d.notes_dirty) else { return };
    detail.notes_dirty = false;
    if let Err(e) = store.set_meeting_notes(detail.meeting.id, &detail.notes) {
        log::error!("Couldn't save meeting {}'s notes: {e}", detail.meeting.id);
    }
}

fn meeting_state(app: &App) -> MeetingState {
    app.status.as_ref().map(|s| s.meeting.clone()).unwrap_or_default()
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    if app.data.notes().is_none() {
        kit::page_header(ui, "Meetings", None);
        ui.vertical_centered(|ui| {
            ui.add_space(80.0);
            kit::soft(ui, "Meetings are unavailable: their store wouldn't open.");
        });
        return;
    }
    let state = meeting_state(app);
    if app.meetings_page.loaded.is_none_or(|t| t.elapsed() > RELOAD_EVERY) {
        reload(app, &state);
    }
    if app.meetings_page.searched.as_deref() != Some(app.meetings_page.query.as_str()) {
        search(app);
    }
    sync_detail(app, &state);

    let mut actions: Vec<Action> = Vec::new();
    header(app, ui, &state, &mut actions);
    let area = ui.available_rect_before_wrap();
    let list = Rect::from_min_size(area.min, Vec2::new(LIST_WIDTH, area.height()));
    let detail = Rect::from_min_max(egui::pos2(area.left() + LIST_WIDTH + 1.0, area.top()), area.max);
    ui.painter().vline(list.right() + 0.5, area.y_range(), Stroke::new(1.0, p().line));
    ui.scope_builder(UiBuilder::new().max_rect(list).layout(Layout::top_down(Align::Min)), |ui| list_column(app, ui, &mut actions));
    ui.scope_builder(UiBuilder::new().max_rect(detail).layout(Layout::top_down(Align::Min)), |ui| {
        detail_column(app, ui, &state, &mut actions)
    });
    ui.advance_cursor_after_rect(area);
    confirm_delete(app, ui.ctx(), &mut actions);

    for action in actions {
        run(app, ui.ctx(), &state, action);
    }
    let (dirty, edited, live) = match &app.meetings_page.detail {
        Some(d) => (d.notes_dirty, d.edited, d.meeting.status == MeetingStatus::Recording || d.summarizing),
        None => (false, Instant::now(), false),
    };
    if dirty {
        if edited.elapsed() >= SAVE_AFTER {
            flush(app);
        } else {
            ui.ctx().request_repaint_after(SAVE_AFTER);
        }
    }
    if live {
        ui.ctx().request_repaint_after(LIVE_EVERY);
    }
    if app.meetings_page.flash.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(2)) {
        app.meetings_page.flash = None;
    }
}

// ---- Reading ----

fn reload(app: &mut App, state: &MeetingState) {
    let Some(store) = app.data.notes() else { return };
    let page = &mut app.meetings_page;
    page.meetings = store.meetings(LIMIT);
    page.loaded = Some(Instant::now());
    if page.selection.is_none_or(|id| !page.meetings.iter().any(|m| m.id == id)) {
        page.selection = page.meetings.first().map(|m| m.id);
    }
    // The open meeting follows what's stored (a summary the tray wrote, a
    // title changed in the dock) unless its pad has edits on the way.
    let Some(detail) = page.detail.as_mut() else { return };
    let summarizing = state.summarizing.contains(&detail.meeting.id);
    if detail.summarizing && !summarizing {
        detail.summarizing = false;
        if let Some((id, problem)) = &state.summary_problem {
            if *id == detail.meeting.id {
                page.problem = Some(problem.clone());
            }
        }
    }
    if let Some(stored) = page.meetings.iter().find(|m| m.id == detail.meeting.id) {
        if *stored != detail.meeting {
            let was = std::mem::replace(&mut detail.meeting, stored.clone());
            // Unless it's being renamed here.
            if detail.title == was.title {
                detail.title = stored.title.clone();
            }
            if !detail.notes_dirty {
                detail.notes = stored.notes_md.clone().unwrap_or_default();
            }
            if stored.summary_md != was.summary_md {
                detail.summarized_notes = detail.notes.clone();
            }
        }
    }
}

fn search(app: &mut App) {
    let Some(store) = app.data.notes() else { return };
    let page = &mut app.meetings_page;
    page.searched = Some(page.query.clone());
    page.matches.clear();
    for hit in store.search(&page.query, 50) {
        let Some(id) = hit.meeting_id.filter(|_| hit.kind != HitKind::Note) else { continue };
        if page.matches.iter().any(|(m, _)| *m == id) {
            continue;
        }
        let at = hit.started_ms.map(|ms| format!("[{}] ", text::timestamp(ms))).unwrap_or_default();
        page.matches.push((id, format!("{at}{}", hit.snippet)));
    }
}

fn searching(page: &State) -> bool {
    !page.query.trim().is_empty()
}

/// Open the selected meeting, saving the pad of the one it replaces, and
/// keep a recording one's transcript coming.
fn sync_detail(app: &mut App, state: &MeetingState) {
    let Some(id) = app.meetings_page.selection else {
        flush(app);
        app.meetings_page.detail = None;
        return;
    };
    let Some(store) = app.data.notes() else { return };
    match &mut app.meetings_page.detail {
        Some(detail) if detail.meeting.id == id => {
            if detail.meeting.status == MeetingStatus::Recording && detail.read.elapsed() >= LIVE_EVERY {
                detail.segments = store.segments(id);
                detail.read = Instant::now();
            }
        }
        _ => {
            flush(app);
            let Some(store) = app.data.notes() else { return };
            app.meetings_page.problem = None;
            app.meetings_page.confirm_delete = false;
            app.meetings_page.detail = store.meeting(id).map(|(m, s)| Detail::new(m, s));
            if let Some(detail) = &mut app.meetings_page.detail {
                detail.summarizing = state.summarizing.contains(&id);
            }
        }
    }
}

// ---- Writing ----

fn run(app: &mut App, ctx: &egui::Context, state: &MeetingState, action: Action) {
    let page_problem = |app: &mut App, e: String| app.meetings_page.problem = Some(text::sentence(&e));
    match action {
        Action::Select(id) => {
            flush(app);
            app.meetings_page.selection = Some(id);
        }
        Action::Start => {
            ipc::send_request(&Request::StartMeeting { title: None });
        }
        Action::Rename => {
            let Some(store) = app.data.notes() else { return };
            let Some(detail) = app.meetings_page.detail.as_mut() else { return };
            let title = detail.title.trim().to_string();
            if title.is_empty() || title == detail.meeting.title {
                detail.title = detail.meeting.title.clone();
                return;
            }
            match store.rename_meeting(detail.meeting.id, &title) {
                Ok(m) => detail.meeting.title = m.title,
                Err(e) => {
                    detail.title = detail.meeting.title.clone();
                    page_problem(app, e);
                }
            }
            app.meetings_page.loaded = None;
        }
        Action::Participants(names) => {
            let Some(store) = app.data.notes() else { return };
            let Some(detail) = app.meetings_page.detail.as_mut() else { return };
            detail.participants = None;
            match store.set_participants(detail.meeting.id, &names) {
                Ok(m) => detail.meeting.participants = m.participants,
                Err(e) => page_problem(app, e),
            }
        }
        Action::Tick(index, done) => {
            let Some(store) = app.data.notes() else { return };
            let Some(detail) = app.meetings_page.detail.as_mut() else { return };
            // Ticked right away; the stored meeting follows.
            if let Some(item) = detail.meeting.action_items.get_mut(index) {
                item.done = done;
            }
            if let Err(e) = store.set_action_item_done(detail.meeting.id, index, done) {
                page_problem(app, e);
            }
        }
        Action::Summarize => {
            // The pad has to be saved before the summary reads it.
            flush(app);
            let Some(detail) = app.meetings_page.detail.as_mut() else { return };
            if ipc::send_request(&Request::Summarize { id: detail.meeting.id }) {
                detail.summarizing = true;
                detail.summarized_notes = detail.notes.clone();
                app.meetings_page.problem = None;
            } else {
                app.meetings_page.problem = Some("FnSpeak isn't running, so the summary can't be written.".into());
            }
        }
        Action::Delete => {
            app.meetings_page.confirm_delete = false;
            let Some(id) = app.meetings_page.detail.as_ref().map(|d| d.meeting.id) else { return };
            if state.id == Some(id) {
                app.meetings_page.problem = Some("Finish the meeting before deleting it.".into());
                return;
            }
            if app.data.notes().is_some_and(|s| s.delete_meeting(id)) {
                let page = &mut app.meetings_page;
                let index = page.meetings.iter().position(|m| m.id == id).unwrap_or(0);
                page.meetings.retain(|m| m.id != id);
                page.selection = page.meetings.get(index.min(page.meetings.len().saturating_sub(1))).map(|m| m.id);
                page.detail = None;
                page.loaded = None;
            }
        }
        Action::Export => {
            let Some(detail) = &app.meetings_page.detail else { return };
            let Some(markdown) = app.data.notes().and_then(|s| s.meeting_markdown(detail.meeting.id)) else { return };
            let name = file_name(&detail.meeting);
            if let Some(path) = data::save_file_in("Markdown", "*.md", &name, &app.settings.meeting_export_folder) {
                if let Err(e) = std::fs::write(&path, markdown) {
                    app.meetings_page.problem = Some(format!("Couldn't save: {e}"));
                }
            }
        }
        Action::Copy(text, what) => {
            ctx.copy_text(text);
            app.meetings_page.flash = Some((format!("{what} copied"), Instant::now()));
        }
    }
}

/// "2026-11-17 Weekly sync.md", as Export Markdown suggests it on the Mac.
fn file_name(meeting: &Meeting) -> String {
    let day = Local.timestamp_opt(meeting.started_at, 0).single().map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default();
    let title: String = meeting.title.chars().map(|c| if "/:\\?%*|\"<>".contains(c) { '-' } else { c }).collect();
    format!("{day} {title}.md")
}

// ---- Drawing ----

/// "Meetings", with Start meeting (or Show meeting) on the right.
fn header(app: &App, ui: &mut egui::Ui, state: &MeetingState, actions: &mut Vec<Action>) {
    let busy = !state.phase.is_empty() && state.phase != "idle";
    let running = app.status.is_some();
    egui::Frame::new()
        .inner_margin(egui::Margin { left: super::theme::GUTTER as i8, right: 52, top: super::theme::PANEL_INSET as i8, bottom: 12 })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Meetings").font(fonts::title()).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if busy { "Show meeting" } else { "Start meeting" };
                    let button = kit::button_kind(ui, label, Kind::Primary, Size::Regular, running);
                    let tip = if !running {
                        "FnSpeak isn't running."
                    } else if busy {
                        "Show the meeting being recorded"
                    } else {
                        "Start recording a meeting"
                    };
                    if button.on_hover_text(tip).clicked() {
                        actions.push(Action::Start);
                    }
                });
            });
        });
}

fn list_column(app: &mut App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let pal = p();
    egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 8 }).show(ui, |ui| {
        egui::Frame::new()
            .fill(alpha(pal.text, 0.06))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    kit::glyph(ui, icon::SEARCH, 12.0, pal.text_soft);
                    let width = ui.available_width() - if app.meetings_page.query.is_empty() { 0.0 } else { 30.0 };
                    ui.add(
                        egui::TextEdit::singleline(&mut app.meetings_page.query)
                            .hint_text("Search meetings")
                            .frame(egui::Frame::NONE)
                            .desired_width(width),
                    );
                    if !app.meetings_page.query.is_empty() && kit::icon_button(ui, icon::CLOSE, "Clear").clicked() {
                        app.meetings_page.query.clear();
                    }
                });
            });
    });
    egui::ScrollArea::vertical().id_salt("meetings-list").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 12 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let page = &app.meetings_page;
            if searching(page) {
                if page.matches.is_empty() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        kit::soft(ui, "No matches");
                    });
                }
                for (id, snippet) in &page.matches {
                    if let Some(meeting) = page.meetings.iter().find(|m| m.id == *id) {
                        meeting_row(ui, meeting, Some(snippet), page.selection == Some(*id), actions);
                    }
                }
            } else {
                let mut day: Option<chrono::NaiveDate> = None;
                for meeting in &page.meetings {
                    let started = Local.timestamp_opt(meeting.started_at, 0).single();
                    let date = started.map(|t| t.date_naive());
                    if date != day {
                        day = date;
                        section_title(ui, &day_title(date));
                    }
                    meeting_row(ui, meeting, None, page.selection == Some(meeting.id), actions);
                }
            }
        });
    });
}

/// "Today", "Yesterday", or "Monday, November 16, 2026".
fn day_title(date: Option<chrono::NaiveDate>) -> String {
    let Some(date) = date else { return String::new() };
    let today = Local::now().date_naive();
    match (today - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => date.format("%A, %B %-d, %Y").to_string(),
    }
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(title).font(FontId::new(11.0, fonts::semibold())).color(p().text_soft));
    });
    ui.add_space(3.0);
}

/// "9:30 AM · 12 min · 3 action items", as MeetingListRow says it.
fn row_detail(meeting: &Meeting, with_date: bool) -> String {
    let start = Local.timestamp_opt(meeting.started_at, 0).single();
    let format = if with_date { "%b %-d, %Y, %-I:%M %p" } else { "%-I:%M %p" };
    let mut parts = vec![start.map(|t| t.format(format).to_string()).unwrap_or_default()];
    if let Some(end) = meeting.ended_at {
        parts.push(format!("{} min", text::minutes(meeting.started_at, end)));
    }
    match meeting.status {
        MeetingStatus::Recording => parts.push("recording".into()),
        MeetingStatus::Processing => parts.push("no summary".into()),
        MeetingStatus::Done if !meeting.action_items.is_empty() => parts.push(format!("{} action items", meeting.action_items.len())),
        MeetingStatus::Done => {}
    }
    parts.join(" · ")
}

fn meeting_row(ui: &mut egui::Ui, meeting: &Meeting, snippet: Option<&String>, selected: bool, actions: &mut Vec<Action>) {
    let pal = p();
    let width = ui.available_width();
    let inner = width - 20.0;
    let recording = meeting.status == MeetingStatus::Recording;
    let dot = if recording { 12.0 } else { 0.0 };
    let title = super::notes::galley(
        ui,
        super::notes::plain(if meeting.title.is_empty() { "Meeting" } else { &meeting.title }, fonts::medium(), pal.text),
        inner - dot,
        1,
    );
    let detail =
        super::notes::galley(ui, super::notes::plain(&row_detail(meeting, snippet.is_some()), fonts::caption(), pal.text_soft), inner, 1);
    let snippet = snippet.map(|s| super::notes::galley(ui, super::notes::snippet_job(s, pal.text_soft), inner, 2));
    let height = 7.0 + title.size().y + 2.0 + detail.size().y + snippet.as_ref().map(|s| 2.0 + s.size().y).unwrap_or(0.0) + 7.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    super::notes::row_background(ui, rect, selected, response.hovered());
    let left = rect.left() + 10.0;
    let mut y = rect.top() + 7.0;
    if recording {
        ui.painter().circle_filled(egui::pos2(left + 3.5, y + title.size().y / 2.0), 3.5, pal.critical);
    }
    let title_height = title.size().y;
    ui.painter().galley(egui::pos2(left + dot, y), title, pal.text);
    y += title_height + 2.0;
    let detail_height = detail.size().y;
    ui.painter().galley(egui::pos2(left, y), detail, pal.text_soft);
    y += detail_height + 2.0;
    if let Some(snippet) = snippet {
        ui.painter().galley(egui::pos2(left, y), snippet, pal.text_soft);
    }
    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        actions.push(Action::Select(meeting.id));
    }
}

fn detail_column(app: &mut App, ui: &mut egui::Ui, state: &MeetingState, actions: &mut Vec<Action>) {
    if app.meetings_page.detail.is_none() {
        let none = app.meetings_page.meetings.is_empty();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 60.0).max(40.0));
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::glyph(ui, icon::RECORD, 34.0, p().text_faint);
            kit::soft(ui, if none { "No meetings yet" } else { "Select a meeting" });
        });
        return;
    }
    let needs_model = summary_needs_model(app);
    let bar_height = 52.0;
    let area = ui.available_rect_before_wrap();
    let body = Rect::from_min_max(area.min, egui::pos2(area.right(), area.bottom() - bar_height));
    let bar = Rect::from_min_max(egui::pos2(area.left(), area.bottom() - bar_height), area.max);
    ui.scope_builder(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)), |ui| {
        egui::ScrollArea::vertical().id_salt(("meeting", app.meetings_page.selection)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 2, bottom: 20 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 18.0;
                detail_body(app, ui, needs_model, actions);
            });
        });
    });
    ui.painter().hline(bar.x_range(), bar.top() + 0.5, Stroke::new(1.0, p().line));
    ui.scope_builder(UiBuilder::new().max_rect(bar.shrink2(Vec2::new(16.0, 0.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
        action_bar(app, ui, state, actions)
    });
    ui.advance_cursor_after_rect(area);
}

fn detail_body(app: &mut App, ui: &mut egui::Ui, needs_model: bool, actions: &mut Vec<Action>) {
    let pal = p();
    let problem = app.meetings_page.problem.clone();
    // Who can see it on the server, when signed in, syncing and on a team;
    // above the title, as on the Notes page (the Mac has it in the action
    // row, which has no room for it here).
    if let Some(id) = app.meetings_page.detail.as_ref().map(|d| d.meeting.id) {
        super::account::share_menu(app, ui, "meeting", id);
    }
    let Some(detail) = app.meetings_page.detail.as_mut() else { return };
    // Header: the title (click to rename), when, and who.
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        let title = ui
            .add(
                egui::TextEdit::singleline(&mut detail.title)
                    .font(FontId::new(20.0, fonts::semibold()))
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            )
            .on_hover_text("Click to rename");
        if title.lost_focus() {
            actions.push(Action::Rename);
        }
        kit::note(ui, &subtitle(&detail.meeting));
        participants(ui, detail, actions);
    });
    if let Some(problem) = &problem {
        banner(ui, problem, pal.warning, icon::WARNING);
    }
    // Summary.
    let meeting = detail.meeting.clone();
    let summarizing = detail.summarizing;
    match text::written_summary(meeting.summary_md.as_deref()) {
        None if needs_model => general_model_notice(app, ui),
        Some(md) => group(ui, "Summary", icon::TEXT, |ui| summary(ui, md, !meeting.action_items.is_empty())),
        None => {
            let words = if meeting.status == MeetingStatus::Processing {
                "No summary yet. The transcript is saved; try summarizing again."
            } else {
                "This meeting has no summary."
            };
            if meeting.status != MeetingStatus::Recording && banner_with_action(ui, words, "Summarize", !summarizing) {
                actions.push(Action::Summarize);
            }
        }
    }
    let Some(detail) = app.meetings_page.detail.as_mut() else { return };
    if !meeting.action_items.is_empty() {
        group(ui, "Action items", icon::CHECKBOX_ON, |ui| {
            if let Some((index, done)) = action_items(ui, &meeting.action_items) {
                actions.push(Action::Tick(index, done));
            }
        });
    }
    // My notes: added to after the meeting, they go into the next summary.
    group(ui, "My notes", icon::EDIT, |ui| {
        let edit = egui::TextEdit::multiline(&mut detail.notes)
            .hint_text("Add what you want remembered from this meeting. It's used when the summary is written.")
            .font(fonts::body())
            .frame(egui::Frame::NONE)
            .desired_rows(3)
            .desired_width(f32::INFINITY);
        if ui.add(edit).changed() {
            detail.notes_dirty = true;
            detail.edited = Instant::now();
        }
        if detail.meeting.status != MeetingStatus::Recording && detail.notes.trim() != detail.summarized_notes.trim() {
            ui.horizontal(|ui| {
                if kit::button_kind(ui, "Update summary", Kind::Secondary, Size::Small, !detail.summarizing).clicked() {
                    actions.push(Action::Summarize);
                }
                kit::note(ui, "Rewrites the summary with your notes.");
            });
        }
    });
    group(ui, "Transcript", icon::QUOTE, |ui| {
        if detail.segments.is_empty() {
            match detail.meeting.raw_transcript_md.as_deref().filter(|t| !t.is_empty()) {
                Some(md) => {
                    ui.add(egui::Label::new(RichText::new(md).font(fonts::body())).wrap().selectable(true));
                }
                None => kit::soft(
                    ui,
                    if detail.meeting.status == MeetingStatus::Recording {
                        "The transcript appears here as people speak."
                    } else {
                        "Nothing was transcribed."
                    },
                ),
            }
        } else {
            ui.spacing_mut().item_spacing.y = 4.0;
            for segment in &detail.segments {
                segment_row(ui, segment);
            }
        }
    });
}

/// "Monday, November 16, 2026 at 9:30 AM · 12 minutes".
fn subtitle(meeting: &Meeting) -> String {
    let start = Local.timestamp_opt(meeting.started_at, 0).single();
    let mut parts = vec![start.map(|t| t.format("%A, %B %-d, %Y at %-I:%M %p").to_string()).unwrap_or_default()];
    if let Some(end) = meeting.ended_at {
        parts.push(text::minutes_text(text::minutes(meeting.started_at, end)));
    }
    if meeting.status == MeetingStatus::Recording {
        parts.push("recording".into());
    }
    parts.join(" · ")
}

/// Participant chips, and a way to edit them.
fn participants(ui: &mut egui::Ui, detail: &mut Detail, actions: &mut Vec<Action>) {
    let pal = p();
    if let Some(editing) = detail.participants.as_mut() {
        let mut cancel = false;
        ui.horizontal(|ui| {
            let field = kit::field(ui, editing, "Names, separated by commas", 300.0);
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if kit::button_kind(ui, "Save", Kind::Primary, Size::Small, true).clicked() || enter {
                actions.push(Action::Participants(editing.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()));
            }
            cancel = kit::button_kind(ui, "Cancel", Kind::Secondary, Size::Small, true).clicked();
        });
        if cancel {
            detail.participants = None;
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for name in &detail.meeting.participants {
            egui::Frame::new()
                .fill(alpha(pal.text_soft, 0.15))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        kit::glyph(ui, icon::PERSON, 9.0, pal.text_soft);
                        ui.label(RichText::new(name).font(fonts::support()).color(pal.text));
                    });
                });
        }
        let label = if detail.meeting.participants.is_empty() { "Add participants" } else { "Edit" };
        if kit::text_link(ui, label).clicked() {
            detail.participants = Some(detail.meeting.participants.join(", "));
        }
    });
}

/// A titled panel, as the Mac's GroupBox sections are.
fn group(ui: &mut egui::Ui, title: &str, glyph: &str, add: impl FnOnce(&mut egui::Ui)) {
    let pal = p();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            kit::glyph(ui, glyph, 12.0, pal.text_soft);
            ui.label(RichText::new(title).font(fonts::medium()).color(pal.text));
        });
        kit::card(ui, 12.0, add);
    });
}

fn banner(ui: &mut egui::Ui, text: &str, tint: Color32, glyph: &str) {
    egui::Frame::new()
        .fill(alpha(tint, 0.12))
        .corner_radius(CornerRadius::same(radius::SMALL + 2))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                kit::glyph(ui, glyph, 12.0, tint);
                kit::body(ui, text);
            });
        });
}

/// A note with a button, for a meeting without a summary. True when clicked.
fn banner_with_action(ui: &mut egui::Ui, text: &str, action: &str, enabled: bool) -> bool {
    let pal = p();
    let mut clicked = false;
    egui::Frame::new()
        .fill(alpha(pal.accent, 0.10))
        .corner_radius(CornerRadius::same(radius::SMALL + 2))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                kit::glyph(ui, icon::INFO, 12.0, pal.accent);
                kit::body(ui, text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    clicked = kit::button_kind(ui, action, Kind::Secondary, Size::Small, enabled).clicked();
                });
            });
        });
    clicked
}

/// Whether summaries need the general model, which isn't here: local
/// cleanup with a model trained only to tidy dictation, and nothing else.
pub(super) fn summary_needs_model(app: &App) -> bool {
    if app.settings.mode != "local" {
        return false;
    }
    let Some(model) = crate::paths::cleanup_model(&app.settings.cleanup_model) else { return false };
    crate::paths::is_fine_tune(&model) && crate::paths::summary_model(Some(&model)).is_none()
}

fn action_bar(app: &mut App, ui: &mut egui::Ui, state: &MeetingState, actions: &mut Vec<Action>) {
    let pal = p();
    let Some(detail) = &app.meetings_page.detail else { return };
    let meeting = &detail.meeting;
    ui.spacing_mut().item_spacing.x = 8.0;
    let summary = meeting.summary_md.clone().unwrap_or_default();
    if kit::button_kind(ui, "Copy summary", Kind::Secondary, Size::Small, !summary.is_empty()).clicked() {
        actions.push(Action::Copy(summary, "Summary"));
    }
    if kit::button_kind(ui, "Copy transcript", Kind::Secondary, Size::Small, true).clicked() {
        actions.push(Action::Copy(transcript_text(meeting, &detail.segments), "Transcript"));
    }
    if kit::button_kind(ui, "Export Markdown…", Kind::Secondary, Size::Small, true).clicked() {
        actions.push(Action::Export);
    }
    if let Some((flash, _)) = &app.meetings_page.flash {
        ui.label(RichText::new(flash).font(fonts::support()).color(pal.text_soft));
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let recording = state.id == Some(meeting.id);
        if kit::icon_button(ui, icon::DELETE, if recording { "Finish the meeting before deleting it" } else { "Delete this meeting" })
            .clicked()
            && !recording
        {
            app.meetings_page.confirm_delete = true;
        }
        let can_summarize = !detail.summarizing && !recording && meeting.status != MeetingStatus::Recording;
        if kit::button_kind(ui, "Re-summarize", Kind::Secondary, Size::Small, can_summarize).clicked() {
            actions.push(Action::Summarize);
        }
        if detail.summarizing {
            ui.add(egui::Spinner::new().size(14.0));
        }
    });
}

/// The transcript as plain text, frozen or as it stands.
fn transcript_text(meeting: &Meeting, segments: &[Segment]) -> String {
    if let Some(md) = meeting.raw_transcript_md.as_deref().filter(|m| !m.is_empty()) {
        return md.to_string();
    }
    segments
        .iter()
        .map(|s| text::transcript_line(s.started_ms, &s.speaker, if s.text.is_empty() { &s.raw } else { &s.text }))
        .collect::<Vec<_>>()
        .join("\n")
}

/// "Delete “title”?" with what goes and what stays.
fn confirm_delete(app: &mut App, ctx: &egui::Context, actions: &mut Vec<Action>) {
    if !app.meetings_page.confirm_delete {
        return;
    }
    let Some(detail) = &app.meetings_page.detail else { return };
    let pal = p();
    let title = detail.meeting.title.clone();
    egui::Modal::new(egui::Id::unique("delete-meeting")).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(RichText::new(format!("Delete \u{201C}{title}\u{201D}?")).font(fonts::heading()).color(pal.text));
        kit::note(ui, "The transcript and summary are removed. Notes you took during it are kept.");
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if kit::button_kind(ui, "Delete meeting", Kind::Destructive, Size::Regular, true).clicked() {
                    actions.push(Action::Delete);
                }
                if kit::button(ui, "Cancel").clicked() {
                    app.meetings_page.confirm_delete = false;
                }
            });
        });
    });
}

// ---- Shared with the dock ----

/// Far-side voices in the order they first spoke; the first is the orange
/// "Others" has always had.
const VOICES: [Color32; text::VOICE_COLORS] = [
    Color32::from_rgb(255, 149, 0),
    Color32::from_rgb(48, 176, 199),
    Color32::from_rgb(175, 82, 222),
    Color32::from_rgb(255, 45, 85),
    Color32::from_rgb(52, 199, 89),
    Color32::from_rgb(88, 86, 214),
    Color32::from_rgb(162, 132, 94),
    Color32::from_rgb(50, 173, 230),
];

pub(super) fn speaker_color(speaker: &str) -> Color32 {
    text::voice_index(speaker).map(|i| VOICES[i]).unwrap_or(p().accent)
}

/// One line of transcript: when, who, and what was said.
pub(super) fn segment_row(ui: &mut egui::Ui, segment: &Segment) {
    let pal = p();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(46.0, 18.0), Sense::hover());
        ui.painter().text(
            rect.right_center(),
            Align2::RIGHT_CENTER,
            text::timestamp(segment.started_ms),
            FontId::new(11.0, FontFamily::Monospace),
            pal.text_faint,
        );
        let (rect, _) = ui.allocate_exact_size(Vec2::new(74.0, 18.0), Sense::hover());
        let name = text::speaker_name(&segment.speaker);
        let clipped: String = if name.chars().count() > 11 { format!("{}…", name.chars().take(10).collect::<String>()) } else { name };
        ui.painter().text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            clipped,
            FontId::new(12.5, fonts::semibold()),
            speaker_color(&segment.speaker),
        );
        let words = if segment.text.is_empty() { &segment.raw } else { &segment.text };
        ui.add(egui::Label::new(RichText::new(words).font(fonts::body()).color(pal.text)).wrap().selectable(true));
    });
}

/// A written summary, leaving out its action items when they're shown as
/// checkboxes below.
pub(super) fn summary(ui: &mut egui::Ui, markdown: &str, skip_action_items: bool) {
    let md = if skip_action_items { text::without_section(markdown, "action item") } else { markdown.to_string() };
    markdown_preview(ui, &md, false);
}

/// The action items as checkboxes. The one ticked or unticked, if any.
pub(super) fn action_items(ui: &mut egui::Ui, items: &[ActionItem]) -> Option<(usize, bool)> {
    let pal = p();
    let mut changed = None;
    ui.spacing_mut().item_spacing.y = 8.0;
    for (index, item) in items.iter().enumerate() {
        ui.horizontal_top(|ui| {
            let glyph = if item.done { icon::CHECKBOX_ON } else { icon::CHECKBOX };
            let tint = if item.done { pal.accent } else { pal.text_soft };
            let tick = ui.add(egui::Label::new(RichText::new(glyph).font(fonts::icon(14.0)).color(tint)).sense(Sense::click()));
            if tick.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                changed = Some((index, !item.done));
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let mut task = RichText::new(&item.task).font(fonts::body()).color(if item.done { pal.text_soft } else { pal.text });
                if item.done {
                    task = task.strikethrough();
                }
                ui.add(egui::Label::new(task).wrap());
                let detail: Vec<String> =
                    [item.owner.clone(), item.due.as_ref().map(|d| format!("due {d}"))].into_iter().flatten().collect();
                if !detail.is_empty() {
                    ui.label(RichText::new(detail.join(" · ")).font(fonts::caption()).color(pal.text_soft));
                }
            });
        });
    }
    changed
}

/// What to show where a summary would be when the general model is missing.
const NEEDS_MODEL: &str = "Summaries need the general model. The one on this PC only tidies dictation.";

/// Shown where a summary would be when only the general model can write
/// it: what's missing, and its download.
fn general_model_notice(app: &mut App, ui: &mut egui::Ui) {
    egui::Frame::new()
        .fill(alpha(p().accent, 0.10))
        .corner_radius(CornerRadius::same(radius::SMALL + 2))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::body(ui, NEEDS_MODEL);
            model_download_row(app, ui, Item::General, "Writes meeting summaries.");
        });
}
