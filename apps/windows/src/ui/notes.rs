// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Notes page, after NotesWindow.swift, NotesListView.swift and
//! NoteEditorView.swift: every note (pinned first, then recent) or search
//! results down the left, the chosen note in an editor on the right with a
//! Markdown preview. Edits save on their own a moment after you stop typing.

use super::kit;
use super::theme::{alpha, fonts, icon, p, radius};
use super::App;
use crate::config::{mods, Hotkey};
use crate::ipc;
use crate::notes::markdown::{self, Block};
use crate::notes::{store, text};
use crate::request::Request;
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Rect, RichText, Sense, Stroke, UiBuilder, Vec2,
};
use fnspeak_core::notes::{HitKind, Note, NoteDraft, NoteSource, SearchHit};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the list is read again, to pick up notes the tray saved or
/// titled meanwhile.
const RELOAD_EVERY: Duration = Duration::from_millis(800);
/// Edits are saved this long after the last keystroke.
const SAVE_AFTER: Duration = Duration::from_millis(700);
/// How long the Undo toast stays.
const TOAST_FOR: Duration = Duration::from_secs(6);
const LIST_WIDTH: f32 = 270.0;
const LIMIT: usize = 1000;
const SEARCH_LIMIT: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Selection {
    Note(i64),
}

#[derive(Default)]
pub struct State {
    notes: Vec<Note>,
    loaded: Option<Instant>,
    query: String,
    hits: Vec<SearchHit>,
    searched: Option<String>,
    selection: Option<Selection>,
    editor: Option<Editor>,
    /// Just deleted, for the Undo toast.
    deleted: Option<(Note, Instant)>,
}

/// The open note as it is on screen.
struct Editor {
    id: i64,
    title: String,
    body: String,
    tags: String,
    /// Edits not saved yet.
    dirty: bool,
    edited: Instant,
    /// The stored note's time, to notice when the tray retitled it.
    updated_at: i64,
}

impl Editor {
    fn new(note: &Note) -> Editor {
        Editor {
            id: note.id,
            title: note.title.clone(),
            body: note.body_md.clone(),
            tags: note.tags.join(", "),
            dirty: false,
            edited: Instant::now(),
            updated_at: note.updated_at,
        }
    }

    fn touched(&mut self) {
        self.dirty = true;
        self.edited = Instant::now();
    }
}

/// What a click asked for, done once drawing is over.
enum Action {
    New,
    Select(Selection),
    /// A meeting found by search: it opens on the Meetings page.
    OpenMeeting(i64),
    Delete(i64),
    TogglePin(i64),
    CopyMarkdown,
    Reveal,
    Undo,
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    if app.data.notes().is_none() {
        kit::page_header(ui, "Notes", None);
        ui.vertical_centered(|ui| {
            ui.add_space(80.0);
            kit::soft(ui, "Notes are unavailable: their store wouldn't open.");
        });
        return;
    }
    if app.notes_page.loaded.is_none_or(|t| t.elapsed() > RELOAD_EVERY) {
        reload(app);
    }
    if app.notes_page.searched.as_deref() != Some(app.notes_page.query.as_str()) {
        search(app);
    }
    sync_editor(app);

    let mut actions: Vec<Action> = Vec::new();
    header(ui, &mut actions);
    let area = ui.available_rect_before_wrap();
    let list = Rect::from_min_size(area.min, Vec2::new(LIST_WIDTH, area.height()));
    let detail = Rect::from_min_max(egui::pos2(area.left() + LIST_WIDTH + 1.0, area.top()), area.max);
    ui.painter().vline(list.right() + 0.5, area.y_range(), Stroke::new(1.0, p().line));
    ui.scope_builder(UiBuilder::new().max_rect(list).layout(Layout::top_down(Align::Min)), |ui| list_column(app, ui, &mut actions));
    ui.scope_builder(UiBuilder::new().max_rect(detail).layout(Layout::top_down(Align::Min)), |ui| detail_column(app, ui, &mut actions));
    ui.advance_cursor_after_rect(area);
    toast(app, ui.ctx(), &mut actions);
    shortcuts(app, ui.ctx(), &mut actions);

