// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The settings window's tabs, in the Mac's order with its labels, copy and
//! defaults (apps/mac/Sources/FnSpeak/Settings). Rows for features Windows
//! doesn't have yet stay in their place, dimmed, saying so.

use super::kit::{self, Kind, Size, TagKind};
use super::pages::{add_app_menu, model_download_row};
use super::theme::{alpha, fonts, icon, p, space};
use super::{data, App, RecorderFor, Tab};
use crate::config::{self, Hotkey, HOTKEY_PRESETS, NO_SOUND, SOUNDS};
use crate::download::Item;
use crate::mcp_setup::{Client as McpClient, Folders as McpFolders};
use crate::{audio, autostart, ipc, logging, paths, secret, sounds};
use eframe::egui::{self, Align, CornerRadius, Layout, RichText};

#[derive(Default)]
pub struct State {
    pub inputs: Option<Vec<audio::Input>>,
    pub api_key: Option<String>,
    pub cloud_notice: Option<(String, bool)>,
    pub testing: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub login: Option<bool>,
    pub login_error: Option<String>,
    pub notice: Option<String>,
    pub confirm_clear_history: bool,
    pub confirm_delete_vocabulary: bool,
    pub mcp_client: String,
    pub mcp_notice: Option<String>,
    pub copied: Option<std::time::Instant>,
    pub notes_shortcut_error: Option<String>,
    pub notes_export_status: Option<String>,
    /// The webhook secret as typed, and as saved.
    pub webhook_secret: Option<String>,
    pub webhook_saved_secret: String,
    pub webhook_testing: Option<std::sync::mpsc::Receiver<Result<u16, String>>>,
    pub webhook_result: Option<(bool, String)>,
    /// The iPhone tab's pairing code: when it was read, for which port.
    pub phone_pairing: Option<(std::time::Instant, Option<u16>, Option<String>)>,
    pub phone_copied: Option<std::time::Instant>,
    pub confirm_phone_reset: bool,
    /// The calendar card whose Connect was pressed, the address being
    /// pasted into it, and what was wrong with the last one.
    pub calendar_adding: Option<&'static str>,
    pub calendar_url: String,
    pub calendar_error: Option<String>,
}

pub fn tab(app: &mut App, ui: &mut egui::Ui, tab: Tab) {
    match tab {
        Tab::General => general(app, ui),
        Tab::Dictation => dictation(app, ui),
        Tab::Cleanup => cleanup(app, ui),
        Tab::Context => context(app, ui),
        Tab::Notes => notes(app, ui),
        Tab::Meetings => meetings(app, ui),
        Tab::Integrations => connectors(app, ui),
        Tab::Mcp => mcp(app, ui),
        Tab::Phone => phone(app, ui),
        Tab::Account => super::account::tab(app, ui),
        Tab::Privacy => privacy(app, ui),
        Tab::Advanced => advanced(app, ui),
        Tab::About => about(ui),
        _ => {}
    }
}

fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
    kit::options(list)
}

// ---- General ----

fn general(app: &mut App, ui: &mut egui::Ui) {
    let login = *app.tabs.login.get_or_insert_with(autostart::is_enabled);
    kit::form(ui, |ui| {
        if let Some(status) = &app.status {
            if status.engine == "failed" {
                let message = status.message.clone();
                kit::section(ui, Some("Status"), |rows| rows.row(|ui| kit::colored_note(ui, &message, p().critical)));
            }
        }
        kit::section(ui, Some("Startup"), |rows| {
            let mut on = login;
            if rows.toggle("Open FnSpeak at login", &mut on) {
                match autostart::set(on) {
                    Ok(()) => app.tabs.login_error = None,
                    Err(e) => app.tabs.login_error = Some(e),
                }
                app.tabs.login = Some(autostart::is_enabled());
            }
            if let Some(error) = app.tabs.login_error.clone() {
                rows.row(|ui| kit::colored_note(ui, &error, p().warning));
            }
        });
        kit::section(ui, Some("Appearance"), |rows| {
            let mut tray = app.settings.show_in_menu_bar;
            if rows.toggle("Show in the notification area", &mut tray) {
                app.settings.show_in_menu_bar = tray;
            }
            rows.unavailable("Show in the taskbar");
            rows.note("With the icon hidden, open FnSpeak from the Start menu to get back to it.");
        });
        kit::section(ui, Some("Overlay"), |rows| {
            let positions = opts(&[
                ("bottom", "Bottom center"),
                ("top", "Top center"),
                ("left", "Left side"),
                ("right", "Right side"),
                ("cursor", "Near the pointer"),
                ("hidden", "Hidden"),
            ]);
            rows.picker("Position", &mut app.settings.overlay_position, &positions, 170.0);
            rows.picker(
                "Size",
                &mut app.settings.overlay_size,
                &opts(&[("small", "Small"), ("medium", "Medium"), ("large", "Large")]),
                170.0,
            );
            let hidden = app.settings.overlay_position == "hidden";
            let mut idle = app.settings.show_pill_when_idle;
            if rows.toggle_enabled("Show pill when idle", &mut idle, !hidden) {
                app.settings.show_pill_when_idle = idle;
            }
            if hidden {
                rows.note("Errors and notes still appear so a failed dictation is never silent.");
            } else if app.settings.show_pill_when_idle {
                rows.note("A small pill stays on screen. Point at it for a menu to dictate, jot a note or record a meeting.");
            }
        });
        kit::section(ui, Some("Feedback"), |rows| {
            rows.toggle("Play a sound when dictation starts and stops", &mut app.settings.sounds_enabled);
            if app.settings.sounds_enabled {
                let mut choices: Vec<(String, String)> = SOUNDS.iter().map(|s| (s.to_string(), s.to_string())).collect();
                choices.push((NO_SOUND.into(), NO_SOUND.into()));
                let volume = app.settings.sound_volume;
                if rows.picker("When it starts", &mut app.settings.start_sound, &choices, 170.0) {
                    sounds::play(&app.settings.start_sound, volume);
                }
                if rows.picker("When it stops", &mut app.settings.stop_sound, &choices, 170.0) {
                    sounds::play(&app.settings.stop_sound, volume);
                }
                rows.labeled("Volume", |ui| {
                    let mut v = app.settings.sound_volume as f32;
                    let response = ui.add_sized([180.0, 20.0], egui::Slider::new(&mut v, 0.05..=1.0).show_value(false));
                    app.settings.sound_volume = v as f64;
                    if response.drag_stopped() || (response.changed() && !response.dragged()) {
                        sounds::play(&app.settings.start_sound, v as f64);
                    }
                });
            }
        });
        kit::section(ui, Some("Updates"), |rows| {
            rows.value("Version", env!("CARGO_PKG_VERSION"));
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if kit::button(ui, "Check for Updates").clicked() {
                        data::open_url(super::RELEASES_URL);
                    }
                });
            });
            rows.note("FnSpeak only checks when you ask. This opens the releases page on GitHub.");
        });
    });
}

// ---- Dictation ----

/// The hotkey picker, shared by the Dictation tab and onboarding.
pub fn hotkey_section(app: &mut App, rows: &mut kit::Rows) {
    let presets: Vec<(String, String)> = HOTKEY_PRESETS.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect();
    if rows.picker("Dictate with", &mut app.settings.hotkey_preset, &presets, 230.0) {
        app.stop_recorder();
    }
    if app.settings.hotkey_preset == "custom" {
        let recording = app.recorder.as_ref().is_some_and(|r| r.target == RecorderFor::Dictation);
        let label = if recording { "Press a shortcut…".to_string() } else { app.settings.custom_hotkey().display_name() };
        let mut toggle = false;
        rows.labeled("Shortcut", |ui| {
            ui.vertical(|ui| {
                if kit::button(ui, &label).clicked() {
                    toggle = true;
                }
            });
        });
        if let Some(error) = app.recorder.as_ref().filter(|r| r.target == RecorderFor::Dictation).and_then(|r| r.error.clone()) {
            rows.row(|ui| kit::colored_note(ui, &error, p().warning));
        }
        if toggle {
            if recording {
                app.stop_recorder();
            } else {
                app.start_recorder(RecorderFor::Dictation);
            }
        }
    }
    let key = app.settings.hotkey();
    let holds_back = key.is_modifier_only() || key.modifiers != 0 || !Hotkey::is_modifier_key(key.vk);
    if holds_back {
        let name = key.display_name();
        let mut keep = app.settings.keep_hotkey;
        if rows.toggle(&format!("Keep {name} for dictation"), &mut keep) {
            app.settings.keep_hotkey = keep;
        }
        if app.settings.keep_hotkey {
            let what = match key.vk {
                config::vk::RMENU | config::vk::LMENU => "a tap of it won't open a menu bar or type an AltGr character",
                config::vk::LWIN | config::vk::RWIN => "a tap of it won't open Start",
                config::vk::CAPITAL => "a tap of it won't switch Caps Lock",
                _ => "pressing it on its own won't reach the app you're in",
            };
            rows.note(&format!("While FnSpeak is running, {what}. Used with another key, it still works as usual. Quit FnSpeak and {name} goes back to what it did."));
        } else if key.is_modifier_only() {
            rows.note(&format!(
                "Other apps see {name} too. A tap of Alt can move focus to an app's menu bar, which then takes what you dictate."
            ));
        }
    }
    rows.picker(
        "Behavior",
        &mut app.settings.trigger_style,
        &opts(&[("hold", "Hold to talk"), ("toggle", "Press to start, press to stop"), ("both", "Both")]),
        230.0,
    );
    let name = key.display_name();
    let help = match app.settings.trigger_style.as_str() {
        "hold" => format!("Hold {name} while you talk and let go to finish."),
        "toggle" => format!("Press {name} to start and press it again to finish."),
        _ => format!("Hold {name} to talk. Double-tap it for hands-free, then press it again to finish."),
    };
    rows.note(&help);
}

