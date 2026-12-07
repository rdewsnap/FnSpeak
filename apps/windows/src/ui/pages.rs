// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The main window's pages: Home, History, Vocabulary, Snippets and Style,
//! after HomeView.swift, HistoryView.swift, VocabularyTab.swift,
//! SnippetsTab.swift and StyleTab.swift, plus the setup checklist and the
//! model download row they share.

use super::kit::{self, Kind, Size, TagKind};
use super::theme::{alpha, fonts, icon, p, radius, space};
use super::{data, App, Tab};
use crate::config::{AppCategory, WRITING_STYLES};
use crate::download::{self, Item};
use eframe::egui::{self, Align, Align2, CornerRadius, Layout, RichText, Sense, Vec2};
use fnspeak_core::history::Entry;

#[derive(Default)]
pub struct State {
    pub history_query: String,
    pub history_shown_raw: std::collections::HashSet<i64>,
    pub copied: Option<(i64, std::time::Instant)>,
    pub new_term: String,
    pub term_search: String,
    pub term_filter: String,
    pub vocab_notice: Option<(String, bool)>,
    pub snippet_draft: Option<SnippetDraft>,
    /// A team snippet whose Remove is waiting to be confirmed.
    pub removing_team_snippet: Option<String>,
    /// The word pack matrix as last read, and when.
    pub word_packs: Option<(std::time::Instant, Vec<data::PackRow>)>,
}

pub struct SnippetDraft {
    pub id: Option<String>,
    pub trigger: String,
    pub text: String,
    pub problem: Option<String>,
    /// A team snippet being edited: its team.
    pub team: Option<String>,
}

/// What most people manage on a keyboard, for the time-saved estimate.
const TYPING_WPM: f64 = 40.0;

/// A model download: what it is, its size, and a button, a progress bar or a tick.
pub fn model_download_row(app: &mut App, ui: &mut egui::Ui, item: Item, note: &str) {
    let pal = p();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            kit::medium(ui, item.title());
            kit::note(ui, &format!("{} · {} from {}", note, item.size(), item.source()));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if item.is_present() {
                kit::tag(ui, "Downloaded", TagKind::Good);
                return;
            }
            match app.download_state(item) {
                download::State::Downloading(fraction) => {
                    if kit::button_kind(ui, "Cancel", Kind::Secondary, Size::Small, true).clicked() {
                        app.cancel_download(item);
                    }
                    let label = fraction.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(|| "Starting…".into());
                    ui.label(RichText::new(label).font(fonts::support()).color(pal.text_soft));
                    kit::progress(ui, fraction.unwrap_or(0.0) as f32, 120.0);
                }
                download::State::Unpacking => {
                    ui.label(RichText::new("Unpacking…").font(fonts::support()).color(pal.text_soft));
                }
                download::State::Failed(message) => {
                    if kit::button_kind(ui, "Try Again", Kind::Secondary, Size::Small, true).clicked() {
                        app.download(item);
                    }
                    kit::colored_note(ui, &message, pal.critical);
                }
                download::State::Idle | download::State::Done => {
                    if kit::button_kind(ui, "Download", Kind::Secondary, Size::Small, true).clicked() {
                        app.download(item);
                    }
                }
            }
        });
    });
}

/// Models this setup needs that aren't on disk yet.
pub fn missing_models(app: &App) -> Vec<(Item, &'static str)> {
    let mut missing = Vec::new();
    if app.settings.speech_engine == "whisper" {
        if !Item::Whisper.is_present() {
            missing.push((Item::Whisper, "Needed to hear you."));
        }
    } else if !Item::Parakeet.is_present() {
        missing.push((Item::Parakeet, "Needed to hear you."));
    }
    if app.settings.mode == "local" && !Item::Cleanup.is_present() {
        missing.push((Item::Cleanup, "Needed for local cleanup."));
    }
    if app.settings.mode == "local" && crate::paths::llama_server(&app.settings.llama_server_path).is_none() {
        missing.push((Item::LlamaServer, "Needed for local cleanup."));
    }
    missing
}

/// The short list of things that make FnSpeak fully work, in the sidebar
/// until they're done or hidden.
pub fn setup_checklist(app: &mut App, ui: &mut egui::Ui) {
    let pal = p();
    let steps: [(&str, bool, Tab); 4] = [
        ("Allow the microphone", data::microphone_allowed(), Tab::Dictation),
        ("Download the speech model", Item::Parakeet.is_present() || Item::Whisper.is_present(), Tab::Home),
        ("Choose how cleanup works", app.settings.onboarded, Tab::Cleanup),
        ("Connect your calendar", app.settings.calendars_in_use().next().is_some(), Tab::Integrations),
    ];
    let done = steps.iter().filter(|s| s.1).count();
    if app.settings.setup_checklist_hidden || done == steps.len() {
        return;
    }
    egui::Frame::new()
        .fill(pal.raised)
        .stroke(egui::Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(radius::MEDIUM))
        .inner_margin(egui::Margin::same(11))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Finish setting up").font(egui::FontId::new(12.0, fonts::semibold())));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::icon_button(ui, icon::CLOSE, "Hide this. Everything here is also in Settings.").clicked() {
                        app.settings.setup_checklist_hidden = true;
                    }
                });
            });
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(2), alpha(pal.text, 0.1));
            let mut fill = rect;
            fill.set_width(width * done as f32 / steps.len() as f32);
            ui.painter().rect_filled(fill, CornerRadius::same(2), pal.good);
            ui.spacing_mut().item_spacing.y = 5.0;
            for (title, finished, tab) in steps {
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 18.0), if finished { Sense::hover() } else { Sense::click() });
                let glyph = if finished { icon::CHECK_CIRCLE } else { icon::CIRCLE };
                ui.painter().text(
                    egui::pos2(rect.left() + 6.0, rect.center().y),
                    Align2::CENTER_CENTER,
                    glyph,
                    fonts::icon(12.0),
                    if finished { pal.good } else { pal.text_faint },
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 19.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    title,
                    egui::FontId::new(12.0, egui::FontFamily::Proportional),
                    if finished { pal.text_soft } else { pal.text },
                );
                if response.clicked() {
                    app.go(tab);
                }
            }
        });
}