    for action in actions {
        run(app, ui.ctx(), action);
    }
    // Save a moment after the last keystroke, and come back for it.
    if let Some(editor) = &app.notes_page.editor {
        if editor.dirty {
            if editor.edited.elapsed() >= SAVE_AFTER {
                save(app);
            } else {
                ui.ctx().request_repaint_after(SAVE_AFTER);
            }
        }
    }
    if app.notes_page.deleted.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

/// Open the page on one note, for a notes bar search hit.
pub fn select(app: &mut App, id: i64) {
    flush(app);
    app.notes_page.query.clear();
    app.notes_page.selection = Some(Selection::Note(id));
    app.notes_page.loaded = None;
}

/// Save the open note's edits now, before leaving it.
pub fn flush(app: &mut App) {
    save(app);
}

// ---- Reading ----

fn reload(app: &mut App) {
    let Some(store) = app.data.notes() else { return };
    let state = &mut app.notes_page;
    state.notes = store.notes(LIMIT);
    state.loaded = Some(Instant::now());
    if state.selection.is_none() {
        state.selection = state.notes.first().map(|n| Selection::Note(n.id));
    }
    if !state.query.trim().is_empty() {
        state.hits = store.search(&state.query, SEARCH_LIMIT);
    }
    // The editor follows the stored note (a title the tray wrote, say)
    // unless it has edits on the way.
    if let Some(editor) = &state.editor {
        if !editor.dirty {
            match state.notes.iter().find(|n| n.id == editor.id) {
                // Times are whole seconds, and a title can land in the same
                // second as the save it follows, so compare the words too.
                Some(note) if note.updated_at != editor.updated_at || note.title != editor.title || note.body_md != editor.body => {
                    state.editor = Some(Editor::new(note))
                }
                None if store.note(editor.id).is_none() => state.editor = None,
                _ => {}
            }
        }
    }
}

fn search(app: &mut App) {
    let Some(store) = app.data.notes() else { return };
    let state = &mut app.notes_page;
    state.hits = store.search(&state.query, SEARCH_LIMIT);
    state.searched = Some(state.query.clone());
}

/// Open the selected note in the editor, saving the one it replaces.
fn sync_editor(app: &mut App) {
    let Some(Selection::Note(id)) = app.notes_page.selection else {
        save(app);
        app.notes_page.editor = None;
        return;
    };
    if app.notes_page.editor.as_ref().is_some_and(|e| e.id == id) {
        return;
    }
    save(app);
    let note = app.notes_page.notes.iter().find(|n| n.id == id).cloned().or_else(|| app.data.notes().and_then(|s| s.note(id)));
    app.notes_page.editor = note.as_ref().map(Editor::new);
}

fn searching(state: &State) -> bool {
    !state.query.trim().is_empty()
}

// ---- Writing ----

fn export_folder(app: &App) -> String {
    app.settings.notes_export_folder.clone()
}

/// Tell the webhook a note was created or changed, by way of the tray (it
/// stays up to send a note.updated once typing stops). Without a tray, sent
/// from here.
fn tell_webhook(app: &App, note: &Note, created: bool) {
    use crate::integrations::{self, webhook};
    let event = if created { webhook::Event::NoteCreated } else { webhook::Event::NoteUpdated };
    if !webhook::enabled(&app.settings.webhook_url, &app.settings.webhook_disabled_events, event) {
        return;
    }
    if !ipc::send_request(&Request::NoteSaved { id: note.id, created }) {
        if created {
            integrations::note_created(note);
        } else {
            integrations::note_updated(note);
        }
    }
}

fn save(app: &mut App) {
    let folder = export_folder(app);
    let Some(store) = app.data.notes() else { return };
    let state = &mut app.notes_page;
    let Some(editor) = state.editor.as_mut().filter(|e| e.dirty) else { return };
    editor.dirty = false;
    let Some(note) = store.note(editor.id) else { return };
    // An empty title is written for you, as on the Mac: the first words
    // now, then the cleanup model's title from the tray.
    let typed = editor.title.trim().to_string();
    let wants_title = typed.is_empty() && !editor.body.trim().is_empty();
    let title = if typed.is_empty() { fnspeak_core::summary::fallback_title(&editor.body) } else { typed };
    let draft =
        NoteDraft { title, body_md: editor.body.clone(), tags: text::merge_tags(&editor.tags, &editor.body), ..store::draft(&note) };
    let saved = match store.update(editor.id, &draft, &folder) {
        Ok(saved) => {
            // Show what was stored, as the Mac's editor does once a save
            // lands: the title written for you, and #tags from the body.
            editor.updated_at = saved.updated_at;
            if editor.title.trim().is_empty() {
                editor.title = saved.title.clone();
            }
            if text::merge_tags(&editor.tags, "") != saved.tags {
                editor.tags = saved.tags.join(", ");
            }
            if wants_title {
                ipc::send_request(&Request::Retitle { id: saved.id, current: saved.title.clone() });
            }
            state.loaded = None;
            saved
        }
        Err(e) => return log::error!("Couldn't save note {}: {e}", editor.id),
    };
    tell_webhook(app, &saved, false);
}

fn run(app: &mut App, ctx: &egui::Context, action: Action) {
    let folder = export_folder(app);
    match action {
        Action::New => {
            flush(app);
            app.notes_page.query.clear();
            let draft = NoteDraft {
                title: "Untitled".into(),
                body_md: String::new(),
                source: NoteSource::Quick,
                meeting_id: None,
                tags: vec![],
                pinned: false,
            };
            if let Some(Ok(note)) = app.data.notes().map(|s| s.create(&draft, &folder)) {
                app.notes_page.selection = Some(Selection::Note(note.id));
                tell_webhook(app, &note, true);
            }
            app.notes_page.loaded = None;
        }
        Action::Select(selection) => {
            flush(app);
            app.notes_page.selection = Some(selection);
        }
        Action::OpenMeeting(id) => {
            flush(app);
            app.go(super::Tab::MeetingsPage);
            super::meetings::select(app, id);
        }
        Action::Delete(id) => delete(app, id),
        Action::TogglePin(id) => {
            flush(app);
            let Some(store) = app.data.notes() else { return };
            let pinned =
                store.note(id).and_then(|note| store.update(id, &NoteDraft { pinned: !note.pinned, ..store::draft(&note) }, &folder).ok());
            if let Some(note) = pinned {
                tell_webhook(app, &note, false);
            }
            app.notes_page.loaded = None;
        }
        Action::CopyMarkdown => {
            flush(app);
            if let Some(editor) = &app.notes_page.editor {
                ctx.copy_text(text::markdown(&editor.title, &editor.body));
            }
        }
        Action::Reveal => {
            flush(app);
            let note = app.notes_page.editor.as_ref().and_then(|e| app.data.notes().and_then(|s| s.note(e.id)));
            if let Some(path) = note.and_then(|n| store::write_export(&n, &folder).ok()) {
                // Explorer wants `/select,"path"` as one argument, quoted its own way.
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
            }
        }
        Action::Undo => {
            let Some((note, _)) = app.notes_page.deleted.take() else { return };
            if let Some(Ok(restored)) = app.data.notes().map(|s| s.create(&store::draft(&note), &folder)) {
                app.notes_page.selection = Some(Selection::Note(restored.id));
                tell_webhook(app, &restored, true);
            }
            app.notes_page.loaded = None;
        }
    }
}

/// Delete a note, select the one after it, and offer Undo.
fn delete(app: &mut App, id: i64) {
    flush(app);
    let folder = export_folder(app);
    let Some(store) = app.data.notes() else { return };
    let Some(note) = store.note(id) else { return };
    if !store.delete(id, &folder) {
        return;
    }
    let state = &mut app.notes_page;
    if state.selection == Some(Selection::Note(id)) {
        let index = state.notes.iter().position(|n| n.id == id).unwrap_or(0);
        let rest: Vec<&Note> = state.notes.iter().filter(|n| n.id != id).collect();
        state.selection = rest.get(index.min(rest.len().saturating_sub(1))).map(|n| Selection::Note(n.id));
        state.editor = None;
    }
    state.deleted = Some((note, Instant::now()));
    state.loaded = None;
}

// ---- Drawing ----

/// "Notes" with New note on the right, clear of the appearance button.
fn header(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    egui::Frame::new()
        .inner_margin(egui::Margin { left: super::theme::GUTTER as i8, right: 52, top: super::theme::PANEL_INSET as i8, bottom: 12 })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Notes").font(fonts::title()).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::primary(ui, "New note").on_hover_text("New note (Ctrl+N)").clicked() {
                        actions.push(Action::New);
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
                    let width = ui.available_width() - if app.notes_page.query.is_empty() { 0.0 } else { 30.0 };
                    ui.add(
                        egui::TextEdit::singleline(&mut app.notes_page.query)
                            .hint_text("Search notes and meetings")
                            .frame(egui::Frame::NONE)
                            .desired_width(width),
                    );
                    if !app.notes_page.query.is_empty() && kit::icon_button(ui, icon::CLOSE, "Clear").clicked() {
                        app.notes_page.query.clear();
                    }
                });
            });
    });
    egui::ScrollArea::vertical().id_salt("notes-list").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 12 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            if searching(&app.notes_page) {
                search_results(app, ui, actions);
            } else {
                all_notes(app, ui, actions);
            }
        });
    });
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(title).font(FontId::new(11.0, fonts::semibold())).color(p().text_soft));
    });
    ui.add_space(3.0);
}