fn dictation(app: &mut App, ui: &mut egui::Ui) {
    if app.tabs.inputs.is_none() {
        app.tabs.inputs = Some(audio::inputs());
    }
    let level = app.meter_level();
    kit::form(ui, |ui| {
        kit::section(ui, Some("Hotkey"), |rows| hotkey_section(app, rows));
        kit::section(ui, Some("While recording"), |rows| {
            rows.toggle("Press Esc to cancel", &mut app.settings.escape_cancels);
            rows.toggle("Stop after a pause in speech", &mut app.settings.auto_stop_enabled);
            if app.settings.auto_stop_enabled {
                rows.labeled("Silence before stopping", |ui| {
                    ui.label(RichText::new(format!("{:.1} s", app.settings.auto_stop_seconds)).font(fonts::body()));
                    let mut v = app.settings.auto_stop_seconds as f32;
                    ui.add_sized([160.0, 20.0], egui::Slider::new(&mut v, 1.0..=10.0).step_by(0.5).show_value(false));
                    app.settings.auto_stop_seconds = v as f64;
                });
            }
            rows.note("Ctrl+Alt+Z right after a dictation swaps it for exactly what you said.");
        });
        kit::section(ui, Some("Spoken commands"), |rows| {
            rows.note("End a dictation with “scratch that” to drop the last sentence, or “new line” / “new paragraph” to add a break after the text. Pause before a command; in the middle of a sentence the words are typed as usual.");
            rows.toggle("Press Enter when a dictation ends with “send it”", &mut app.settings.allow_send_command);
            rows.note("“Send it” or “send that” after a pause inserts the text, then presses Enter. In chat apps that sends the message right away, so it's off unless you want it.");
        });
        kit::section(ui, Some("Microphone"), |rows| {
            let inputs = app.tabs.inputs.clone().unwrap_or_default();
            let mut choices = vec![(String::new(), "System default".to_string())];
            choices.extend(inputs.iter().map(|i| (i.id.clone(), i.name.clone())));
            let saved = app.settings.microphone_id.clone();
            if !saved.is_empty() && !inputs.iter().any(|i| i.id == saved) {
                choices.push((saved, "Disconnected microphone".into()));
            }
            rows.picker("Input", &mut app.settings.microphone_id, &choices, 260.0);
            rows.note("System default follows whatever Windows is using, such as a headset when it's connected. Bluetooth headphones drop to call quality while their microphone is on. Pick this PC's microphone to keep them playing normally.");
            if data::microphone_allowed() {
                rows.labeled("Level", |ui| kit::level_meter(ui, level));
            } else {
                rows.row(|ui| {
                    ui.horizontal(|ui| {
                        kit::soft(ui, "Microphone access is off.");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button(ui, "Open Settings").clicked() {
                                data::open_url("ms-settings:privacy-microphone");
                            }
                        });
                    });
                });
            }
        });
    });
}

// ---- Cleanup ----

fn cleanup(app: &mut App, ui: &mut egui::Ui) {
    if app.hardware.is_none() {
        app.hardware = Some(data::hardware());
    }
    if app.tabs.api_key.is_none() {
        app.tabs.api_key = Some(secret::read(&app.settings.cloud_provider).unwrap_or_default());
    }
    if let Some(rx) = &app.tabs.testing {
        if let Ok(result) = rx.try_recv() {
            app.tabs.cloud_notice = Some(match result {
                Ok(m) => (m, true),
                Err(m) => (m, false),
            });
            app.tabs.testing = None;
        }
    }
    kit::form(ui, |ui| {
        kit::section(ui, Some("Mode"), |rows| {
            if rows.picker(
                "Cleanup",
                &mut app.settings.mode,
                &opts(&[("local", "Local model"), ("cloud", "Cloud"), ("filterOnly", "Filter only"), ("raw", "Raw")]),
                200.0,
            ) {
                app.tabs.cloud_notice = None;
            }
            let explanation = match app.settings.mode.as_str() {
                "local" => "A small language model on this PC fixes fillers, repeats and self-corrections. Nothing leaves your PC. It adds a moment of delay and needs a few GB of memory.",
                "cloud" => "The transcript text is sent to the provider below for cleanup. Your voice is never sent. Fast on any PC, but needs a network and an API key.",
                "filterOnly" => "Fixed rules remove ums, stutters and repeated words. Instant and fully offline, but it doesn't rewrite or follow corrections like \"no, I meant\".",
                _ => "Inserts exactly what the speech engine heard, with no cleanup at all.",
            };
            rows.note(explanation);
            if let Some(hw) = &app.hardware {
                let gpu = hw.gpu_gb.map(|g| format!(", {g:.0} GB graphics memory")).unwrap_or_default();
                rows.note(&format!("Recommended for this PC: {} ({:.0} GB memory{gpu}).", label(&hw.recommended), hw.memory_gb));
            }
        });
        if app.settings.mode == "local" {
            kit::section(ui, Some("Local model"), |rows| {
                let models = paths::cleanup_model_candidates();
                let name = |p: &std::path::PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if models.is_empty() {
                    rows.row(|ui| model_download_row(app, ui, Item::Cleanup, "Runs on this PC."));
                } else if models.len() > 1 {
                    let auto = paths::automatic_cleanup_model().map(|p| name(&p)).unwrap_or_else(|| "none found".into());
                    let mut choices = vec![(String::new(), format!("Automatic ({auto})"))];
                    choices.extend(models.iter().map(|m| (name(m), name(m))));
                    rows.picker("Model", &mut app.settings.cleanup_model, &choices, 260.0);
                } else {
                    rows.value("Model", &name(&models[0]));
                }
                match paths::llama_server(&app.settings.llama_server_path) {
                    None => {
                        rows.row(|ui| model_download_row(app, ui, Item::LlamaServer, "Runs the cleanup model on this PC."));
                    }
                    Some(server) => {
                        let chosen = !app.settings.llama_server_path.is_empty();
                        rows.labeled("llama-server", |ui| {
                            // Choosing your own build is the advanced override;
                            // the downloaded one is what most people run.
                            if chosen {
                                if kit::button_kind(ui, "Use Automatic", Kind::Secondary, Size::Small, true).clicked() {
                                    app.settings.llama_server_path.clear();
                                }
                            } else if kit::button_kind(ui, "Choose…", Kind::Secondary, Size::Small, true).clicked() {
                                if let Some(path) = data::choose_file("llama-server", "llama-server.exe;*.exe") {
                                    app.settings.llama_server_path = path.display().to_string();
                                }
                            }
                            // A deep path would push the row off the page: keep its
                            // start and end, with the whole thing on hover.
                            let full = paths::tilde(&server);
                            let chars: Vec<char> = full.chars().collect();
                            let shown = if chars.len() > 60 {
                                format!(
                                    "{}…{}",
                                    chars[..20].iter().collect::<String>(),
                                    chars[chars.len() - 39..].iter().collect::<String>()
                                )
                            } else {
                                full.clone()
                            };
                            ui.label(RichText::new(shown).font(fonts::body()).color(p().text_soft)).on_hover_text(full);
                        });
                    }
                }
                rows.note("Local cleanup runs llama.cpp's llama-server on your graphics card, or the CPU if there isn't one. To use your own build (CUDA, say), choose its llama-server.exe. Any GGUF in the models folder can be the model.");
            });
        }
        if app.settings.mode == "cloud" {
            cloud_section(app, ui);
        }
        kit::section(ui, Some("Writing style"), |rows| {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    kit::soft(ui, "How it writes in chat, email and code is set in Style.");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, "Open Style").clicked() {
                            app.go(Tab::Style);
                        }
                    });
                });
            });
        });
        let kept: Vec<String> =
            app.data.terms().into_iter().filter(|t| t.source == fnspeak_core::vocab::Source::User).map(|t| t.text).collect();
        kit::section(ui, Some("Words that always pass through"), |rows| {
            if kept.is_empty() {
                rows.row(|ui| kit::soft(ui, "Words you add by hand in Vocabulary are spelled exactly as written."));
            } else {
                rows.row(|ui| kit::body(ui, &kept.join(", ")));
            }
            rows.row(|ui| {
                if kit::button(ui, "Edit in Vocabulary").clicked() {
                    app.go(Tab::Vocabulary);
                }
            });
        });
        if let Some(warning) = app.status.as_ref().and_then(|s| s.cleanup_warning.clone()) {
            kit::section(ui, None, |rows| rows.row(|ui| kit::colored_note(ui, &warning, p().warning)));
        }
    });
}

fn label(mode: &str) -> &'static str {
    match mode {
        "local" => "Local model",
        "cloud" => "Cloud",
        "raw" => "Raw",
        _ => "Filter only",
    }
}