fn scroll_page(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 30, bottom: 28 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 22.0;
            add(ui);
        });
    });
}

/// Home's "Up next", after HomeView.upNext: the meeting that's on or starts
/// within the hour, with its join link; or, with no calendar, where to add one.
fn up_next(app: &mut App, ui: &mut egui::Ui) {
    let pal = p();
    let now = chrono::Utc::now().timestamp();
    let upcoming = app.status.as_ref().map(|s| s.calendar.upcoming.clone()).unwrap_or_default();
    if let Some(meeting) = crate::calendar::next(&upcoming, now).cloned() {
        kit::card(ui, 12.0, |ui| {
            ui.horizontal(|ui| {
                kit::glyph(ui, icon::CALENDAR, 14.0, pal.text_soft);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.set_max_width(ui.available_width() - 260.0);
                    ui.add(egui::Label::new(RichText::new(&meeting.title).font(fonts::medium()).color(pal.text)).truncate());
                    kit::note(ui, &if meeting.is_now(now) { "On now".to_string() } else { format!("Starts {}", meeting.when(now)) });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    match &meeting.join_url {
                        Some(url) => {
                            if kit::primary(ui, "Join and Record").clicked() {
                                data::open_url(url);
                                // As on the Mac: the event on now names it.
                                crate::ipc::send_request(&crate::request::Request::StartMeeting { title: None });
                            }
                            let join = match meeting.service() {
                                Some(service) => format!("Join on {service}"),
                                None => "Join".into(),
                            };
                            if kit::button(ui, &join).clicked() {
                                data::open_url(url);
                            }
                        }
                        None => {
                            if kit::button(ui, "Record").clicked() {
                                crate::ipc::send_request(&crate::request::Request::StartMeeting { title: None });
                            }
                        }
                    }
                });
            });
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(20));
    } else if app.settings.calendars_in_use().next().is_none() && !app.settings.calendar_prompt_hidden {
        kit::card(ui, 12.0, |ui| {
            ui.horizontal(|ui| {
                kit::glyph(ui, icon::CALENDAR, 14.0, pal.text_soft);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    kit::medium(ui, "See your next meeting here");
                    kit::note(ui, "Connect Google, Outlook or iCloud to get reminders and join links.");
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::icon_button(ui, icon::CLOSE, "Hide this. Calendars are under Connectors.").clicked() {
                        app.settings.calendar_prompt_hidden = true;
                    }
                    if kit::button(ui, "Connect a Calendar").clicked() {
                        app.go(Tab::Integrations);
                    }
                });
            });
        });
    }
}

pub fn home(app: &mut App, ui: &mut egui::Ui) {
    let pal = p();
    let key = app.settings.hotkey().display_name();
    scroll_page(ui, |ui| {
        // Hero
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                ui.label(RichText::new(if app.settings.trigger_style == "toggle" { "Press" } else { "Hold" }).font(fonts::display()));
                kit::keycap(ui, &key, 20.0);
                ui.label(RichText::new("and talk.").font(fonts::display()));
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                kit::dot(ui, app.summary_color(), 8.0);
                ui.label(RichText::new(status_line(app)).font(fonts::body()).color(pal.text_soft));
            });
        });

        // Problems
        let missing = missing_models(app);
        if !missing.is_empty() {
            kit::card(ui, 14.0, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                kit::medium(
                    ui,
                    match missing.len() {
                        1 => "One download to go",
                        2 => "Two downloads to go",
                        _ => "Three downloads to go",
                    },
                );
                for (item, note) in &missing {
                    model_download_row(app, ui, *item, note);
                }
                kit::note(ui, "Models run on this PC. They're downloaded once and nothing is sent back.");
            });
        }
        problems(app, ui, missing.is_empty());

        up_next(app, ui);

        // Stats
        let stats = app.data.stats(7);
        ui.columns(3, |cols| {
            let words = stats.as_ref().map(|s| group(s.recent_words)).unwrap_or_else(|| "–".into());
            let pace = stats
                .as_ref()
                .filter(|s| s.spoken_ms > 5_000 && s.words > 0)
                .map(|s| format!("{}", (s.words as f64 / (s.spoken_ms as f64 / 60_000.0)).round() as i64))
                .unwrap_or_else(|| "–".into());
            let saved = stats.as_ref().and_then(|s| {
                if s.words <= 0 {
                    return None;
                }
                let minutes = s.words as f64 / TYPING_WPM - s.spoken_ms as f64 / 60_000.0;
                if minutes < 1.0 {
                    return (minutes > 0.0).then(|| "<1 min".to_string());
                }
                Some(if minutes < 90.0 { format!("{} min", minutes.round() as i64) } else { format!("{:.1} hr", minutes / 60.0) })
            });
            stat_tile(&mut cols[0], &words, "words this week");
            stat_tile(&mut cols[1], &pace, "words a minute");
            stat_tile(&mut cols[2], saved.as_deref().unwrap_or("–"), "saved over typing");
        });

        // Recent
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let recent = app.data.history("", 5);
            ui.horizontal(|ui| {
                kit::heading(ui, "Recent");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !recent.is_empty() && kit::text_link(ui, "See all").clicked() {
                        app.go(Tab::History);
                    }
                });
            });
            kit::card(ui, 6.0, |ui| {
                if recent.is_empty() {
                    egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        kit::soft(
                            ui,
                            if app.engine_state() == "loading" {
                                "Loading…"
                            } else {
                                "Your dictations show up here. Try one in any text field."
                            },
                        );
                    });
                } else {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for entry in &recent {
                        history_row(app, ui, entry, true);
                    }
                }
            });
        });

        // Shortcuts
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::heading(ui, "Shortcuts");
            let mut rows: Vec<(&str, Option<&str>, String)> = Vec::new();
            match app.settings.trigger_style.as_str() {
                "toggle" => rows.push(("Start and stop dictating", Some("press"), key.clone())),
                "hold" => rows.push(("Dictate", Some("hold"), key.clone())),
                _ => {
                    rows.push(("Dictate", Some("hold"), key.clone()));
                    rows.push(("Dictate hands-free", Some("double-tap"), key.clone()));
                }
            }
            if app.settings.escape_cancels {
                rows.push(("Cancel a dictation", None, "Esc".into()));
            }
            rows.push(("Swap the last dictation for what was heard", None, "Ctrl+Alt+Z".into()));
            kit::card(ui, 0.0, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, (what, prefix, keycap)) in rows.iter().enumerate() {
                    if i > 0 {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(egui::pos2(rect.left() + 14.0, rect.top()), rect.max),
                            CornerRadius::ZERO,
                            pal.line,
                        );
                    }
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 0)).show(ui, |ui| {
                        ui.set_height(36.0);
                        ui.horizontal_centered(|ui| {
                            kit::body(ui, what);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                kit::keycap(ui, keycap, 11.5);
                                if let Some(prefix) = prefix {
                                    ui.label(RichText::new(*prefix).font(fonts::support()).color(pal.text_soft));
                                }
                            });
                        });
                    });
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                // The notes bar lives in the tray app, which opens it.
                let running = app.status.is_some();
                let new_note = kit::button_kind(ui, "New note", Kind::Secondary, Size::Regular, running);
                if !running {
                    new_note.on_hover_text("FnSpeak isn't running.");
                } else if new_note.clicked() {
                    crate::ipc::send_request(&crate::request::Request::NewNote);
                }
                // Meetings are recorded by the tray app too.
                let start = kit::button_kind(ui, "Start a meeting", Kind::Secondary, Size::Regular, running);
                if !running {
                    start.on_hover_text("FnSpeak isn't running.");
                } else if start.clicked() {
                    crate::ipc::send_request(&crate::request::Request::StartMeeting { title: None });
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::text_link(ui, "Change the hotkey…").clicked() {
                        app.go(Tab::Dictation);
                    }
                });
            });
        });
    });
}