fn all_notes(app: &mut App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let pinned: Vec<&Note> = app.notes_page.notes.iter().filter(|n| n.pinned).collect();
    let rest: Vec<&Note> = app.notes_page.notes.iter().filter(|n| !n.pinned).collect();
    if !pinned.is_empty() {
        section_title(ui, "Pinned");
        for note in &pinned {
            note_row(ui, note, app.notes_page.selection, actions);
        }
    }
    section_title(ui, if pinned.is_empty() { "Notes" } else { "Recent" });
    for note in &rest {
        note_row(ui, note, app.notes_page.selection, actions);
    }
}

/// Text laid out to fit `width`, on at most `rows` lines.
pub(super) fn galley(ui: &egui::Ui, job: LayoutJob, width: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = job;
    job.wrap = TextWrapping { max_width: width, max_rows: rows, break_anywhere: rows == 1, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(job))
}

pub(super) fn plain(text: &str, font: FontId, color: Color32) -> LayoutJob {
    LayoutJob::single_section(text.to_string(), TextFormat { font_id: font, color, ..Default::default() })
}

/// A row's background: an accent wash when selected, a faint one on hover.
pub(super) fn row_background(ui: &egui::Ui, rect: Rect, selected: bool, hovered: bool) {
    let pal = p();
    let fill = if selected {
        alpha(pal.accent, 0.12)
    } else if hovered {
        alpha(pal.text, 0.05)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(radius::SMALL), fill);
}