fn cloud_section(app: &mut App, ui: &mut egui::Ui) {
    kit::section(ui, Some("Cloud"), |rows| {
        // FnSpeak Cloud (or your server) is offered once signed in, as on the Mac.
        let signed_in = super::account::is_signed_in(app);
        let fnspeak = crate::account::text::provider_label(&app.settings.server_url);
        let mut providers = opts(&[("anthropic", "Anthropic (Claude)"), ("groq", "Groq"), ("custom", "Other OpenAI-compatible")]);
        if signed_in || app.settings.cloud_provider == "fnspeak" {
            providers.push(("fnspeak".into(), fnspeak));
        }
        if rows.picker("Provider", &mut app.settings.cloud_provider, &providers, 230.0) {
            app.settings.apply_provider_defaults();
            app.tabs.api_key = Some(secret::read(&app.settings.cloud_provider).unwrap_or_default());
            app.tabs.cloud_notice = None;
        }
        if app.settings.cloud_provider == "custom" {
            rows.labeled("Endpoint", |ui| {
                kit::field(ui, &mut app.settings.custom_base_url, "http://localhost:11434/v1", 300.0);
            });
            rows.note("Any server that speaks the OpenAI chat completions API, such as Ollama or LM Studio. The key is optional.");
        }
        let on_fnspeak = app.settings.cloud_provider == "fnspeak";
        let mut key = app.tabs.api_key.clone().unwrap_or_default();
        if on_fnspeak {
            // FnSpeakCleanupNote.swift: the account's token is the key.
            if signed_in {
                rows.value(
                    "Account",
                    &if app.settings.account_email.is_empty() { "Signed in".to_string() } else { app.settings.account_email.clone() },
                );
                let place = if crate::account::text::uses_cloud(&app.settings.server_url) {
                    "FnSpeak Cloud".to_string()
                } else {
                    app.settings.server_url.clone()
                };
                rows.note(&format!("Cleanup and meeting summaries run on {place}, which picks the model. Only text is sent. If the server can't be reached, dictations fall back to the filter on this PC."));
            } else {
                rows.row(|ui| {
                    ui.horizontal(|ui| {
                        kit::colored_note(ui, "Sign in to use your FnSpeak account for cleanup.", p().warning);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button(ui, "Open Account").clicked() {
                                app.go(Tab::Account);
                            }
                        });
                    });
                });
            }
        } else {
            rows.labeled("API key", |ui| {
                kit::secret_field(ui, &mut key, "", 300.0);
            });
            app.tabs.api_key = Some(key.clone());
            rows.labeled("Model for corrections", |ui| {
                kit::field(ui, &mut app.settings.cloud_model, "", 300.0);
            });
            rows.labeled("Model for everything else", |ui| {
                kit::field(ui, &mut app.settings.cloud_light_model, "", 300.0);
            });
        }
        rows.row(|ui| {
            ui.horizontal(|ui| {
                if kit::button(ui, "Save").clicked() {
                    // The FnSpeak provider's key is the session token, kept by signing in.
                    let saved = if on_fnspeak { Ok(()) } else { secret::write(&app.settings.cloud_provider, key.trim()) };
                    match saved {
                        Ok(()) => {
                            // The key isn't in settings.json, so ask for the
                            // cleaner to be rebuilt; the speech model stays loaded.
                            ipc::tell_tray(ipc::SETTINGS_CHANGED, 0);
                            ipc::tell_tray(ipc::RECONFIGURE_CLEANUP, 0);
                            app.tabs.cloud_notice = Some(("Saved.".into(), true));
                        }
                        Err(e) => app.tabs.cloud_notice = Some((e.to_string(), false)),
                    }
                }
                let testing = app.tabs.testing.is_some();
                if kit::button_kind(ui, "Test connection", Kind::Secondary, Size::Regular, !testing).clicked() {
                    app.tabs.testing = Some(test_connection(&app.settings, key.trim().to_string()));
                    app.tabs.cloud_notice = None;
                }
                if testing {
                    ui.spinner();
                }
                if let Some((message, ok)) = &app.tabs.cloud_notice {
                    let color = if *ok { p().good } else { p().critical };
                    kit::glyph(ui, if *ok { icon::CHECK_CIRCLE } else { icon::WARNING }, 12.0, color);
                    ui.label(RichText::new(message).font(fonts::support()).color(color));
                }
            });
        });
        rows.note("The key is encrypted for your Windows account. A test sends one tiny request containing the word \"hi\".");
    });
}

/// One tiny request through the core's own cleaner, as the Mac's test does.
pub(crate) fn test_connection(settings: &config::Settings, key: String) -> std::sync::mpsc::Receiver<Result<String, String>> {
    use fnspeak_core::cleanup::{AnthropicCleaner, Cleaner, OpenAiCompatCleaner};
    let (tx, rx) = std::sync::mpsc::channel();
    let provider = settings.cloud_provider.clone();
    let base = if provider == "fnspeak" { crate::account::text::api_base(&settings.server_url) } else { settings.custom_base_url.clone() };
    let key = if provider == "fnspeak" { crate::account::session::token().unwrap_or_default() } else { key };
    let model =
        if settings.cloud_light_model.trim().is_empty() { settings.cloud_model.clone() } else { settings.cloud_light_model.clone() };
    std::thread::spawn(move || {
        let result: Result<(), String> = (|| {
            let llm: Box<dyn fnspeak_core::cleanup::Llm> = match provider.as_str() {
                "anthropic" => {
                    AnthropicCleaner::new(key.clone(), Some(model.clone())).map_err(|e| e.to_string())?.llm().ok_or("no model")?
                }
                "groq" => OpenAiCompatCleaner::new("https://api.groq.com/openai/v1", Some(key.clone()), &model)
                    .map_err(|e| e.to_string())?
                    .llm()
                    .ok_or("no model")?,
                _ => OpenAiCompatCleaner::new(base.clone(), (!key.is_empty()).then(|| key.clone()), &model)
                    .map_err(|e| e.to_string())?
                    .llm()
                    .ok_or("no model")?,
            };
            llm.complete("Reply with one word.", "hi", 5).map(|_| ()).map_err(|e| e.to_string())
        })();
        let _ = tx.send(result.map(|_| "Connected".to_string()));
    });
    rx
}

// ---- Context ----

fn context(app: &mut App, ui: &mut egui::Ui) {
    if app.running_apps.is_empty() {
        app.running_apps = data::running_apps();
    }
    kit::form(ui, |ui| {
        kit::section(ui, Some("Where names come from"), |rows| {
            let folder = app.settings.projects_folder.clone();
            rows.labeled("Projects folder", |ui| {
                if kit::button_kind(ui, "Choose…", Kind::Secondary, Size::Small, true).clicked() {
                    if let Some(path) = data::choose_folder() {
                        app.settings.projects_folder = path.display().to_string();
                        app.tabs.notice = Some(index_projects(app));
                    }
                }
                ui.label(RichText::new(paths::tilde(std::path::Path::new(&folder))).font(fonts::body()).color(p().text_soft));
            });
            rows.unavailable("Contacts");
            rows.toggle("Calendar", &mut app.settings.index_calendar);
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if kit::button(ui, "Re-index now").clicked() {
                        app.tabs.notice = Some(index_projects(app));
                    }
                    kit::note(ui, app.tabs.notice.as_deref().unwrap_or("Names are matched on this PC and never uploaded."));
                });
            });
        });
        kit::section(ui, Some("On-screen context"), |rows| {
            rows.toggle("Read the focused field", &mut app.settings.read_focused_field);
            rows.note("Looks at the text just before your cursor so capitalization and names fit what you're writing. Password fields are never read. Uses Windows UI Automation; nothing to allow.");
        });
        kit::section(ui, Some("Excluded apps"), |rows| {
            rows.note("FnSpeak won't listen or read anything while one of these is in front.");
            let mut remove = None;
            for exe in app.settings.excluded_apps.clone() {
                let label = data::app_label(&exe, &app.running_apps);
                rows.labeled(&label, |ui| {
                    if kit::icon_button(ui, icon::REMOVE, "Remove").clicked() {
                        remove = Some(exe.clone());
                    }
                });
            }
            if let Some(exe) = remove {
                app.settings.excluded_apps.retain(|e| *e != exe);
            }
            let excluded = app.settings.excluded_apps.clone();
            rows.row(|ui| {
                if let Some(exe) =
                    add_app_menu(ui, "exclude-add", &app.running_apps, |e| excluded.iter().any(|x| x.eq_ignore_ascii_case(e)))
                {
                    app.settings.excluded_apps.push(exe);
                }
            });
            // Password managers, offered as one-click exclusions.
            let suggestions = [
                ("1Password", "1password.exe"),
                ("Bitwarden", "bitwarden.exe"),
                ("KeePassXC", "keepassxc.exe"),
                ("KeePass", "keepass.exe"),
                ("Dashlane", "dashlane.exe"),
            ];
            let pending: Vec<_> = suggestions.iter().filter(|(_, exe)| !app.settings.is_excluded(exe)).collect();
            if !pending.is_empty() {
                rows.labeled("Suggested", |ui| {
                    for (name, exe) in pending.iter().rev() {
                        if kit::button_kind(ui, name, Kind::Secondary, Size::Small, true).clicked() {
                            app.settings.excluded_apps.push(exe.to_string());
                        }
                    }
                });
            }
        });
        kit::section(ui, Some("How text is inserted"), |rows| {
            rows.note("Pasting works almost everywhere. If an app ignores it, pick another method for that app.");
            let methods = opts(&[("ax", "Insert directly"), ("type", "Type it out")]);
            let mut remove = None;
            for exe in app.settings.insertion_overrides.keys().cloned().collect::<Vec<_>>() {
                let label = data::app_label(&exe, &app.running_apps);
                let mut method = app.settings.insertion_overrides.get(&exe).cloned().unwrap_or_else(|| "ax".into());
                rows.labeled(&label, |ui| {
                    if kit::icon_button(ui, icon::REMOVE, "Remove").clicked() {
                        remove = Some(exe.clone());
                    }
                    if kit::picker(ui, ("insert", &exe), &mut method, &methods, 140.0) {
                        app.settings.insertion_overrides.insert(exe.clone(), method.clone());
                    }
                });
            }
            if let Some(exe) = remove {
                app.settings.insertion_overrides.remove(&exe);
            }
            rows.row(|ui| {
                let set = app.settings.insertion_overrides.clone();
                if let Some(exe) = add_app_menu(ui, "insert-add", &app.running_apps, |e| set.contains_key(e)) {
                    app.settings.insertion_overrides.insert(exe, "ax".into());
                }
            });
            rows.note("Insert directly writes into classic Windows text boxes without the clipboard, and pastes anywhere else.");
        });
    });
}