fn status_line(app: &App) -> String {
    if app.settings.paused {
        return "Paused".into();
    }
    match app.status.as_ref().map(|s| s.engine.as_str()) {
        None => "FnSpeak isn't running. Start it from the Start menu.".into(),
        Some("loading") => "Loading the speech model…".into(),
        Some("failed") => {
            if missing_models(app).is_empty() {
                "Dictation isn't working yet".into()
            } else {
                "Waiting for the speech model".into()
            }
        }
        _ => {
            let speech = if app.settings.speech_engine == "whisper" { "Whisper" } else { "speech on this PC" };
            let warning = app.status.as_ref().and_then(|s| s.cleanup_warning.clone());
            let mode = if warning.is_none() { app.settings.mode.as_str() } else { "filterOnly" };
            // Only worth saying when something does leave: the text, never the audio.
            let place = if mode == "cloud" { " · speech stays on this PC" } else { "" };
            format!("Ready · {speech} · {}{place}", crate::config::mode_label(mode))
        }
    }
}

fn problems(app: &mut App, ui: &mut egui::Ui, models_ok: bool) {
    let pal = p();
    let mut items: Vec<(&str, egui::Color32, &str, String, &str, Tab)> = Vec::new();
    if !data::microphone_allowed() {
        items.push((
            icon::MIC,
            pal.critical,
            "FnSpeak needs the microphone",
            "Windows has microphone access turned off for desktop apps. Turn it on in Settings → Privacy & security → Microphone.".into(),
            "Open Settings",
            Tab::Home,
        ));
    }
    if app.status.is_none() {
        items.push((
            icon::WARNING,
            pal.warning,
            "FnSpeak isn't running",
            "Dictation needs the FnSpeak tray app. Start it from the Start menu or the folder FnSpeak is in.".into(),
            "Start",
            Tab::Home,
        ));
    }
    if let Some(status) = &app.status {
        if status.engine == "failed" && models_ok {
            items.push((icon::WARNING, pal.critical, "The speech model didn't load", status.message.clone(), "Models…", Tab::Advanced));
        }
        if let Some(warning) = &status.cleanup_warning {
            if models_ok {
                items.push((icon::WAND, pal.warning, "Cleanup fell back to the filter", warning.clone(), "Cleanup…", Tab::Cleanup));
            }
        }
    }
    if app.settings.paused {
        items.push((
            icon::PAUSE,
            pal.text_soft,
            "Dictation is paused",
            "The hotkey does nothing until you resume.".into(),
            "Resume",
            Tab::Home,
        ));
    }
    for (glyph, tint, title, detail, button, tab) in items {
        kit::card(ui, 12.0, |ui| {
            ui.horizontal(|ui| {
                kit::glyph(ui, glyph, 14.0, tint);
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width() - 120.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    kit::medium(ui, title);
                    kit::note(ui, &detail);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::button(ui, button).clicked() {
                        match button {
                            "Open Settings" => data::open_url("ms-settings:privacy-microphone"),
                            "Resume" => {
                                app.settings.paused = false;
                            }
                            "Start" => {
                                let exe = std::env::current_exe().unwrap_or_default();
                                let _ = std::process::Command::new(exe).spawn();
                            }
                            _ => app.go(tab),
                        }
                    }
                });
            });
        });
    }
}

fn stat_tile(ui: &mut egui::Ui, value: &str, label: &str) {
    kit::card(ui, 14.0, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(value).font(fonts::stat()));
        ui.label(RichText::new(label).font(fonts::support()).color(p().text_soft));
    });
}