/// One note in the list: title, the body's first words, when and its tags.
fn note_row(ui: &mut egui::Ui, note: &Note, selection: Option<Selection>, actions: &mut Vec<Action>) {
    let pal = p();
    let width = ui.available_width();
    let inner = width - 20.0;
    let pin_room = if note.pinned { 14.0 } else { 0.0 };
    let title =
        galley(ui, plain(if note.title.is_empty() { "Untitled" } else { &note.title }, fonts::medium(), pal.text), inner - pin_room, 1);
    let preview =
        galley(ui, plain(&text::preview(&note.title, &note.body_md), FontId::new(12.0, FontFamily::Proportional), pal.text_soft), inner, 2);
    let mut caption = relative_time(note.updated_at);
    if !note.tags.is_empty() {
        caption = format!("{caption}   {}", note.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
    }
    let caption = galley(ui, plain(&caption, fonts::caption(), pal.text_faint), inner, 1);
    let height = 7.0 + title.size().y + 2.0 + preview.size().y + 2.0 + caption.size().y + 7.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let selected = selection == Some(Selection::Note(note.id));
    row_background(ui, rect, selected, response.hovered());
    let left = rect.left() + 10.0;
    let mut y = rect.top() + 7.0;
    if note.pinned {
        ui.painter().text(
            egui::pos2(left + 5.0, y + title.size().y / 2.0),
            Align2::CENTER_CENTER,
            icon::PIN,
            fonts::icon(10.0),
            pal.warning,
        );
    }
    let title_height = title.size().y;
    ui.painter().galley(egui::pos2(left + pin_room, y), title, pal.text);
    y += title_height + 2.0;
    let preview_height = preview.size().y;
    ui.painter().galley(egui::pos2(left, y), preview, pal.text_soft);
    y += preview_height + 2.0;
    ui.painter().galley(egui::pos2(left, y), caption, pal.text_faint);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        actions.push(Action::Select(Selection::Note(note.id)));
    }
    response.context_menu(|ui| {
        if ui.button(if note.pinned { "Unpin" } else { "Pin" }).clicked() {
            actions.push(Action::TogglePin(note.id));
        }
        if ui.button("Copy as Markdown").clicked() {
            ui.ctx().copy_text(text::markdown(&note.title, &note.body_md));
        }
        ui.separator();
        if ui.button(RichText::new("Delete").color(p().critical)).clicked() {
            actions.push(Action::Delete(note.id));
        }
    });
}