fn index_projects(app: &mut App) -> String {
    let root = std::path::PathBuf::from(&app.settings.projects_folder);
    match fnspeak_core::vocab::projects::index_projects(&root) {
        Ok(terms) => {
            let n = app.data.replace_projects(terms);
            format!("Found {n} names in your projects.")
        }
        Err(_) => "Couldn't read that folder.".into(),
    }
}

// ---- Notes ----

fn notes(app: &mut App, ui: &mut egui::Ui) {
    kit::form(ui, |ui| {
        kit::section(ui, Some("Notes bar"), |rows| notes_bar_section(app, rows));
        kit::section(ui, Some("Dictations"), |rows| {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    let on = app.settings.save_dictations_as_notes;
                    ui.label(RichText::new("Also save every dictation longer than").font(fonts::body()));
                    ui.add_enabled(on, egui::DragValue::new(&mut app.settings.dictation_note_min_words).range(1..=10_000));
                    ui.label(RichText::new("words as a note").font(fonts::body()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        kit::switch(ui, &mut app.settings.save_dictations_as_notes, true)
                    });
                });
            });
            rows.note("You can always keep one with Save last dictation as note in the tray menu.");
        });
        kit::section(ui, Some("Markdown files"), |rows| export_section(app, rows));
    });
}

fn notes_bar_section(app: &mut App, rows: &mut kit::Rows) {
    let recording = app.recorder.as_ref().is_some_and(|r| r.target == RecorderFor::Notes);
    let label = if recording { "Press a shortcut…".to_string() } else { app.settings.notes_hotkey().display_name() };
    let mut toggle = false;
    rows.labeled("Open with", |ui| {
        if kit::button(ui, &label).clicked() {
            toggle = true;
        }
    });
    let problem = app
        .recorder
        .as_ref()
        .filter(|r| r.target == RecorderFor::Notes)
        .and_then(|r| r.error.clone())
        .or_else(|| app.tabs.notes_shortcut_error.clone())
        .or_else(|| {
            app.settings.notes_hotkey_conflicts().then(|| "That's also the dictation hotkey, so it won't open the bar.".to_string())
        })
        .or_else(|| app.status.as_ref().and_then(|s| s.notes_hotkey_problem.clone()));
    if let Some(problem) = problem {
        rows.row(|ui| kit::colored_note(ui, &problem, p().warning));
    }
    if toggle {
        if recording {
            app.stop_recorder();
        } else {
            app.tabs.notes_shortcut_error = None;
            app.start_recorder(RecorderFor::Notes);
        }
    }
    rows.picker(
        "Appears",
        &mut app.settings.notes_bar_position,
        &opts(&[("pill", "Near the pill"), ("center", "Center of the screen"), ("top", "Top of the screen")]),
        200.0,
    );
    rows.toggle("Start listening when the notes bar opens", &mut app.settings.notes_auto_listen);
    rows.toggle("Write titles with the cleanup model", &mut app.settings.notes_auto_title);
    rows.note(if app.settings.notes_auto_title {
        "A note is saved right away with its first line as the title, then retitled in the background."
    } else {
        "The first line of a note is its title."
    });
    let how = if app.settings.notes_auto_listen {
        "Open the bar and start talking. Press the shortcut again to stop, or Enter to save what you said.".to_string()
    } else {
        format!("Hold {} while the bar is open to dictate into it.", app.settings.hotkey().display_name())
    };
    rows.note(&format!("{how} Start with / or ? to search. #words become tags and lines starting with - [ ] become tasks."));
}

fn export_section(app: &mut App, rows: &mut kit::Rows) {
    let folder = app.settings.notes_export_folder.clone();
    let mut export_now = false;
    rows.labeled("Export to", |ui| {
        if !folder.is_empty() && kit::button_kind(ui, "Turn Off", Kind::Secondary, Size::Small, true).clicked() {
            app.settings.notes_export_folder.clear();
            app.tabs.notes_export_status = None;
        }
        if kit::button_kind(ui, "Choose…", Kind::Secondary, Size::Small, true).clicked() {
            if let Some(path) = data::choose_folder() {
                app.settings.notes_export_folder = path.display().to_string();
                export_now = true;
            }
        }
        let shown = if folder.is_empty() { "Off".to_string() } else { paths::tilde(std::path::Path::new(&folder)) };
        ui.label(RichText::new(shown).font(fonts::body()).color(p().text_soft)).on_hover_text(&folder);
    });
    rows.note("Each note is kept in sync as title-id.md with front matter (title, created, updated, tags, source), ready for Obsidian or any Markdown editor.");
    if !app.settings.notes_export_folder.is_empty() {
        rows.row(|ui| {
            ui.horizontal(|ui| {
                if kit::button(ui, "Export All Notes Now").clicked() {
                    export_now = true;
                }
                if let Some(status) = &app.tabs.notes_export_status {
                    kit::note(ui, status);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit::button(ui, "Show in File Explorer").clicked() {
                        data::open_folder(std::path::Path::new(&app.settings.notes_export_folder));
                    }
                });
            });
        });
    }
    if export_now {
        let folder = app.settings.notes_export_folder.clone();
        app.tabs.notes_export_status = Some(match app.data.notes().map(|s| s.export_all(&folder)) {
            Some(Ok(1)) => "Exported 1 note".into(),
            Some(Ok(n)) => format!("Exported {n} notes"),
            Some(Err(e)) => format!("Couldn't export: {e}"),
            None => "Couldn't export: notes aren't available".into(),
        });
    }
}

// ---- Meetings ----

/// After MeetingsTab.swift.
fn meetings(app: &mut App, ui: &mut egui::Ui) {
    kit::form(ui, |ui| {
        kit::section(ui, Some("Calendar"), |rows| {
            let count = app.settings.calendars_in_use().count();
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if count > 0 {
                        kit::glyph(ui, icon::CHECK_CIRCLE, 13.0, p().good);
                        let label =
                            if count == 1 { "Connected to 1 calendar".to_string() } else { format!("Connected to {count} calendars") };
                        ui.label(RichText::new(label).font(fonts::body()).color(p().good));
                    } else {
                        kit::glyph(ui, icon::CALENDAR, 13.0, p().warning);
                        ui.label(RichText::new("Not connected").font(fonts::body()).color(p().warning));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button(ui, "Connect Calendar").clicked() {
                                app.go(Tab::Integrations);
                            }
                        });
                    }
                });
            });
            rows.note("FnSpeak reads your calendars from their private addresses, on this PC only. It uses them to name a meeting, list who's in it, offer to record when a call starts, and show the next meeting with its join link in the tray menu.");
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    kit::note(ui, "Google, Outlook and iCloud calendars are set up under Connectors.");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, "Open Connectors").clicked() {
                            app.go(Tab::Integrations);
                        }
                    });
                });
            });
        });
        kit::section(ui, Some("Starting"), |rows| {
            rows.toggle("Suggest recording when a call starts", &mut app.settings.meeting_auto_detect);
            rows.note("When Zoom, Teams, Slack, Webex or a Meet tab looks like a call, FnSpeak offers to record it, on the pill and in a notification. It never starts recording by itself.");
            rows.toggle("Ask for a title when starting", &mut app.settings.meeting_ask_title);
            rows.note("Otherwise a meeting is named by the date and time, and you can rename it after.");
        });
        kit::section(ui, Some("Audio"), |rows| {
            rows.toggle("Record the other side of the call (system audio)", &mut app.settings.meeting_system_audio);
            if app.settings.meeting_system_audio {
                rows.note(
                    "FnSpeak records what this PC plays, leaving out its own sounds. Without it, meetings still record your microphone.",
                );
                rows.row(|ui| model_download_row(app, ui, Item::Speakers, "Labels each voice on the other side as Speaker 1, Speaker 2 and so on, starting with your next meeting. Runs on this PC."));
            }
            rows.note("There's no echo cancellation on Windows yet: on a call through speakers, the other side can show up under “Me” too, so wear headphones. Dictation keeps working during a meeting.");
        });
        kit::section(ui, Some("Saving"), |rows| meeting_saving(app, rows));
        kit::section(ui, Some("Summaries"), |rows| {
            rows.note("Summaries are written by the cleanup model you chose in Cleanup, and follow the language of the transcript. With Filter only or Raw there's no model, so the transcript is saved with a placeholder summary; switch modes, then use Re-summarize.");
        });
    });
}

const RETENTION: [(u32, &str); 5] = [(0, "Never"), (7, "7 days"), (30, "30 days"), (90, "90 days"), (365, "1 year")];

fn meeting_saving(app: &mut App, rows: &mut kit::Rows) {
    meeting_folder_row(app, rows);
    rows.toggle("Save each meeting as Markdown when it ends", &mut app.settings.meeting_auto_export);
    let mut days = app.settings.meeting_retention_days.to_string();
    let options: Vec<(String, String)> = RETENTION.iter().map(|(d, l)| (d.to_string(), l.to_string())).collect();
    if rows.picker("Delete transcripts after", &mut days, &options, 120.0) {
        app.settings.meeting_retention_days = days.parse().unwrap_or(0);
    }
    rows.note(
        "No audio is ever stored: only transcripts, summaries and notes, in FnSpeak's data folder. Old meetings are removed at launch.",
    );
}

/// Where Export Markdown suggests saving, and where meetings are saved by themselves.
fn meeting_folder_row(app: &mut App, rows: &mut kit::Rows) {
    let folder = app.settings.meeting_export_folder.clone();
    rows.labeled("Export folder", |ui| {
        if kit::button_kind(ui, "Choose…", Kind::Secondary, Size::Small, true).clicked() {
            if let Some(path) = data::choose_folder() {
                app.settings.meeting_export_folder = path.display().to_string();
            }
        }
        ui.label(RichText::new(paths::tilde(std::path::Path::new(&folder))).font(fonts::body()).color(p().text_soft))
            .on_hover_text(&folder);
    });
}

// ---- Not on Windows yet ----