fn group(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn day_title(created_at: i64) -> (i64, String) {
    use chrono::{Datelike, Local, TimeZone};
    let when = Local.timestamp_opt(created_at, 0).single().unwrap_or_else(Local::now);
    let day = when.date_naive();
    let today = Local::now().date_naive();
    let title = if day == today {
        "Today".into()
    } else if Some(day) == today.pred_opt() {
        "Yesterday".into()
    } else {
        format!("{}, {} {}", when.format("%A"), when.format("%B"), day.day())
    };
    (day.num_days_from_ce() as i64, title)
}

/// One past dictation: where and when, the text, and what you can do with it.
fn history_row(app: &mut App, ui: &mut egui::Ui, entry: &Entry, compact: bool) -> bool {
    use chrono::{Local, TimeZone};
    let pal = p();
    let mut deleted = false;
    let has_raw = !entry.raw.trim().is_empty() && entry.raw.trim() != entry.text.trim();
    let showing_raw = app.pages.history_shown_raw.contains(&entry.id);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 7)).corner_radius(CornerRadius::same(radius::SMALL)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let from_phone = entry.app_id == crate::phone::protocol::APP_ID;
            kit::glyph(ui, if from_phone { icon::PHONE } else { icon::TEXT }, 13.0, pal.text_faint);
            let actions = if compact { 30.0 } else { 90.0 };
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - actions);
                ui.spacing_mut().item_spacing.y = 3.0;
                let text = if compact && entry.text.chars().count() > 160 {
                    format!("{}…", entry.text.chars().take(157).collect::<String>())
                } else {
                    entry.text.clone()
                };
                ui.add(egui::Label::new(RichText::new(text).font(fonts::body())).wrap().selectable(true));
                if showing_raw {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(2.0, 16.0), Sense::hover());
                        ui.painter().rect_filled(rect, CornerRadius::ZERO, alpha(pal.text, 0.15));
                        ui.add(
                            egui::Label::new(RichText::new(entry.raw.trim()).font(fonts::support()).color(pal.text_soft))
                                .wrap()
                                .selectable(true),
                        )
                        .on_hover_text("What the speech model heard, before cleanup");
                    });
                }
                let when = Local.timestamp_opt(entry.created_at, 0).single().map(|t| t.format("%-I:%M %p").to_string()).unwrap_or_default();
                // Phone dictations are filed as the Mac files them, shown as "iPhone".
                let app_name = if from_phone { "iPhone" } else { entry.app_id.trim_end_matches(".exe").trim_end_matches(".EXE") };
                let caption = if app_name.is_empty() { when } else { format!("{app_name} · {when}") };
                ui.label(RichText::new(caption).font(fonts::caption()).color(pal.text_faint));
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if !compact && kit::icon_button(ui, icon::DELETE, "Delete this dictation").clicked() {
                    app.data.delete_entry(entry.id);
                    deleted = true;
                }
                let copied = app.pages.copied.is_some_and(|(id, at)| id == entry.id && at.elapsed().as_secs_f32() < 1.2);
                if kit::icon_button(ui, if copied { icon::CHECK } else { icon::COPY }, "Copy").clicked() {
                    ui.ctx().copy_text(entry.text.clone());
                    app.pages.copied = Some((entry.id, std::time::Instant::now()));
                }
                if has_raw && !compact {
                    let tip = if showing_raw { "Hide what was heard" } else { "Show what was heard" };
                    if kit::icon_button(ui, if showing_raw { icon::HIDE } else { icon::SHOW }, tip).clicked() {
                        if showing_raw {
                            app.pages.history_shown_raw.remove(&entry.id);
                        } else {
                            app.pages.history_shown_raw.insert(entry.id);
                        }
                    }
                }
            });
        });
    });
    deleted
}

const HISTORY_LIMIT: usize = 500;

pub fn history(app: &mut App, ui: &mut egui::Ui) {
    let pal = p();
    let subtitle = format!("Text only, kept on this PC for {} days. Audio is never saved.", app.settings.history_days);
    kit::page_header(ui, "History", Some(&subtitle));
    egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 10 }).show(ui, |ui| {
        egui::Frame::new()
            .fill(alpha(pal.text, 0.06))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    kit::glyph(ui, icon::SEARCH, 12.0, pal.text_soft);
                    ui.add(
                        egui::TextEdit::singleline(&mut app.pages.history_query)
                            .hint_text("Search dictations")
                            .frame(egui::Frame::NONE)
                            .desired_width(ui.available_width() - 30.0),
                    );
                    if !app.pages.history_query.is_empty() && kit::icon_button(ui, icon::CLOSE, "Clear").clicked() {
                        app.pages.history_query.clear();
                    }
                });
            });
    });
    let entries = app.data.history(&app.pages.history_query, HISTORY_LIMIT);
    if entries.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(80.0);
            kit::glyph(ui, if app.pages.history_query.is_empty() { icon::WAVE } else { icon::SEARCH }, 26.0, pal.text_faint);
            if app.pages.history_query.is_empty() {
                kit::soft(ui, "Nothing dictated yet");
                ui.label(
                    RichText::new(format!("Hold {} in any app and talk.", app.settings.hotkey().display_name()))
                        .font(fonts::support())
                        .color(pal.text_faint),
                );
            } else {
                kit::soft(ui, &format!("No dictations match “{}”", app.pages.history_query));
            }
        });
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 20 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut last_day = None;
            for entry in &entries {
                let (day, title) = day_title(entry.created_at);
                if last_day != Some(day) {
                    last_day = Some(day);
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(title).font(egui::FontId::new(11.0, fonts::semibold())).color(pal.text_soft));
                    });
                    ui.add_space(4.0);
                }
                history_row(app, ui, entry, false);
            }
            if entries.len() == HISTORY_LIMIT {
                ui.label(
                    RichText::new(format!("Showing the latest {HISTORY_LIMIT}. Search to find older ones."))
                        .font(fonts::caption())
                        .color(pal.text_faint),
                );
            }
        });
    });
}

// ---- Vocabulary ----

const SOURCES: [(&str, &str); 7] = [
    ("project", "Projects"),
    ("contact", "Contacts"),
    ("calendar", "Calendar"),
    ("user", "Manual"),
    ("correction", "Corrections"),
    ("learned", "Learned"),
    ("team", "Team"),
];