fn search_results(app: &mut App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    if app.notes_page.hits.is_empty() {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            kit::soft(ui, "No matches");
        });
        return;
    }
    ui.add_space(4.0);
    for hit in &app.notes_page.hits {
        let (selected, action) = match (hit.kind, hit.note_id, hit.meeting_id) {
            (HitKind::Note, Some(id), _) => (app.notes_page.selection == Some(Selection::Note(id)), Action::Select(Selection::Note(id))),
            (HitKind::Meeting | HitKind::Segment, _, Some(id)) => (false, Action::OpenMeeting(id)),
            _ => continue,
        };
        hit_row(ui, hit, selected, action, actions);
    }
}

/// The snippet with its matches in bold, as the core marks them.
pub(super) fn snippet_job(snippet: &str, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let snippet = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
    for span in markdown::inline(&snippet) {
        let family = if span.bold { fonts::semibold() } else { FontFamily::Proportional };
        job.append(&span.text, 0.0, TextFormat { font_id: FontId::new(12.0, family), color, ..Default::default() });
    }
    job
}

/// One search hit: what kind, the title, and the snippet.
fn hit_row(ui: &mut egui::Ui, hit: &SearchHit, selected: bool, action: Action, actions: &mut Vec<Action>) {
    let pal = p();
    let width = ui.available_width();
    let inner = width - 38.0;
    let title = galley(ui, plain(if hit.title.is_empty() { "Untitled" } else { &hit.title }, fonts::medium(), pal.text), inner, 1);
    let snippet = galley(ui, snippet_job(&hit.snippet, pal.text_soft), inner, 2);
    let height = 6.0 + title.size().y + 1.0 + snippet.size().y + 6.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    row_background(ui, rect, selected, response.hovered());
    let glyph = match hit.kind {
        HitKind::Note => icon::NOTE,
        HitKind::Meeting => icon::PEOPLE,
        HitKind::Segment => icon::QUOTE,
    };
    let top = rect.top() + 6.0;
    ui.painter().text(
        egui::pos2(rect.left() + 17.0, top + title.size().y / 2.0),
        Align2::CENTER_CENTER,
        glyph,
        fonts::icon(12.0),
        pal.text_soft,
    );
    let title_height = title.size().y;
    ui.painter().galley(egui::pos2(rect.left() + 30.0, top), title, pal.text);
    ui.painter().galley(egui::pos2(rect.left() + 30.0, top + title_height + 1.0), snippet, pal.text_soft);
    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        actions.push(action);
    }
}