/// The links other apps can send, as ConnectorsTab.swift lists them.
const LINKS: [(&str, &str); 5] = [
    ("fnspeak://note?text=…", "Save a note"),
    ("fnspeak://dictate", "Start or finish dictating"),
    ("fnspeak://meeting/start?title=…", "Start a meeting"),
    ("fnspeak://meeting/stop", "Stop the meeting"),
    ("fnspeak://open?page=notes", "Open a page"),
];

fn connectors(app: &mut App, ui: &mut egui::Ui) {
    kit::form(ui, |ui| {
        kit::section(ui, Some("Calendars"), |rows| {
            for (service, name, detail) in CALENDAR_CARDS {
                calendar_card(app, rows, service, name, detail);
            }
            rows.note("Calendars are read from their private addresses, on this PC, read-only. FnSpeak never signs in to Google or Microsoft, and your events aren't sent anywhere. Each address works like a password to its calendar, so it's kept encrypted for your Windows account.");
        });
        kit::section(ui, Some("AI assistants"), |rows| {
            let connected = McpClient::ALL.into_iter().any(mcp_connected);
            rows.labeled("AI assistants", |ui| {
                if kit::button_kind(ui, if connected { "Manage" } else { "Set up" }, Kind::Secondary, Size::Small, true).clicked() {
                    app.go(Tab::Mcp);
                }
                if connected {
                    kit::tag(ui, "Connected", TagKind::Good);
                }
            });
            rows.note("Let Claude, ChatGPT, Cursor and other AI tools search your notes and meetings. Runs on this PC.");
        });
        kit::section(ui, Some("Apple Notes"), |rows| rows.unavailable("Put them in this folder"));
        kit::section(ui, Some("Obsidian and Markdown"), |rows| {
            let notes_folder = app.settings.notes_export_folder.clone();
            rows.labeled("Notes", |ui| {
                if kit::button_kind(ui, "Change in Notes", Kind::Secondary, Size::Small, true).clicked() {
                    app.go(Tab::Notes);
                }
                let shown = if notes_folder.is_empty() { "Off".to_string() } else { paths::tilde(std::path::Path::new(&notes_folder)) };
                ui.label(RichText::new(shown).font(fonts::body()).color(p().text_soft)).on_hover_text(&notes_folder);
            });
            rows.toggle("Save each meeting as Markdown when it ends", &mut app.settings.meeting_auto_export);
            let folder = app.settings.meeting_export_folder.clone();
            rows.labeled("Meetings folder", |ui| {
                if kit::button_kind(ui, "Choose…", Kind::Secondary, Size::Small, true).clicked() {
                    if let Some(path) = data::choose_folder() {
                        app.settings.meeting_export_folder = path.display().to_string();
                    }
                }
                let same = !notes_folder.is_empty() && notes_folder != folder;
                if kit::button_kind(ui, "Same as Notes", Kind::Secondary, Size::Small, same).clicked() {
                    app.settings.meeting_export_folder = notes_folder.clone();
                }
                ui.label(RichText::new(paths::tilde(std::path::Path::new(&folder))).font(fonts::body()).color(p().text_soft))
                    .on_hover_text(&folder);
            });
            rows.note("Meetings are written as date title-meeting-id.md with front matter (title, date, participants, tags) followed by the summary, action items and transcript.");
        });
        kit::section(ui, Some("Calendar events"), |rows| {
            rows.unavailable_because("Add a summary to the calendar event when a meeting ends", "Not possible");
            rows.note("A calendar's private address is read-only, so FnSpeak can't write to its events. On the Mac a few lines of the summary go into the event's notes; on Windows meetings keep their summaries in FnSpeak.");
        });
        kit::section(ui, Some("Webhook"), |rows| webhook_section(app, rows));
        kit::section(ui, Some("Shortcuts and links"), |rows| {
            rows.toggle("Let other apps control FnSpeak with fnspeak:// links", &mut app.settings.url_commands_enabled);
            rows.row(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (link, what) in LINKS {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(link).font(egui::FontId::new(12.0, egui::FontFamily::Monospace)))
                                .selectable(true),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::note(ui, what));
                    });
                }
            });
        });
    });
}

/// The calendar cards, as ConnectorsTab.swift lists them, with iCloud
/// always there: on Windows it's a calendar to add, not one already on the Mac.
const CALENDAR_CARDS: [(&str, &str, &str); 3] = [
    ("google", "Google Calendar", "Reminders and join links for the meetings on your Google calendar."),
    ("outlook", "Outlook Calendar", "Reminders and join links for Outlook and Microsoft 365 meetings."),
    ("icloud", "iCloud Calendar", "Reminders and join links for meetings on your iCloud calendars."),
];

/// Where each service gives out a calendar's private address.
fn calendar_steps(service: &str) -> &'static str {
    match service {
        "google" => "In Google Calendar on the web, open Settings, choose the calendar under Settings for my calendars, and copy Secret address in iCal format from Integrate calendar. Google can take a few hours to show changes there.",
        "outlook" => "In Outlook on the web, open Settings → Calendar → Shared calendars. Under Publish a calendar, choose the calendar and Can view all details, select Publish, then copy the ICS link.",
        _ => "On an iPhone or Mac, or at icloud.com, share the calendar and turn on Public Calendar, then copy its link (it starts with webcal://). Anyone with the link can see the calendar.",
    }
}

/// One service's card: its calendars, Connect, or the way to switch each off.
fn calendar_card(app: &mut App, rows: &mut kit::Rows, service: &'static str, name: &str, detail: &str) {
    let feeds: Vec<config::CalendarFeed> = app
        .settings
        .calendar_feeds
        .iter()
        .filter(|f| f.service == service || (service == "icloud" && f.service == "other"))
        .cloned()
        .collect();
    let statuses = app.status.as_ref().map(|s| s.calendar.feeds.clone()).unwrap_or_default();
    // Keep each calendar's own name once its feed has said it, so it's
    // still shown while the calendar is switched off.
    for feed in app.settings.calendar_feeds.iter_mut() {
        if let Some(name) = statuses.iter().find(|s| s.id == feed.id).map(|s| s.name.clone()).filter(|n| !n.is_empty() && *n != feed.label)
        {
            feed.label = name;
        }
    }
    let label = |f: &config::CalendarFeed| {
        statuses.iter().find(|s| s.id == f.id).map(|s| s.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| f.label.clone())
    };
    let used = feeds.iter().filter(|f| !app.settings.calendar_ignored_accounts.contains(&f.id)).count();
    let adding = app.tabs.calendar_adding == Some(service);
    let mut action: Option<CalendarAction> = None;
    rows.row(|ui| {
        ui.horizontal(|ui| {
            kit::glyph(ui, icon::CALENDAR, 18.0, p().text_soft);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(name).font(fonts::medium()).color(p().text));
                    for f in &feeds {
                        egui::Frame::new()
                            .fill(p().sunk)
                            .corner_radius(CornerRadius::same(super::theme::radius::SMALL))
                            .inner_margin(egui::Margin::symmetric(7, 2))
                            .show(ui, |ui| {
                                ui.label(RichText::new(label(f)).font(fonts::caption()).color(p().text_soft));
                            });
                    }
                });
                ui.set_max_width(ui.available_width() - 120.0);
                kit::note(ui, detail);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if feeds.is_empty() {
                    if !adding && kit::button(ui, "Connect").clicked() {
                        action = Some(CalendarAction::Start);
                    }
                    return;
                }
                ui.menu_button(RichText::new(icon::MORE).font(fonts::icon(13.0)), |ui| {
                    for f in &feeds {
                        let off = app.settings.calendar_ignored_accounts.contains(&f.id);
                        if ui.button(if off { format!("Use {}", label(f)) } else { format!("Stop using {}", label(f)) }).clicked() {
                            action = Some(CalendarAction::Toggle(f.id.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Add another calendar…").clicked() {
                        action = Some(CalendarAction::Start);
                        ui.close();
                    }
                    if ui.button("Refresh now").clicked() {
                        action = Some(CalendarAction::Refresh);
                        ui.close();
                    }
                    for f in &feeds {
                        if ui.button(format!("Remove {}", label(f))).clicked() {
                            action = Some(CalendarAction::Remove(f.id.clone()));
                            ui.close();
                        }
                    }
                });
                let working = |f: &&config::CalendarFeed| statuses.iter().find(|s| s.id == f.id).is_none_or(|s| s.error.is_none());
                let in_use: Vec<&config::CalendarFeed> =
                    feeds.iter().filter(|f| !app.settings.calendar_ignored_accounts.contains(&f.id)).collect();
                if used == 0 {
                    kit::tag(ui, "Off", TagKind::Neutral);
                } else if !in_use.iter().any(working) {
                    kit::tag(ui, "Not working", TagKind::Warning);
                } else {
                    kit::tag(ui, "Connected", TagKind::Good);
                }
            });
        });
        // How each calendar's last fetch went, when it didn't.
        for f in &feeds {
            if let Some(error) = statuses.iter().find(|s| s.id == f.id).and_then(|s| s.error.clone()) {
                kit::colored_note(ui, &format!("{}: {error}", label(f)), p().warning);
            }
        }
    });
    if adding {
        rows.row(|ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            kit::note(ui, calendar_steps(service));
            ui.horizontal(|ui| {
                let response =
                    kit::secret_field(ui, &mut app.tabs.calendar_url, "Paste the address here", (ui.available_width() - 170.0).max(200.0));
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if kit::primary(ui, "Add").clicked() || enter {
                    action = Some(CalendarAction::Add(service));
                }
                if kit::button(ui, "Cancel").clicked() {
                    action = Some(CalendarAction::Cancel);
                }
            });
            if let Some(error) = &app.tabs.calendar_error {
                kit::colored_note(ui, error, p().warning);
            }
        });
    }
    match action {
        Some(CalendarAction::Start) => {
            app.tabs.calendar_adding = Some(service);
            app.tabs.calendar_url.clear();
            app.tabs.calendar_error = None;
        }
        Some(CalendarAction::Cancel) => {
            app.tabs.calendar_adding = None;
            app.tabs.calendar_url.clear();
            app.tabs.calendar_error = None;
        }
        Some(CalendarAction::Add(service)) => add_calendar(app, service, name),
        Some(CalendarAction::Toggle(id)) => {
            if app.settings.calendar_ignored_accounts.contains(&id) {
                app.settings.calendar_ignored_accounts.retain(|i| *i != id);
            } else {
                app.settings.calendar_ignored_accounts.push(id);
            }
        }
        Some(CalendarAction::Refresh) => {
            ipc::send_request(&crate::request::Request::RefreshCalendars);
        }
        Some(CalendarAction::Remove(id)) => {
            crate::calendar::feeds::forget_url(&id);
            app.settings.calendar_feeds.retain(|f| f.id != id);
            app.settings.calendar_ignored_accounts.retain(|i| *i != id);
        }
        None => {}
    }
}