fn source_label(source: &str) -> String {
    SOURCES.iter().find(|(k, _)| *k == source).map(|(_, l)| l.to_string()).unwrap_or_else(|| source.to_string())
}

fn source_name(source: fnspeak_core::vocab::Source) -> &'static str {
    use fnspeak_core::vocab::Source;
    match source {
        Source::Project => "project",
        Source::Contact => "contact",
        Source::Calendar => "calendar",
        Source::User => "user",
        Source::Correction => "correction",
        Source::Learned => "learned",
        Source::Team => "team",
    }
}

fn source_color(source: &str) -> egui::Color32 {
    let pal = p();
    match source {
        "project" => egui::Color32::from_rgb(10, 132, 255),
        "contact" => pal.good,
        "calendar" => pal.warning,
        "correction" => egui::Color32::from_rgb(175, 82, 222),
        "learned" => pal.accent,
        _ => pal.text_soft,
    }
}

pub fn vocabulary(app: &mut App, ui: &mut egui::Ui) {
    let pal = p();
    egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 16 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        let width = ui.available_width();
        ui.horizontal(|ui| {
            let response = kit::field(ui, &mut app.pages.new_term, "Add a name or term", width - 70.0);
            let submit = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (kit::button_kind(ui, "Add", Kind::Secondary, Size::Regular, !app.pages.new_term.trim().is_empty()).clicked() || submit)
                && !app.pages.new_term.trim().is_empty()
            {
                let term = app.pages.new_term.trim().to_string();
                app.data.add_terms(&[term]);
                app.pages.new_term.clear();
            }
        });
        ui.horizontal(|ui| {
            kit::field(ui, &mut app.pages.term_search, "Search", width - 170.0);
            if app.pages.term_filter.is_empty() {
                app.pages.term_filter = "all".into();
            }
            let mut options = vec![("all".to_string(), "All sources".to_string())];
            options.extend(SOURCES.iter().take(6).map(|(k, v)| (k.to_string(), v.to_string())));
            kit::picker(ui, "vocab-filter", &mut app.pages.term_filter, &options, 130.0);
        });

        let terms = app.data.terms();
        let query = app.pages.term_search.trim().to_lowercase();
        let mut visible: Vec<_> = terms
            .iter()
            .filter(|t| app.pages.term_filter == "all" || source_name(t.source) == app.pages.term_filter)
            .filter(|t| query.is_empty() || t.text.to_lowercase().contains(&query))
            .collect();
        visible.sort_by_key(|t| t.text.to_lowercase());
        // Room below the list for the word packs: a header and a note when
        // signed in, a note when not.
        let packs = pack_rows(app);
        let pack_room = 30.0 * packs.len() as f32 + if super::account::is_signed_in(app) { 64.0 } else { 26.0 };
        let list_height = (ui.available_height() - 110.0 - pack_room).max(160.0);
        egui::Frame::new()
            .fill(pal.raised)
            .stroke(egui::Stroke::new(1.0, alpha(pal.text, 0.08)))
            .corner_radius(CornerRadius::same(radius::MEDIUM))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(list_height);
                if visible.is_empty() {
                    ui.centered_and_justified(|ui| {
                        kit::soft(
                            ui,
                            if terms.is_empty() {
                                "No terms yet. Add some, import a list, or point FnSpeak at your projects in Context."
                            } else {
                                "No matches."
                            },
                        );
                    });
                    return;
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut remove = None;
                    let teams = if super::account::is_signed_in(app) { app.account.shared_teams() } else { vec![] };
                    let mut to_team = None;
                    for term in &visible {
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 5)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                // TeamGlossaryMenuItems: one of yours, into a team's glossary.
                                let label = ui.add(
                                    egui::Label::new(RichText::new(&term.text).font(fonts::body()).color(p().text)).sense(Sense::click()),
                                );
                                if !teams.is_empty() {
                                    label.context_menu(|ui| {
                                        for team in &teams {
                                            if ui.button(format!("Add to {}'s glossary", team.name)).clicked() {
                                                to_team = Some((term.text.clone(), team.clone()));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if kit::icon_button(ui, icon::REMOVE, &format!("Remove {}", term.text)).clicked() {
                                        remove = Some(term.text.clone());
                                    }
                                    let source = source_name(term.source);
                                    let color = source_color(source);
                                    let label = source_label(source);
                                    let galley_w = ui.fonts_mut(|f| {
                                        f.layout_no_wrap(label.clone(), egui::FontId::new(10.0, fonts::semibold()), color).size().x
                                    });
                                    let (rect, response) = ui.allocate_exact_size(Vec2::new(galley_w + 12.0, 16.0), Sense::hover());
                                    ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(color, 0.15));
                                    ui.painter().text(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        label,
                                        egui::FontId::new(10.0, fonts::semibold()),
                                        color,
                                    );
                                    if source == "learned" {
                                        response.on_hover_text("Picked up from a word you fixed after dictating");
                                    }
                                });
                            });
                        });
                    }
                    if let Some(term) = remove {
                        app.data.remove_term(&term);
                    }
                    if let Some((term, team)) = to_team {
                        super::account::add_term(app, term, team);
                    }
                });
            });

        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} terms", terms.len())).font(fonts::support()).color(pal.text_soft));
            if let Some((notice, error)) = app.pages.vocab_notice.clone().or_else(|| super::account::message(app)) {
                ui.label(RichText::new(notice).font(fonts::support()).color(if error { pal.warning } else { pal.text_soft }));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if kit::button_kind(ui, "Export…", Kind::Secondary, Size::Regular, !terms.is_empty()).clicked() {
                    if let Some(path) = data::save_file("Text", "*.txt", "fnspeak-vocabulary.txt") {
                        let mut list: Vec<String> = terms.iter().map(|t| t.text.clone()).collect();
                        list.sort_by_key(|t| t.to_lowercase());
                        app.pages.vocab_notice = Some(match std::fs::write(&path, list.join("\r\n") + "\r\n") {
                            Ok(()) => (format!("Exported {} terms.", list.len()), false),
                            Err(_) => ("Couldn't write the file.".into(), true),
                        });
                    }
                }
                if kit::button(ui, "Import…").clicked() {
                    if let Some(path) = data::choose_file("Text", "*.txt") {
                        app.pages.vocab_notice = Some(import_terms(app, &path, &terms));
                    }
                }
            });
        });

        // Word packs: shared lists of known names. Your own terms always win over them.
        word_packs(app, ui, &packs);
        ui.horizontal(|ui| {
            kit::switch(ui, &mut app.settings.learn_from_corrections, true);
            ui.label(RichText::new("Learn from my corrections").font(fonts::body()))
                .on_hover_text("When you fix a dictated word, FnSpeak reads back just that text, on this PC, and remembers the spelling.");
        });
    });
}