fn detail_column(app: &mut App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    match app.notes_page.selection {
        Some(Selection::Note(_)) if app.notes_page.editor.is_some() => editor(app, ui, actions),
        _ => empty(app, ui),
    }
}

fn empty(app: &App, ui: &mut egui::Ui) {
    let pal = p();
    let key = Hotkey { vk: app.settings.notes_hotkey_key_code, modifiers: app.settings.notes_hotkey_modifiers & mods::ALL }.display_name();
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - 60.0).max(40.0));
        ui.spacing_mut().item_spacing.y = 8.0;
        kit::glyph(ui, icon::NOTE, 34.0, pal.text_faint);
        let none = app.notes_page.notes.is_empty();
        kit::soft(ui, if none { "No notes yet" } else { "Pick a note" });
        if none {
            ui.label(RichText::new(format!("Press {key} anywhere to jot one down.")).font(fonts::support()).color(pal.text_faint));
        }
    });
}

/// "Quick note · Nov 17, 2026 at 9:30 AM · 42 words".
fn meta(note: &Note, body: &str) -> String {
    use chrono::{Local, TimeZone};
    let source = match note.source {
        NoteSource::Quick => "Quick note",
        NoteSource::Dictation => "From dictation",
        NoteSource::Meeting => "From a meeting",
    };
    let created =
        Local.timestamp_opt(note.created_at, 0).single().map(|t| t.format("%b %-d, %Y at %-I:%M %p").to_string()).unwrap_or_default();
    let words = text::word_count(body);
    format!("{source} · {created} · {words} {}", if words == 1 { "word" } else { "words" })
}

fn editor(app: &mut App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let pal = p();
    let export_on = !app.settings.notes_export_folder.is_empty();
    let preview = app.settings.notes_preview;
    let Some(note) =
        app.notes_page.editor.as_ref().and_then(|e| {
            app.notes_page.notes.iter().find(|n| n.id == e.id).cloned().or_else(|| app.data.notes().and_then(|s| s.note(e.id)))
        })
    else {
        return;
    };
    let mut toggle_preview = false;
    // This note's actions, along the top.
    egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 12, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            // Who can see it on the server, when signed in, syncing and on a team.
            super::account::share_menu(app, ui, "note", note.id);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if kit::icon_button(ui, icon::DELETE, "Delete note").clicked() {
                    actions.push(Action::Delete(note.id));
                }
                if export_on && kit::icon_button(ui, icon::FOLDER, "Show the exported Markdown file in File Explorer").clicked() {
                    actions.push(Action::Reveal);
                }
                if kit::icon_button(ui, icon::COPY, "Copy as Markdown").clicked() {
                    actions.push(Action::CopyMarkdown);
                }
                if kit::icon_button(
                    ui,
                    if note.pinned { icon::UNPIN } else { icon::PIN },
                    if note.pinned { "Unpin" } else { "Pin to the top" },
                )
                .clicked()
                {
                    actions.push(Action::TogglePin(note.id));
                }
                if kit::icon_button(
                    ui,
                    if preview { icon::EDIT } else { icon::SHOW },
                    if preview { "Edit Markdown" } else { "Show preview" },
                )
                .clicked()
                {
                    toggle_preview = true;
                }
            });
        });
    });
    if toggle_preview {
        app.settings.notes_preview = !preview;
    }
    let Some(editor) = app.notes_page.editor.as_mut() else { return };
    egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let title = egui::TextEdit::singleline(&mut editor.title)
            .hint_text("Title (leave empty to have one written)")
            .font(FontId::new(20.0, fonts::semibold()))
            .frame(egui::Frame::NONE)
            .desired_width(f32::INFINITY);
        if ui.add(title).changed() {
            editor.touched();
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("#").font(fonts::support()).color(pal.text_faint));
            let room = (ui.available_width() - 290.0).max(120.0);
            if ui
                .add(
                    egui::TextEdit::singleline(&mut editor.tags)
                        .hint_text("Add tags")
                        .font(fonts::support())
                        .frame(egui::Frame::NONE)
                        .desired_width(room),
                )
                .changed()
            {
                editor.touched();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(meta(&note, &editor.body)).font(fonts::support()).color(pal.text_faint));
            });
        });
    });
    let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, CornerRadius::ZERO, pal.line);
    egui::ScrollArea::vertical().id_salt(("note-body", editor.id)).auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 12, bottom: 16 }).show(ui, |ui| {
            if app.settings.notes_preview {
                if let Some(line) = markdown_preview(ui, &editor.body, true) {
                    editor.body = text::toggle_task(&editor.body, line);
                    editor.touched();
                }
            } else {
                let size = Vec2::new(ui.available_width(), (ui.available_height() - 4.0).max(200.0));
                let body = egui::TextEdit::multiline(&mut editor.body)
                    .font(FontId::new(14.0, FontFamily::Proportional))
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY)
                    .min_size(size);
                if ui.add(body).changed() {
                    editor.touched();
                }
            }
        });
    });
}