enum CalendarAction {
    Start,
    Cancel,
    Add(&'static str),
    Toggle(String),
    Refresh,
    Remove(String),
}

/// Keep the pasted address (encrypted) and add the calendar. The tray
/// fetches it as soon as the settings change.
fn add_calendar(app: &mut App, service: &'static str, name: &str) {
    use crate::calendar::feeds;
    let url = match feeds::normalize(&app.tabs.calendar_url) {
        Ok(url) => url,
        Err(e) => {
            app.tabs.calendar_error = Some(e.into());
            return;
        }
    };
    if app.settings.calendar_feeds.iter().any(|f| feeds::read_url(&f.id).as_deref() == Some(url.as_str())) {
        app.tabs.calendar_error = Some("That calendar is already added.".into());
        return;
    }
    let id = feeds::new_id();
    if let Err(e) = feeds::save_url(&id, &url) {
        app.tabs.calendar_error = Some(format!("Couldn't keep the address: {e}"));
        return;
    }
    // The card it was pasted into, unless the address plainly says otherwise.
    let guessed = feeds::service(&url);
    let service = if guessed == "other" { service } else { guessed };
    app.settings.calendar_feeds.push(config::CalendarFeed { id, service: service.into(), label: name.into() });
    app.tabs.calendar_adding = None;
    app.tabs.calendar_url.clear();
    app.tabs.calendar_error = None;
}

/// After ConnectorsTab.swift's webhook section.
fn webhook_section(app: &mut App, rows: &mut kit::Rows) {
    use crate::integrations::{self, webhook};
    if app.tabs.webhook_secret.is_none() {
        let saved = secret::read(webhook::SECRET_ACCOUNT).unwrap_or_default();
        app.tabs.webhook_saved_secret = saved.clone();
        app.tabs.webhook_secret = Some(saved);
    }
    if let Some(rx) = &app.tabs.webhook_testing {
        if let Ok(result) = rx.try_recv() {
            app.tabs.webhook_result = Some(match result {
                Ok(status) => ((200..300).contains(&status), format!("HTTP {status}")),
                Err(e) => (false, e),
            });
            app.tabs.webhook_testing = None;
        }
    }
    let endpoint = webhook::endpoint(&app.settings.webhook_url);
    rows.labeled("URL", |ui| {
        kit::field(ui, &mut app.settings.webhook_url, "https://example.com/hooks/fnspeak", 320.0);
    });
    let mut typed = app.tabs.webhook_secret.clone().unwrap_or_default();
    let mut submitted = false;
    rows.labeled("Secret", |ui| {
        let response = kit::secret_field(ui, &mut typed, "", 320.0);
        submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    });
    app.tabs.webhook_secret = Some(typed.clone());
    let save_secret = |app: &mut App| match secret::write(webhook::SECRET_ACCOUNT, &typed) {
        Ok(()) => app.tabs.webhook_saved_secret = typed.clone(),
        Err(e) => app.tabs.webhook_result = Some((false, e.to_string())),
    };
    if submitted {
        save_secret(app);
    }
    for event in webhook::Event::ALL {
        let name = event.as_str();
        let mut on = !app.settings.webhook_disabled_events.iter().any(|d| d == name);
        if rows.toggle_enabled(name, &mut on, endpoint.is_some()) {
            app.settings.webhook_disabled_events.retain(|d| d != name);
            if !on {
                app.settings.webhook_disabled_events.push(name.to_string());
            }
        }
    }
    let mut test = false;
    let mut save = false;
    rows.row(|ui| {
        ui.horizontal(|ui| {
            let changed = typed != app.tabs.webhook_saved_secret;
            if kit::button_kind(ui, "Save secret", Kind::Secondary, Size::Regular, changed).clicked() {
                save = true;
            }
            let testing = app.tabs.webhook_testing.is_some();
            if kit::button_kind(ui, "Send test", Kind::Secondary, Size::Regular, endpoint.is_some() && !testing).clicked() {
                test = true;
            }
            if testing {
                ui.spinner();
            }
            if let Some((ok, message)) = &app.tabs.webhook_result {
                let color = if *ok { p().good } else { p().critical };
                kit::glyph(ui, if *ok { icon::CHECK_CIRCLE } else { icon::WARNING }, 12.0, color);
                ui.label(RichText::new(message).font(fonts::support()).color(color));
            }
        });
    });
    if save {
        save_secret(app);
    }
    if test {
        // As on the Mac, Send test saves the secret first.
        save_secret(app);
        // The URL may not have reached settings.json yet; sending reads it there.
        app.commit();
        app.tabs.webhook_result = None;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(integrations::send("ping", serde_json::json!({ "message": "Test from FnSpeak settings" })));
        });
        app.tabs.webhook_testing = Some(rx);
    }
    rows.note("Each event is a JSON POST: event, sent_at and data (the note or meeting). With a secret, X-FnSpeak-Signature is sha256= and the HMAC-SHA256 of the body. Failed posts are retried twice. note.updated is sent once you stop typing.");
    if !app.settings.webhook_url.is_empty() && endpoint.is_none() {
        rows.row(|ui| kit::colored_note(ui, "That doesn't look like an http or https URL.", p().warning));
    }
}

// ---- iPhone ----

/// After PhoneTab.swift: dictate on the phone, transcribe on this PC.
fn phone(app: &mut App, ui: &mut egui::Ui) {
    let link = app.status.as_ref().map(|s| s.phone_link.clone()).unwrap_or_default();
    let port = link.port.filter(|_| link.state == "listening");
    // The code carries the key, read from the Keys folder (it isn't in
    // status.json), so it's read again now and then in case it was reset.
    let stale = app.tabs.phone_pairing.as_ref().is_none_or(|(at, p, _)| at.elapsed().as_secs() >= 1 || *p != port);
    if stale {
        let code = port.and_then(crate::phone::link::pairing_string);
        app.tabs.phone_pairing = Some((std::time::Instant::now(), port, code));
    }
    let pairing = app.tabs.phone_pairing.as_ref().and_then(|(_, _, code)| code.clone());
    kit::form(ui, |ui| {
        kit::section(ui, Some("iPhone link"), |rows| {
            rows.toggle("Let my iPhone dictate through this PC", &mut app.settings.phone_link_enabled);
            rows.labeled("Status", |ui| match (link.state.as_str(), port) {
                ("listening", Some(port)) => kit::tag(ui, &format!("Listening on port {port}"), TagKind::Good),
                ("starting", _) => kit::tag(ui, "Starting", TagKind::Neutral),
                ("failed", _) => kit::tag(ui, "Not running", TagKind::Critical),
                _ => kit::tag(ui, "Off", TagKind::Neutral),
            });
            if let Some(message) = link.message.as_ref().filter(|_| link.state == "failed") {
                rows.row(|ui| kit::colored_note(ui, message, p().critical));
            }
            rows.note("Your iPhone sends its recording straight to this PC, encrypted, and gets the text back. Phone dictations show up in History.");
            if app.settings.phone_link_enabled {
                rows.note("The first time it's on, Windows may ask whether FnSpeak can use your network. Allow it on private networks, or your iPhone can't reach this PC.");
            }
        });
        let (Some(pairing), Some(port)) = (pairing, port) else { return };
        kit::section(ui, Some("Pair your iPhone"), |rows| {
            rows.row(|ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = space::L;
                    qr_code(ui, &pairing, 148.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = space::S;
                        kit::body(ui, "Open FnSpeak on your iPhone and scan this code.");
                        kit::note(ui, &format!("On the same Wi-Fi it finds this PC by name. Away from home, if this PC is on Tailscale or another VPN, your iPhone can use that address with port {port}."));
                    });
                });
            });
            rows.row(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    kit::body(ui, "Pairing code as text");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let copied = app.tabs.phone_copied.is_some_and(|t| t.elapsed().as_secs_f32() < 1.5);
                        if kit::button(ui, if copied { "Copied" } else { "Copy" }).clicked() {
                            ui.ctx().copy_text(pairing.clone());
                            app.tabs.phone_copied = Some(std::time::Instant::now());
                        }
                        if copied {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                        }
                    });
                });
                egui::Frame::new()
                    .fill(alpha(p().text_soft, 0.1))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&pairing).font(egui::FontId::new(11.0, egui::FontFamily::Monospace)))
                                .wrap()
                                .selectable(true),
                        );
                    });
                kit::note(ui, "It works like a password for this PC. Only share it with your own phone.");
            });
        });
        kit::section(ui, Some("Paired phones"), |rows| {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if !app.tabs.confirm_phone_reset {
                        let width = ui.available_width() - 130.0;
                        ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                            kit::note(ui, "Resetting unpairs every iPhone. Each one has to scan the new code.")
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button_kind(ui, "Reset Pairing", Kind::Destructive, Size::Regular, true).clicked() {
                                app.tabs.confirm_phone_reset = true;
                            }
                        });
                    } else {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = space::S;
                            kit::medium(ui, "Unpair every iPhone?");
                            kit::note(ui, "Phones that scanned the old code stop working until they scan the new one.");
                            ui.horizontal(|ui| {
                                if kit::button_kind(ui, "Reset Pairing", Kind::Destructive, Size::Regular, true).clicked() {
                                    ipc::send_request(&crate::request::Request::ResetPhonePairing);
                                    app.tabs.phone_pairing = None;
                                    app.tabs.confirm_phone_reset = false;
                                }
                                if kit::button(ui, "Cancel").clicked() {
                                    app.tabs.confirm_phone_reset = false;
                                }
                            });
                        });
                    }
                });
            });
        });
    });
}