/// The word packs and their cells, read again every second (sync may
/// change them) or right after a change here.
fn pack_rows(app: &mut App) -> Vec<data::PackRow> {
    let stale = app.pages.word_packs.as_ref().is_none_or(|(at, _)| at.elapsed() > std::time::Duration::from_secs(1));
    if stale {
        app.pages.word_packs = Some((std::time::Instant::now(), data::word_packs(&app.settings)));
    }
    app.pages.word_packs.as_ref().map(|(_, rows)| rows.clone()).unwrap_or_default()
}

/// The platforms' names in the matrix's header, in `PLATFORMS` order.
const PLATFORM_NAMES: [&str; 3] = ["Mac", "iPhone", "Windows"];
/// Where a pack is used, for the cells' tooltips.
const PLATFORM_PLACES: [&str; 3] = ["your Mac", "your iPhone", "Windows"];
const PACK_COLUMN_WIDTH: f32 = 64.0;

/// The word packs, after VocabularyTab.swift's. Signed in: a checkbox per
/// pack and platform, this PC's column marked, a dash where a pack isn't
/// for that platform. Signed out only this PC's column counts, so it's a
/// switch per pack, as before choices synced.
fn word_packs(app: &mut App, ui: &mut egui::Ui, rows: &[data::PackRow]) {
    use crate::sync::word_packs::{self as choices, PLATFORM};
    use fnspeak_core::vocab::pack_choices::{Cell, PLATFORMS};
    let pal = p();
    let own = PLATFORMS.iter().position(|p| *p == PLATFORM).unwrap_or(2);
    let mut changed: Option<(String, &str, bool)> = None;
    let label = |ui: &mut egui::Ui, row: &data::PackRow| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Fix names from the {} list", row.title)).font(fonts::body())).on_hover_text(&row.summary);
            ui.label(RichText::new(format!("{} names", row.entries)).font(fonts::body()).color(pal.text_soft));
        });
    };

    if !super::account::is_signed_in(app) {
        let mine: Vec<&data::PackRow> = rows.iter().filter(|r| r.cells[own] != Cell::NotApplicable).collect();
        for row in &mine {
            ui.horizontal(|ui| {
                let mut on = row.cells[own].is_on();
                if kit::switch(ui, &mut on, true) {
                    changed = Some((row.id.clone(), PLATFORMS[own], on));
                }
                label(ui, row);
            });
        }
        if !mine.is_empty() {
            kit::note(ui, "Sign in to choose which packs your Mac, iPhone and PC each use.");
        }
    } else if !rows.is_empty() {
        let column = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.allocate_ui_with_layout(Vec2::new(PACK_COLUMN_WIDTH, 20.0), Layout::top_down(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                add(ui);
            });
        };
        egui::Grid::new("word-pack-matrix").num_columns(4).spacing([8.0, 6.0]).min_row_height(22.0).show(ui, |ui| {
            ui.label(RichText::new("Word packs").font(fonts::body()).color(pal.text_soft));
            for (i, name) in PLATFORM_NAMES.iter().enumerate() {
                column(ui, &mut |ui| {
                    ui.label(RichText::new(*name).font(fonts::support()).color(pal.text_soft));
                    if i == own {
                        ui.label(RichText::new("This PC").font(fonts::caption()).color(pal.accent));
                    }
                });
            }
            ui.end_row();
            for row in rows {
                label(ui, row);
                for (i, cell) in row.cells.iter().enumerate() {
                    column(ui, &mut |ui| match *cell {
                        Cell::NotApplicable => {
                            ui.label(RichText::new("–").font(fonts::body()).color(pal.text_faint))
                                .on_hover_text(format!("The {} list isn't for {}.", row.title, PLATFORM_NAMES[i]));
                        }
                        Cell::Default(on) | Cell::Chosen(on) => {
                            let mut on = on;
                            let place = if i == own { "this PC" } else { PLATFORM_PLACES[i] };
                            let default = match cell {
                                Cell::Default(true) => " (on unless you turn it off)",
                                Cell::Default(false) => " (off unless you turn it on)",
                                _ => "",
                            };
                            let tip = format!("Fix names from the {} list on {place}{default}", row.title);
                            if kit::checkbox(ui, &mut on, &tip) {
                                changed = Some((row.id.clone(), PLATFORMS[i], on));
                            }
                        }
                    });
                }
                ui.end_row();
            }
        });
        kit::note(ui, "Each column is for every device of that kind signed in to your account.");
    }

    if let Some((id, platform, on)) = changed {
        if let Err(e) = choices::set(&id, platform, on) {
            log::error!("Word packs: couldn't save the choice ({e})");
            app.pages.vocab_notice = Some(("Couldn't save the word pack choice.".into(), true));
        }
        app.pages.word_packs = None;
        crate::ipc::tell_tray(crate::ipc::WORD_PACKS_CHANGED, 0);
    }
}