/// One line of Markdown's inline styles, as a layout job.
fn inline_job(text: &str, size: f32, color: Color32, strike: bool) -> LayoutJob {
    let pal = p();
    let mut job = LayoutJob::default();
    for span in markdown::inline(text) {
        let mut format = TextFormat {
            font_id: FontId::new(size, if span.bold { fonts::semibold() } else { FontFamily::Proportional }),
            color,
            italics: span.italic,
            ..Default::default()
        };
        if span.code {
            format.font_id = FontId::new(size - 1.5, FontFamily::Monospace);
            format.background = alpha(pal.text_soft, 0.14);
        }
        if span.link.is_some() {
            format.underline = Stroke::new(1.0, color);
        }
        if strike {
            format.strikethrough = Stroke::new(1.0, pal.text_soft);
        }
        job.append(&span.text, 0.0, format);
    }
    job
}

fn styled(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, strike: bool) {
    ui.add(egui::Label::new(inline_job(text, size, color, strike)).wrap().selectable(true));
}

/// The rendered note. Returns the line of a task that was ticked, when
/// ticking is allowed.
pub(super) fn markdown_preview(ui: &mut egui::Ui, body: &str, tickable: bool) -> Option<usize> {
    let pal = p();
    let mut ticked = None;
    ui.spacing_mut().item_spacing.y = 4.0;
    for block in markdown::blocks(body) {
        match block {
            Block::Heading(level, text) => {
                ui.add_space(if level == 1 { 6.0 } else { 4.0 });
                let size = match level {
                    1 => 22.0,
                    2 => 18.0,
                    _ => 15.0,
                };
                ui.add(
                    egui::Label::new(RichText::new(text).font(FontId::new(size, fonts::semibold())).color(pal.text))
                        .wrap()
                        .selectable(true),
                );
            }
            Block::Task { done, text, line, indent } => {
                ui.horizontal(|ui| {
                    ui.add_space(indent as f32 * 16.0);
                    let glyph = if done { icon::CHECKBOX_ON } else { icon::CHECKBOX };
                    let tint = if done { pal.accent } else { pal.text_soft };
                    let response = ui.add(egui::Label::new(RichText::new(glyph).font(fonts::icon(13.0)).color(tint)).sense(if tickable {
                        Sense::click()
                    } else {
                        Sense::hover()
                    }));
                    if tickable && response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        ticked = Some(line);
                    }
                    styled(ui, &text, 14.0, if done { pal.text_soft } else { pal.text }, done);
                });
            }
            Block::Bullet { text, indent } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(indent as f32 * 16.0);
                    ui.label(RichText::new("•").font(FontId::new(14.0, FontFamily::Proportional)).color(pal.text_soft));
                    styled(ui, &text, 14.0, pal.text, false);
                });
            }
            Block::Numbered { number, text, indent } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(indent as f32 * 16.0);
                    ui.label(RichText::new(number).font(FontId::new(14.0, FontFamily::Proportional)).color(pal.text_soft));
                    styled(ui, &text, 14.0, pal.text, false);
                });
            }
            Block::Quote(text) => {
                ui.horizontal_top(|ui| {
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(3.0, 18.0), Sense::hover());
                    ui.painter().rect_filled(bar, CornerRadius::same(1), alpha(pal.text_soft, 0.4));
                    styled(ui, &text, 14.0, pal.text_soft, false);
                });
            }
            Block::Code(text) => {
                egui::Frame::new()
                    .fill(alpha(pal.text_soft, 0.1))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(text).font(FontId::new(12.0, FontFamily::Monospace)).color(pal.text))
                                .wrap()
                                .selectable(true),
                        );
                    });
            }
            Block::Paragraph(text) => styled(ui, &text, 14.0, pal.text, false),
            Block::Blank => ui.add_space(4.0),
        }
    }
    ticked
}

