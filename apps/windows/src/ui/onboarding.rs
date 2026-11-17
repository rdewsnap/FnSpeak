// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! First run, after Onboarding.swift: the microphone, the cleanup mode
//! picked from the hardware check, the model downloads, a try-it box, then
//! the hotkey.

use super::kit::{self, Kind, Size};
use super::pages::model_download_row;
use super::theme::{fonts, icon, p, space};
use super::{data, App};
use crate::download::Item;
use eframe::egui::{self, Align, Layout, RichText};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Permissions,
    Cleanup,
    Models,
    TryIt,
    Hotkey,
}

const STEPS: [Step; 5] = [Step::Permissions, Step::Cleanup, Step::Models, Step::TryIt, Step::Hotkey];

impl Step {
    fn title(self) -> &'static str {
        match self {
            Step::Permissions => "Welcome to FnSpeak",
            Step::Cleanup => "How should it clean up?",
            Step::Models => "Get the models",
            Step::TryIt => "Try it",
            Step::Hotkey => "Pick your hotkey",
        }
    }
}

pub struct Onboarding {
    step: Step,
    choice: Option<String>,
    /// Meetings need models that dictation doesn't, so they're only fetched
    /// for someone who says they'll record meetings.
    records_meetings: bool,
    shown_models: Vec<Item>,
    practice: String,
}

impl Onboarding {
    pub fn new() -> Onboarding {
        Onboarding { step: Step::Permissions, choice: None, records_meetings: false, shown_models: Vec::new(), practice: String::new() }
    }
}

fn needed(choice: &str, records_meetings: bool) -> Vec<Item> {
    let mut items = Vec::new();
    if !Item::Parakeet.is_present() {
        items.push(Item::Parakeet);
    }
    if choice == "local" && !Item::Cleanup.is_present() {
        items.push(Item::Cleanup);
    }
    // The Mac bundles llama-server; here it's a small download of its own.
    if choice == "local" && !Item::LlamaServer.is_present() {
        items.push(Item::LlamaServer);
    }
    if records_meetings {
        if !Item::Speakers.is_present() {
            items.push(Item::Speakers);
        }
        // The cleanup download is a general model and writes summaries
        // itself. Only a PC that already has a cleanup-only model needs a
        // second one for them.
        let lacks_summary_model = crate::paths::cleanup_model("")
            .is_some_and(|m| crate::paths::is_fine_tune(&m) && crate::paths::summary_model(Some(&m)).is_none());
        if choice == "local" && lacks_summary_model {
            items.push(Item::General);
        }
    }
    items
}

fn note_for(item: Item) -> &'static str {
    match item {
        Item::Parakeet | Item::Whisper => "Turns your voice into text.",
        Item::Cleanup => "Tidies what you said.",
        Item::LlamaServer => "Runs the cleanup model on this PC.",
        Item::Speakers => "Tells the people on a call apart.",
        Item::General => "Writes meeting summaries.",
    }
}