/// One term per line. Blank lines and lines starting with # are skipped.
fn import_terms(app: &mut App, path: &std::path::Path, existing: &[fnspeak_core::vocab::Term]) -> (String, bool) {
    let Ok(text) = std::fs::read_to_string(path) else { return ("Couldn't read that file as text.".into(), true) };
    let known: std::collections::HashSet<String> = existing.iter().map(|t| t.text.to_lowercase()).collect();
    let mut fresh: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && l.chars().count() <= 80)
        .filter(|l| !known.contains(&l.to_lowercase()))
        .map(String::from)
        .collect();
    fresh.sort();
    fresh.dedup();
    if fresh.is_empty() {
        return ("Nothing new in that file.".into(), false);
    }
    app.data.add_terms(&fresh);
    (format!("Added {} terms.", fresh.len()), false)
}

// ---- Snippets ----

pub fn snippets(app: &mut App, ui: &mut egui::Ui) {
    let pal = p();
    if let Some(mut draft) = app.pages.snippet_draft.take() {
        let keep = snippet_editor(app, ui, &mut draft);
        if keep {
            app.pages.snippet_draft = Some(draft);
        }
        return;
    }
    let all = app.data.snippets();
    egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 16 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if !app.data.snippets_available() {
            kit::colored_note(ui, "Snippets are unavailable: their store wouldn't open.", pal.warning);
            return;
        }
        if all.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(70.0);
                kit::glyph(ui, icon::SNIPPET, 26.0, pal.text_faint);
                kit::medium(ui, "No snippets yet");
                kit::note(ui, "Save a phrase like “my calendar link” with the text it stands for.\nSay the phrase in a dictation and the text is typed.");
                ui.add_space(6.0);
                if kit::primary(ui, "New Snippet").clicked() {
                    app.pages.snippet_draft = Some(SnippetDraft { id: None, trigger: String::new(), text: String::new(), problem: None, team: None });
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {}", all.len(), if all.len() == 1 { "snippet" } else { "snippets" })).font(fonts::support()).color(pal.text_soft));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if kit::button(ui, "New Snippet").clicked() {
                    app.pages.snippet_draft = Some(SnippetDraft { id: None, trigger: String::new(), text: String::new(), problem: None, team: None });
                }
            });
        });
        let personal: Vec<_> = all.iter().filter(|s| s.source == fnspeak_core::snippets::SnippetSource::Personal).collect();
        let teams: Vec<_> = all.iter().filter(|s| s.source == fnspeak_core::snippets::SnippetSource::Team).collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XL;
            kit::section(ui, Some("Yours"), |rows| {
                if personal.is_empty() {
                    rows.row(|ui| kit::soft(ui, "None of your own yet."));
                }
                for snippet in &personal {
                    rows.row(|ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_max_width(ui.available_width() - 120.0);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                kit::medium(ui, &snippet.trigger);
                                let preview: String = snippet.text.replace('\n', " ").chars().take(120).collect();
                                kit::note(ui, &preview);
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if kit::button_kind(ui, "Delete", Kind::Destructive, Size::Small, true).clicked() {
                                    app.data.remove_snippet(&snippet.id);
                                }
                                // Post it to a team; your own copy stays.
                                let teams = app.account.shared_teams();
                                if super::account::is_signed_in(app) && !teams.is_empty() {
                                    let response = kit::button_kind(ui, "Share with", Kind::Secondary, Size::Small, true);
                                    let mut chosen = None;
                                    egui::Popup::menu(&response).show(|ui| {
                                        for team in &teams {
                                            if ui.button(&team.name).clicked() {
                                                chosen = Some(team.clone());
                                            }
                                        }
                                    });
                                    if let Some(team) = chosen {
                                        super::account::share_snippet(app, snippet.trigger.clone(), snippet.text.clone(), team);
                                    }
                                }
                                if kit::button_kind(ui, "Edit…", Kind::Secondary, Size::Small, true).clicked() {
                                    app.pages.snippet_draft = Some(SnippetDraft { id: Some(snippet.id.clone()), trigger: snippet.trigger.clone(), text: snippet.text.clone(), problem: None, team: None });
                                }
                            });
                        });
                    });
                }
            });
            if !teams.is_empty() {
                kit::section(ui, Some("From your teams"), |rows| {
                    for snippet in &teams {
                        let team_name = snippet.team_name.clone().unwrap_or_else(|| "team".into());
                        let confirming = app.pages.removing_team_snippet.as_deref() == Some(snippet.id.as_str());
                        rows.row(|ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_max_width(ui.available_width() - 220.0);
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    kit::medium(ui, &snippet.trigger);
                                    kit::note(ui, &format!("{} · {}", snippet.team_name.clone().unwrap_or_default(), snippet.text.chars().take(100).collect::<String>()));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !snippet.can_edit {
                                        kit::note(ui, "Only its author or a team admin can change this");
                                    } else if !confirming {
                                        if kit::button_kind(ui, &format!("Remove from {team_name}"), Kind::Destructive, Size::Small, true).clicked() {
                                            app.pages.removing_team_snippet = Some(snippet.id.clone());
                                        }
                                        if kit::button_kind(ui, "Edit…", Kind::Secondary, Size::Small, true).clicked() {
                                            app.pages.snippet_draft = Some(SnippetDraft { id: Some(snippet.id.clone()), trigger: snippet.trigger.clone(), text: snippet.text.clone(), problem: None, team: snippet.team_id.clone() });
                                        }
                                    }
                                });
                            });
                        });
                        if confirming {
                            rows.row(|ui| {
                                ui.horizontal_wrapped(|ui| {
                                    kit::medium(ui, &format!("Remove “{}” from {team_name}?", snippet.trigger));
                                    kit::note(ui, &format!("This removes it for everyone on {team_name}, and it can't be undone."));
                                    if kit::button_kind(ui, "Remove", Kind::Destructive, Size::Small, true).clicked() {
                                        app.pages.removing_team_snippet = None;
                                        if let Some(team_id) = snippet.team_id.clone() {
                                            super::account::remove_team_snippet(app, snippet.id.clone(), team_id, snippet.trigger.clone(), snippet.team_name.clone());
                                        }
                                    }
                                    if kit::button_kind(ui, "Cancel", Kind::Secondary, Size::Small, true).clicked() {
                                        app.pages.removing_team_snippet = None;
                                    }
                                });
                            });
                        }
                    }
                });
            }
            if let Some((message, error)) = super::account::message(app) {
                kit::colored_note(ui, &message, if error { pal.warning } else { pal.text_soft });
            }
        });
    });
}