/// "Deleted “title”  Undo", at the bottom for a few seconds.
fn toast(app: &mut App, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some((note, at)) = &app.notes_page.deleted else { return };
    if at.elapsed() > TOAST_FOR {
        app.notes_page.deleted = None;
        return;
    }
    let pal = p();
    let title = if note.title.is_empty() { "Untitled".to_string() } else { note.title.clone() };
    egui::Area::new(egui::Id::unique("notes-undo-toast")).anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0)).show(ctx, |ui| {
        egui::Frame::new()
            .fill(pal.raised)
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let shown: String =
                        if title.chars().count() > 40 { format!("{}…", title.chars().take(39).collect::<String>()) } else { title };
                    ui.label(RichText::new(format!("Deleted \u{201C}{shown}\u{201D}")).font(fonts::body()).color(pal.text));
                    if kit::text_link(ui, "Undo").on_hover_text("Undo (Ctrl+Z)").clicked() {
                        actions.push(Action::Undo);
                    }
                });
            });
    });
}

/// Ctrl+N for a new note, and, while no field has the keyboard, Ctrl+Z to
/// undo a delete and Delete to delete the open note.
fn shortcuts(app: &App, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let typing = ctx.memory(|m| m.focused().is_some());
    let (new, undo, delete) = ctx.input(|i| {
        (
            i.modifiers.command && i.key_pressed(egui::Key::N),
            i.modifiers.command && i.key_pressed(egui::Key::Z),
            i.key_pressed(egui::Key::Delete),
        )
    });
    if new {
        actions.push(Action::New);
    }
    if typing {
        return;
    }
    if undo && app.notes_page.deleted.is_some() {
        actions.push(Action::Undo);
    }
    if delete {
        if let Some(Selection::Note(id)) = app.notes_page.selection {
            actions.push(Action::Delete(id));
        }
    }
}

/// "just now", "5 minutes ago", "yesterday", "3 weeks ago".
fn relative_time(at: i64) -> String {
    use chrono::{Local, TimeZone};
    let ago = (super::data::now() - at).max(0);
    let plural = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    let days = Local.timestamp_opt(at, 0).single().map(|t| (Local::now().date_naive() - t.date_naive()).num_days()).unwrap_or(ago / 86_400);
    match ago {
        0..60 => "just now".into(),
        60..3600 => plural(ago / 60, "minute"),
        _ if days == 0 => plural(ago / 3600, "hour"),
        _ if days == 1 => "yesterday".into(),
        _ if days < 7 => plural(days, "day"),
        _ if days < 30 => plural(days / 7, "week"),
        _ if days < 365 => plural(days / 30, "month"),
        _ => plural(days / 365, "year"),
    }
}