/// Returns true when onboarding is finished.
pub fn show(app: &mut App, flow: &mut Onboarding, ui: &mut egui::Ui) -> bool {
    let pal = p();
    if flow.choice.is_none() {
        // Start from the hardware check's pick, as the Mac does. Cloud says
        // below that it needs a key and uses the filter until then.
        let hw = app.hardware.get_or_insert_with(data::hardware);
        flow.choice = Some(hw.recommended.clone());
    }
    let mut finished = false;
    egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.page).inner_margin(egui::Margin::same(24))).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 16.0;
        ui.label(RichText::new(flow.step.title()).font(fonts::title()));
        let body_height = ui.available_height() - 50.0;
        ui.allocate_ui(egui::vec2(ui.available_width(), body_height), |ui| {
            ui.set_min_height(body_height);
            ui.spacing_mut().item_spacing.y = 12.0;
            match flow.step {
                Step::Permissions => {
                    kit::body(ui, "Hold a key, talk, let go. FnSpeak types what you meant, spelled the way your projects and contacts spell it.");
                    kit::section(ui, Some("One thing Windows has to allow"), |rows| {
                        let allowed = data::microphone_allowed();
                        rows.row(|ui| {
                            ui.horizontal(|ui| {
                                kit::glyph(ui, icon::MIC, 14.0, if allowed { pal.good } else { pal.critical });
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    kit::medium(ui, "Microphone");
                                    kit::note(ui, "To hear you while you hold the hotkey. Audio never leaves this PC.");
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if allowed {
                                        kit::tag(ui, "Allowed", kit::TagKind::Good);
                                    } else if kit::button_kind(ui, "Open Settings", Kind::Secondary, Size::Small, true).clicked() {
                                        data::open_url("ms-settings:privacy-microphone");
                                    }
                                });
                            });
                        });
                    });
                    kit::note(ui, "This updates as soon as you allow it. Windows doesn't ask about the keyboard or pasting.");
                }
                Step::Cleanup => {
                    let memory = app.hardware.as_ref().map(|h| h.memory_gb).unwrap_or(0.0);
                    kit::soft(ui, &format!("This PC has {memory:.0} GB of memory."));
                    let choice = flow.choice.get_or_insert_with(|| "filterOnly".into());
                    for (value, label) in [
                        ("local", "Local model — everything stays on this PC"),
                        ("cloud", "Cloud — better on slower PCs; only text is sent, never audio"),
                        ("filterOnly", "Filter only — instant, removes ums and stutters"),
                    ] {
                        if ui.radio(choice == value, RichText::new(label).font(fonts::body())).clicked() {
                            *choice = value.into();
                            flow.shown_models.clear();
                        }
                    }
                    if choice == "cloud" {
                        kit::note(ui, "Add an API key in Settings → Cleanup to turn this on. Until then FnSpeak uses Filter only.");
                    }
                    kit::note(ui, "You can change this any time in Settings.");
                    ui.separator();
                    ui.horizontal(|ui| {
                        if kit::switch(ui, &mut flow.records_meetings, true) {
                            flow.shown_models.clear();
                        }
                        kit::body(ui, "I'll record meetings with FnSpeak too");
                    });
                    kit::note(ui, "Adds what meetings need to the downloads: a small model that tells the people on a call apart, and one that can write summaries if this PC doesn't have one. Leave it off and you can still get them later in Settings → Meetings.");
                }
                Step::Models => {
                    if flow.shown_models.is_empty() {
                        flow.shown_models = needed(flow.choice.as_deref().unwrap_or(""), flow.records_meetings);
                    }
                    kit::body(ui, "FnSpeak runs its models on this PC, so they're downloaded once, now. Your voice never leaves the machine.");
                    let items = flow.shown_models.clone();
                    // One click for the lot, when there's more than one to
                    // fetch and none has been started or has failed.
                    let waiting: Vec<Item> = items.iter().copied().filter(|i| !i.is_present() && matches!(app.download_state(*i), crate::download::State::Idle | crate::download::State::Done)).collect();
                    if waiting.len() > 1 && waiting.len() == items.iter().filter(|i| !i.is_present()).count() && kit::button(ui, "Download All").clicked() {
                        for item in waiting {
                            app.download(item);
                        }
                    }
                    kit::card(ui, 12.0, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        for item in items.iter().copied() {
                            model_download_row(app, ui, item, note_for(item));
                        }
                    });
                    if (items.contains(&Item::Cleanup) && !Item::Cleanup.is_present()) || (items.contains(&Item::LlamaServer) && !Item::LlamaServer.is_present()) {
                        kit::note(ui, "The cleanup model can finish in the background. Until it lands, FnSpeak uses the instant filter.");
                    }
                }
                Step::TryIt => {
                    let verb = if app.settings.trigger_style == "toggle" { "press" } else { "hold" };
                    kit::body(ui, &format!("Click the box, then {verb} {} and say a sentence.", app.settings.hotkey().display_name()));
                    egui::Frame::new()
                        .fill(pal.raised)
                        .stroke(egui::Stroke::new(1.0, pal.line))
                        .corner_radius(egui::CornerRadius::same(super::theme::radius::SMALL))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.add(egui::TextEdit::multiline(&mut flow.practice).hint_text("Your words appear here").frame(egui::Frame::NONE).desired_rows(4).desired_width(f32::INFINITY));
                        });
                    let (glyph, text, color) = match app.engine_state() {
                        "loading" => (icon::HISTORY, "Loading the speech model…".to_string(), pal.text_soft),
                        "failed" => (icon::WARNING, app.status.as_ref().map(|s| s.message.clone()).unwrap_or_default(), pal.warning),
                        "stopped" => (icon::WARNING, "FnSpeak's tray app isn't running, so the hotkey won't work yet.".into(), pal.warning),
                        _ if !flow.practice.is_empty() => (icon::CHECK_CIRCLE, "That's it. This is what dictating feels like everywhere.".into(), pal.good),
                        _ => (icon::MIC, "Ready when you are.".into(), pal.text_soft),
                    };
                    ui.horizontal(|ui| {
                        kit::glyph(ui, glyph, 13.0, color);
                        kit::colored_note(ui, &text, color);
                    });
                }
                Step::Hotkey => {
                    kit::section(ui, None, |rows| super::settings::hotkey_section(app, rows));
                }
            }
        });

        // Footer
        ui.horizontal(|ui| {
            let index = STEPS.iter().position(|s| *s == flow.step).unwrap_or(0);
            if index > 0 && kit::button(ui, "Back").clicked() {
                move_by(flow, -1);
            }
            let width = ui.available_width();
            ui.add_space(width / 2.0 - 40.0);
            for s in STEPS {
                kit::dot(ui, if s == flow.step { pal.accent } else { super::theme::alpha(pal.text_soft, 0.3) }, 6.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                if flow.step == Step::Hotkey {
                    if kit::primary(ui, "Start dictating").clicked() {
                        app.settings.mode = flow.choice.clone().unwrap_or_else(|| "filterOnly".into());
                        app.settings.onboarded = true;
                        finished = true;
                    }
                } else {
                    let blocked = (flow.step == Step::Permissions && !data::microphone_allowed()) || (flow.step == Step::Models && !(Item::Parakeet.is_present() || Item::Whisper.is_present()));
                    if kit::button_kind(ui, "Continue", Kind::Primary, Size::Regular, !blocked).clicked() {
                        if flow.step == Step::Cleanup {
                            // The try-it step needs the chosen mode running.
                            app.settings.mode = flow.choice.clone().unwrap_or_else(|| "filterOnly".into());
                        }
                        move_by(flow, 1);
                    }
                    if flow.step == Step::TryIt && flow.practice.is_empty() && kit::button(ui, "Skip").clicked() {
                        move_by(flow, 1);
                    }
                }
            });
        });
    });
    finished
}

fn move_by(flow: &mut Onboarding, delta: i32) {
    let index = STEPS.iter().position(|s| *s == flow.step).unwrap_or(0) as i32;
    let Some(mut next) = STEPS.get((index + delta).max(0) as usize).copied() else { return };
    // Nothing to download: skip that step in either direction.
    if next == Step::Models
        && flow.shown_models.is_empty()
        && needed(flow.choice.as_deref().unwrap_or(""), flow.records_meetings).is_empty()
    {
        let Some(beyond) = STEPS.get((index + delta * 2).max(0) as usize).copied() else { return };
        next = beyond;
    }
    flow.step = next;
}