/// Returns false when the editor closes.
fn snippet_editor(app: &mut App, ui: &mut egui::Ui, draft: &mut SnippetDraft) -> bool {
    let mut keep = true;
    kit::form(ui, |ui| {
        kit::section(ui, Some(if draft.id.is_some() { "Edit snippet" } else { "New snippet" }), |rows| {
            rows.labeled("Trigger", |ui| {
                kit::field(ui, &mut draft.trigger, "my calendar link", 300.0);
            });
            rows.row(|ui| {
                ui.label(RichText::new("Text").font(fonts::body()));
                egui::Frame::new()
                    .fill(p().raised)
                    .stroke(egui::Stroke::new(1.0, p().line))
                    .corner_radius(CornerRadius::same(radius::SMALL))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut draft.text)
                                .frame(egui::Frame::NONE)
                                .desired_rows(5)
                                .desired_width(f32::INFINITY),
                        );
                    });
            });
            // A team snippet's trigger is checked by the server.
            let live_problem = if draft.trigger.trim().is_empty() || draft.team.is_some() {
                None
            } else {
                app.data.snippet_problem(&draft.trigger, draft.id.as_deref())
            };
            if let Some(problem) = draft.problem.clone().or(live_problem) {
                rows.row(|ui| kit::colored_note(ui, &problem, p().warning));
            }
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    let ready = !draft.trigger.trim().is_empty() && !draft.text.trim().is_empty();
                    if kit::button_kind(ui, "Save", Kind::Primary, Size::Regular, ready).clicked() {
                        if let (Some(team), Some(id)) = (draft.team.clone(), draft.id.clone()) {
                            // Goes to the server; what it says shows under the list.
                            super::account::update_team_snippet(app, id, team, draft.trigger.trim().to_string(), draft.text.clone());
                            keep = false;
                            return;
                        }
                        match app.data.save_snippet(draft.id.as_deref(), draft.trigger.trim(), &draft.text) {
                            None => keep = false,
                            Some(problem) => draft.problem = Some(problem),
                        }
                    }
                    if kit::button(ui, "Cancel").clicked() {
                        keep = false;
                    }
                });
            });
        });
    });
    keep
}

// ---- Style ----

pub fn style(app: &mut App, ui: &mut egui::Ui) {
    if app.running_apps.is_empty() {
        app.running_apps = data::running_apps();
    }
    kit::form(ui, |ui| {
        if app.settings.mode != "local" && app.settings.mode != "cloud" {
            kit::section(ui, None, |rows| {
                rows.row(|ui| {
                    ui.horizontal(|ui| {
                        kit::glyph(ui, icon::INFO, 13.0, p().text_soft);
                        ui.label(
                            RichText::new(format!(
                                "Style needs a cleanup model. Yours is set to {}.",
                                crate::config::mode_label(&app.settings.mode)
                            ))
                            .font(fonts::body())
                            .color(p().text_soft),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button(ui, "Cleanup…").clicked() {
                                app.go(Tab::Cleanup);
                            }
                        });
                    });
                });
            });
        }
        let full: Vec<(String, String)> = WRITING_STYLES.iter().map(|(k, l, d)| (k.to_string(), format!("{l} — {d}"))).collect();
        let short: Vec<(String, String)> = WRITING_STYLES.iter().map(|(k, l, _)| (k.to_string(), l.to_string())).collect();
        kit::section(ui, Some("By kind of app"), |rows| {
            for category in AppCategory::ALL {
                let mut value = app.settings.category_style(category);
                if rows.picker(category.label(), &mut value, &full, 340.0) {
                    app.settings.category_styles.insert(category.key().into(), value);
                }
            }
            rows.note("Apps outside these lists get a style picked from the app and the page you're on.");
        });
        kit::section(ui, Some("For one app"), |rows| {
            if app.settings.style_overrides.is_empty() {
                rows.row(|ui| kit::soft(ui, "Apps without an override use their kind's style."));
            }
            let mut remove = None;
            let keys: Vec<String> = app.settings.style_overrides.keys().cloned().collect();
            for exe in keys {
                let label = data::app_label(&exe, &app.running_apps);
                let mut value = app.settings.style_overrides.get(&exe).cloned().unwrap_or_default();
                rows.labeled(&label, |ui| {
                    if kit::icon_button(ui, icon::REMOVE, "Remove").clicked() {
                        remove = Some(exe.clone());
                    }
                    if kit::picker(ui, ("style", &exe), &mut value, &short, 110.0) {
                        app.settings.style_overrides.insert(exe.clone(), value.clone());
                    }
                });
            }
            if let Some(exe) = remove {
                app.settings.style_overrides.remove(&exe);
            }
            rows.row(|ui| {
                if let Some(exe) = add_app_menu(ui, "style-add", &app.running_apps, |e| app.settings.style_overrides.contains_key(e)) {
                    let style = AppCategory::of(&exe).map(|c| c.default_style()).unwrap_or("prose");
                    app.settings.style_overrides.insert(exe, style.into());
                }
            });
        });
    });
}

/// "Add app…": a menu of the apps with a window open now.
pub fn add_app_menu(ui: &mut egui::Ui, id: &str, running: &[(String, String)], excluded: impl Fn(&str) -> bool) -> Option<String> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt(id).selected_text("Add app…").width(200.0).show_ui(ui, |ui| {
        let mut any = false;
        for (exe, name) in running {
            if excluded(exe) {
                continue;
            }
            any = true;
            if ui.selectable_label(false, format!("{name}  ({exe})")).clicked() {
                chosen = Some(exe.clone());
            }
        }
        if !any {
            ui.label("Open the app first, then add it here.");
        }
    });
    chosen
}