/// The pairing code as a QR code, black on white whatever the theme, with
/// a quiet zone, as PhoneTab.swift draws it (error correction M).
fn qr_code(ui: &mut egui::Ui, text: &str, size: f32) {
    use qrcodegen::{QrCode, QrCodeEcc};
    let pad = 8.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size + pad * 2.0, size + pad * 2.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(super::theme::radius::SMALL), egui::Color32::WHITE);
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return };
    let modules = code.size();
    let cell = size / modules as f32;
    let origin = rect.min + egui::vec2(pad, pad);
    for y in 0..modules {
        for x in 0..modules {
            if code.get_module(x, y) {
                let min = origin + egui::vec2(x as f32 * cell, y as f32 * cell);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(min, egui::vec2(cell + 0.3, cell + 0.3)),
                    CornerRadius::ZERO,
                    egui::Color32::BLACK,
                );
            }
        }
    }
}

// ---- MCP ----

fn mcp_server() -> std::path::PathBuf {
    paths::exe_dir().join("fnspeak-mcp.exe")
}

fn mcp_folders() -> McpFolders {
    let var = |name: &str| std::path::PathBuf::from(std::env::var(name).unwrap_or_default());
    McpFolders { home: var("USERPROFILE"), app_data: var("APPDATA") }
}

/// The app's config mentions fnspeak-mcp.
fn mcp_connected(client: McpClient) -> bool {
    client.config_file(&mcp_folders()).and_then(|f| std::fs::read_to_string(f).ok()).is_some_and(|t| McpClient::is_connected_in(&t))
}

/// FnSpeak can write this app's config: it's one it knows how to, and the
/// app is installed (its config folder is there).
fn mcp_can_add(client: McpClient) -> bool {
    client.can_add_for_you() && client.config_file(&mcp_folders()).and_then(|f| f.parent().map(|d| d.is_dir())).unwrap_or(false)
}

/// Add the server to the app's config, keeping everything else in it and a
/// copy of the file as it was, as MCPSetup.Client.add does. What went wrong, if anything.
fn mcp_add(client: McpClient, allow_write: bool) -> Option<String> {
    let Some(file) = client.config_file(&mcp_folders()).filter(|_| mcp_can_add(client)) else {
        return Some("FnSpeak can't set this one up for you. Paste the snippet in by hand.".into());
    };
    let existing = std::fs::read_to_string(&file).unwrap_or_default();
    let written = match crate::mcp_setup::add_to_config(&existing, &mcp_server(), allow_write, client.label()) {
        Ok(text) => text,
        Err(e) => return Some(e),
    };
    if !existing.is_empty() {
        let mut backup = file.clone().into_os_string();
        backup.push(".before-fnspeak");
        let _ = std::fs::write(backup, &existing);
    }
    let tmp = file.with_extension("json.fnspeak-tmp");
    std::fs::write(&tmp, written).and_then(|_| std::fs::rename(&tmp, &file)).err().map(|e| e.to_string())
}

fn mcp(app: &mut App, ui: &mut egui::Ui) {
    if McpClient::from_key(&app.tabs.mcp_client).is_none() {
        // The one already connected, so the page opens on what you use.
        app.tabs.mcp_client = McpClient::ALL.into_iter().find(|c| mcp_connected(*c)).unwrap_or(McpClient::ClaudeDesktop).key().into();
    }
    let server = mcp_server();
    let bundled = server.exists();
    kit::form(ui, |ui| {
        kit::section(ui, Some("What it does"), |rows| {
            rows.note("FnSpeak includes fnspeak-mcp, a small MCP server that lets your AI search your notes, meetings and dictation history. It works with any app that speaks MCP, runs on your PC, opens your data read-only by default and never uses the network.");
        });
        kit::section(ui, Some("Access"), |rows| {
            rows.toggle("Allow AI tools to create notes", &mut app.settings.mcp_allow_write);
            rows.note("Adds --allow-write to the setup below. Change it in your AI's config if you set it up already.");
            if !bundled {
                let message = format!(
                    "This build doesn't include fnspeak-mcp at {}. Build FnSpeak with scripts/build-windows.ps1 to get it.",
                    server.display()
                );
                rows.row(|ui| kit::colored_note(ui, &message, p().warning));
            }
        });
        kit::section(ui, Some("Add to your AI"), |rows| {
            let choices: Vec<(String, String)> = McpClient::ALL.iter().map(|c| (c.key().to_string(), c.label().to_string())).collect();
            if rows.picker("Your AI", &mut app.tabs.mcp_client, &choices, 200.0) {
                app.tabs.mcp_notice = None;
                app.tabs.copied = None;
            }
            let client = McpClient::from_key(&app.tabs.mcp_client).unwrap_or(McpClient::ClaudeDesktop);
            let connected = mcp_connected(client);
            rows.labeled("Status", |ui| {
                if mcp_can_add(client) && bundled {
                    let label = if connected { "Update".to_string() } else { format!("Add to {}", client.label()) };
                    if kit::button_kind(ui, &label, Kind::Secondary, Size::Small, true).clicked() {
                        app.tabs.mcp_notice = Some(
                            mcp_add(client, app.settings.mcp_allow_write)
                                .unwrap_or_else(|| format!("Added. Quit and reopen {} to see it.", client.label())),
                        );
                    }
                }
                if connected {
                    kit::tag(ui, "Connected", TagKind::Good);
                } else {
                    ui.label(RichText::new("Not set up yet").font(fonts::body()).color(p().text_soft));
                }
            });
            if let Some(notice) = app.tabs.mcp_notice.clone() {
                rows.note(&notice);
            }
            let snippet = client.snippet(&server, app.settings.mcp_allow_write);
            rows.note(client.steps());
            let copied = app.tabs.copied.is_some_and(|t| t.elapsed().as_secs_f32() < 1.5);
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(client.snippet_title()).font(fonts::body()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::button_kind(ui, if copied { "Copied" } else { "Copy" }, Kind::Secondary, Size::Small, true).clicked() {
                            ui.ctx().copy_text(snippet.clone());
                            app.tabs.copied = Some(std::time::Instant::now());
                        }
                    });
                });
                egui::Frame::new()
                    .fill(super::theme::alpha(p().text_soft, 0.1))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&snippet).font(egui::FontId::new(11.0, egui::FontFamily::Monospace)))
                                .wrap()
                                .selectable(true),
                        );
                    });
            });
            if let Some(limit) = client.limit() {
                rows.note(limit);
            }
        });
    });
}

// ---- Privacy ----

fn privacy(app: &mut App, ui: &mut egui::Ui) {
    kit::form(ui, |ui| {
        kit::section(ui, Some("Permissions"), |rows| {
            let allowed = data::microphone_allowed();
            rows.labeled("Microphone", |ui| {
                if !allowed && kit::button_kind(ui, "Open Settings", Kind::Secondary, Size::Small, true).clicked() {
                    data::open_url("ms-settings:privacy-microphone");
                }
                kit::tag(ui, if allowed { "Allowed" } else { "Off" }, if allowed { TagKind::Good } else { TagKind::Critical });
            });
            rows.labeled("Keyboard and other apps", |ui| kit::tag(ui, "Nothing to allow", TagKind::Neutral));
            rows.note("Windows doesn't ask before an app watches its hotkey or pastes. Apps running as administrator are out of reach unless FnSpeak runs as administrator too.");
        });
        let cloud = app.settings.mode == "cloud";
        kit::section(ui, Some("Where your data goes"), |rows| {
            rows.row(|ui| {
                if cloud {
                    ui.horizontal(|ui| {
                        kit::glyph(ui, icon::UPLOAD, 13.0, p().warning);
                        kit::colored_note(ui, "Leaving this PC: dictation text, for cleanup. Everything else stays here.", p().warning);
                    });
                } else {
                    ui.horizontal(|ui| {
                        kit::glyph(ui, icon::LOCK, 13.0, p().good);
                        kit::colored_note(ui, "Nothing leaves this PC with your current settings.", p().good);
                    });
                }
            });
            let provider = config::cloud_provider_label(&app.settings.cloud_provider);
            let text_detail = match app.settings.mode.as_str() {
                "cloud" => format!("After transcription, the text goes to {provider} to be tidied: the transcript, any of your vocabulary it mentions, and some on-screen context (app name, window title and the text before your cursor). Apps you've excluded and password fields are never read."),
                "local" => "Cleanup runs in a model on this PC.".into(),
                "filterOnly" => "Fixed rules clean up the text on this PC.".into(),
                _ => "Nothing is cleaned up, and nothing is sent.".into(),
            };
            let facts: [(&str, &str, &str, bool, String); 5] = [
                (icon::MIC, "Your voice", "Never leaves", true, "Audio is turned into text on this PC and thrown away. It isn't saved.".into()),
                (icon::TEXT, "Dictation text", if cloud { "Sent for cleanup" } else { "Stays here" }, !cloud, text_detail),
                (icon::NOTE, "Notes and meetings", "Stay here", true, "Kept in a folder on this PC.".into()),
                (icon::PERSON, "Projects", "Stay here", true, "Names are read on this PC and kept in a local list. One only leaves inside a cloud cleanup request, and only when you say it.".into()),
                (icon::CHART, "Analytics", "None collected", true, "No tracking, telemetry or crash reports. The app also goes online for a model download, when you click the button for one.".into()),
            ];
            for (glyph, title, status, stays, detail) in facts {
                rows.row(|ui| {
                    ui.horizontal_top(|ui| {
                        kit::glyph(ui, glyph, 13.0, p().text_soft);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal(|ui| {
                                kit::medium(ui, title);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    kit::tag(ui, status, if stays { TagKind::Good } else { TagKind::Warning })
                                });
                            });
                            kit::note(ui, &detail);
                        });
                    });
                });
            }
        });
        kit::section(ui, Some("History"), |rows| {
            rows.labeled(&format!("Keep dictation history for {} days", app.settings.history_days), |ui| {
                if kit::button_kind(ui, "+", Kind::Secondary, Size::Small, app.settings.history_days < 365).clicked() {
                    app.settings.history_days += 1;
                }
                if kit::button_kind(ui, "−", Kind::Secondary, Size::Small, app.settings.history_days > 1).clicked() {
                    app.settings.history_days -= 1;
                }
            });
            rows.note("History is the text only, stored on this PC, and older entries are deleted automatically.");
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if !app.tabs.confirm_clear_history {
                        if kit::button(ui, "Clear history…").clicked() {
                            app.tabs.confirm_clear_history = true;
                        }
                    } else {
                        kit::soft(ui, "Delete all dictation history? This can't be undone.");
                        if kit::button_kind(ui, "Delete history", Kind::Destructive, Size::Regular, true).clicked() {
                            app.tabs.notice = Some(match app.data.purge_history(0) {
                                Some(n) => format!("Deleted {n} dictations."),
                                None => "Couldn't clear history.".into(),
                            });
                            // The tray's Recent dictations go with it, as on the Mac.
                            ipc::tell_tray(ipc::CLEAR_RECENTS, 0);
                            app.tabs.confirm_clear_history = false;
                        }
                        if kit::button(ui, "Cancel").clicked() {
                            app.tabs.confirm_clear_history = false;
                        }
                    }
                });
            });
        });
        kit::section(ui, Some("Vocabulary"), |rows| {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if !app.tabs.confirm_delete_vocabulary {
                        if kit::button(ui, "Delete all vocabulary…").clicked() {
                            app.tabs.confirm_delete_vocabulary = true;
                        }
                    } else {
                        kit::soft(ui, "Delete every term? Names from projects come back at the next re-index.");
                        if kit::button_kind(ui, "Delete all terms", Kind::Destructive, Size::Regular, true).clicked() {
                            let all = app.data.terms();
                            for term in &all {
                                app.data.remove_term(&term.text);
                            }
                            app.tabs.notice = Some(format!("Deleted {} terms.", all.len()));
                            app.tabs.confirm_delete_vocabulary = false;
                        }
                        if kit::button(ui, "Cancel").clicked() {
                            app.tabs.confirm_delete_vocabulary = false;
                        }
                    }
                });
            });
        });
        kit::section(ui, Some("Your data"), |rows| {
            rows.value("Folder", &paths::tilde(&paths::data_dir()));
            rows.row(|ui| {
                if kit::button(ui, "Open data folder").clicked() {
                    data::open_folder(&paths::data_dir());
                }
            });
            if let Some(notice) = app.tabs.notice.clone() {
                rows.note(&notice);
            }
        });
    });
}

// ---- Advanced ----

fn advanced(app: &mut App, ui: &mut egui::Ui) {
    if app.hardware.is_none() {
        app.hardware = Some(data::hardware());
    }
    kit::form(ui, |ui| {
        kit::section(ui, Some("Speech engine"), |rows| {
            // In the Mac's order. Parakeet stays the default here: Whisper on
            // a CPU takes several seconds a dictation.
            let whisper =
                if cfg!(feature = "whisper") { "Whisper (uses your vocabulary while listening)" } else { "Whisper (not in this build)" };
            let engines = vec![("whisper".to_string(), whisper.to_string()), ("parakeet".to_string(), "Parakeet (faster)".to_string())];
            rows.picker("Engine", &mut app.settings.speech_engine, &engines, 320.0);
            if app.settings.speech_engine == "whisper" {
                rows.note("Whisper runs on the CPU here, and takes several seconds a dictation where Parakeet takes a fraction of one.");
            }
            match paths::whisper_model() {
                Some(model) => {
                    rows.value("Whisper model", &model.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                }
                None => rows.row(|ui| model_download_row(app, ui, Item::Whisper, "Uses your vocabulary while listening.")),
            }
            match paths::parakeet_model() {
                Some(model) => {
                    rows.value("Parakeet model", &model.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                }
                None => rows.row(|ui| model_download_row(app, ui, Item::Parakeet, "Fast, and runs well on the CPU.")),
            }
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if kit::button(ui, "Show models folder").clicked() {
                        data::open_folder(&paths::models_dir());
                    }
                    if kit::button(ui, "Reload models").clicked() {
                        ipc::tell_tray(ipc::RELOAD_ENGINE, 0);
                    }
                });
            });
            if let Some(status) = &app.status {
                if status.engine == "failed" {
                    let message = status.message.clone();
                    rows.row(|ui| kit::colored_note(ui, &message, p().critical));
                }
            }
        });
        if app.settings.mode == "local" {
            kit::section(ui, Some("Fast model"), |rows| {
                let main = paths::cleanup_model(&app.settings.cleanup_model);
                let mut choices = vec![(String::new(), "None".to_string())];
                for model in paths::cleanup_model_candidates() {
                    if Some(&model) != main.as_ref() {
                        let name = model.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        choices.push((name.clone(), name));
                    }
                }
                rows.picker("Fast model for simple dictations", &mut app.settings.fast_cleanup_model, &choices, 240.0);
                rows.note("Dictations with no self-corrections go to this smaller model; the rest use the main one. Put extra .gguf files in the models folder. Uses more memory, since both models stay loaded.");
            });
        }
        if let Some(hw) = &app.hardware {
            let (memory, gpu, gpu_name, recommended) = (hw.memory_gb, hw.gpu_gb, hw.gpu_name.clone(), hw.recommended.clone());
            kit::section(ui, Some("This PC"), |rows| {
                rows.value("Memory", &format!("{memory:.0} GB"));
                rows.value("Graphics", &gpu_name.unwrap_or_else(|| "None found".into()));
                if let Some(gpu) = gpu {
                    rows.value("GPU memory", &format!("{gpu:.0} GB"));
                }
                rows.value("Recommended cleanup", label(&recommended));
                rows.row(|ui| {
                    ui.horizontal(|ui| {
                        if kit::button(ui, "Detect again").clicked() {
                            app.hardware = Some(data::hardware());
                        }
                        if kit::button_kind(ui, "Use recommended", Kind::Secondary, Size::Regular, app.settings.mode != recommended)
                            .clicked()
                        {
                            app.settings.mode = recommended.clone();
                        }
                    });
                });
            });
        }
        kit::section(ui, Some("Troubleshooting"), |rows| {
            if rows.picker(
                "Log level",
                &mut app.settings.log_level,
                &opts(&[("error", "Errors only"), ("info", "Normal"), ("debug", "Detailed")]),
                170.0,
            ) {
                // The tray picks it up from the settings change.
                crate::logging::set_level(&app.settings.log_level);
            }
            rows.note("Logs record what FnSpeak did and how long it took, never what you said.");
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    if kit::button(ui, "Show logs").clicked() {
                        data::open_folder(&paths::logs_dir());
                    }
                    if kit::button(ui, "Copy log path").clicked() {
                        ui.ctx().copy_text(logging::path().display().to_string());
                    }
                });
            });
        });
    });
}

// ---- About ----

fn about(ui: &mut egui::Ui) {
    let credits = [
        ("whisper.cpp", "MIT", "https://github.com/ggml-org/whisper.cpp"),
        ("sherpa-onnx", "Apache 2.0", "https://github.com/k2-fsa/sherpa-onnx"),
        ("llama.cpp", "MIT", "https://github.com/ggml-org/llama.cpp"),
        ("egui", "MIT or Apache 2.0", "https://github.com/emilk/egui"),
    ];
    kit::form(ui, |ui| {
        kit::section(ui, None, |rows| {
            rows.row(|ui| {
                ui.horizontal(|ui| {
                    kit::glyph(ui, icon::KEYBOARD, 40.0, p().text);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("FnSpeak").font(egui::FontId::new(20.0, super::theme::fonts::bold())));
                        kit::soft(ui, &format!("Version {}", env!("CARGO_PKG_VERSION")));
                        kit::soft(ui, "Dictation that stays on your PC.");
                    });
                });
            });
            rows.row(|ui| {
                if kit::text_link(ui, "FnSpeak on GitHub").clicked() {
                    data::open_url(super::REPO_URL);
                }
            });
            rows.row(|ui| {
                if kit::text_link(ui, "Release notes and downloads").clicked() {
                    data::open_url(super::RELEASES_URL);
                }
            });
        });
        kit::section(ui, Some("License"), |rows| {
            rows.row(|ui| {
                kit::body(
                    ui,
                    "FnSpeak is free software under the GNU Affero General Public License, version 3 or later. © 2026 Ryan Dewsnap.",
                )
            });
        });
        kit::section(ui, Some("Built with"), |rows| {
            for (name, license, url) in credits {
                rows.labeled(name, |ui| {
                    ui.label(RichText::new(license).font(fonts::body()).color(p().text_soft));
                    if kit::icon_button(ui, icon::OUT, url).clicked() {
                        data::open_url(url);
                    }
                });
            }
            rows.note("Thanks to the authors and contributors of these projects.");
        });
    });
}
