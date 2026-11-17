// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The settings file, `settings.json` in the data folder. It holds the same
//! preferences as the Mac app's UserDefaults, under the same names, so the
//! two apps behave alike and the docs fit both.
//!
//! The tray app and the main window are separate processes: the window
//! writes this file and tells the tray to read it again. API keys aren't in
//! here; they're encrypted for the user with DPAPI in files of their own.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Modifier bits for a custom hotkey, the ones Windows reports separately
/// from the key itself.
pub mod mods {
    pub const CTRL: u32 = 1;
    pub const ALT: u32 = 2;
    pub const SHIFT: u32 = 4;
    pub const WIN: u32 = 8;
    pub const ALL: u32 = CTRL | ALT | SHIFT | WIN;
}

/// Virtual-key codes the app refers to by name.
pub mod vk {
    pub const RETURN: u32 = 0x0D;
    pub const SHIFT: u32 = 0x10;
    pub const CONTROL: u32 = 0x11;
    pub const MENU: u32 = 0x12;
    pub const CAPITAL: u32 = 0x14;
    pub const ESCAPE: u32 = 0x1B;
    pub const SPACE: u32 = 0x20;
    pub const LEFT: u32 = 0x25;
    pub const V: u32 = 0x56;
    pub const Z: u32 = 0x5A;
    pub const LWIN: u32 = 0x5B;
    pub const RWIN: u32 = 0x5C;
    pub const F1: u32 = 0x70;
    pub const F24: u32 = 0x87;
    pub const LSHIFT: u32 = 0xA0;
    pub const RSHIFT: u32 = 0xA1;
    pub const LCONTROL: u32 = 0xA2;
    pub const RCONTROL: u32 = 0xA3;
    pub const LMENU: u32 = 0xA4;
    pub const RMENU: u32 = 0xA5;
}

/// The key that starts dictation: a lone modifier key (Right Ctrl), or a
/// key with modifiers (Ctrl+Space), or Ctrl and Win held together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    /// A virtual-key code. For a lone modifier, the side-specific one
    /// (`RCONTROL`, not `CONTROL`).
    pub vk: u32,
    /// `mods` bits. Empty for a lone modifier key or a function key.
    pub modifiers: u32,
}

impl Hotkey {
    pub const RIGHT_CTRL: Hotkey = Hotkey { vk: vk::RCONTROL, modifiers: 0 };
    pub const RIGHT_ALT: Hotkey = Hotkey { vk: vk::RMENU, modifiers: 0 };
    /// Ctrl+Win is two modifiers and no key; `vk` holds the Win key.
    pub const CTRL_WIN: Hotkey = Hotkey { vk: vk::LWIN, modifiers: mods::CTRL };
    pub const CONTROL_SPACE: Hotkey = Hotkey { vk: vk::SPACE, modifiers: mods::CTRL };

    /// The modifier bit a key sets, if it is a modifier key.
    pub fn modifier_bit(vk: u32) -> Option<u32> {
        match vk {
            vk::LCONTROL | vk::RCONTROL | vk::CONTROL => Some(mods::CTRL),
            vk::LMENU | vk::RMENU | vk::MENU => Some(mods::ALT),
            vk::LSHIFT | vk::RSHIFT | vk::SHIFT => Some(mods::SHIFT),
            vk::LWIN | vk::RWIN => Some(mods::WIN),
            _ => None,
        }
    }

    pub fn is_modifier_key(vk: u32) -> bool {
        Self::modifier_bit(vk).is_some()
    }

    /// Ctrl and Win held together, either side of each.
    pub fn is_ctrl_win(self) -> bool {
        matches!(self.vk, vk::LWIN | vk::RWIN) && self.modifiers == mods::CTRL
    }

    /// A modifier key pressed on its own, like Right Ctrl.
    pub fn is_modifier_only(self) -> bool {
        self.modifiers == 0 && Self::is_modifier_key(self.vk)
    }

    pub fn display_name(self) -> String {
        if self.is_ctrl_win() {
            return "Ctrl+Win".into();
        }
        let mut text = String::new();
        for (bit, name) in [(mods::CTRL, "Ctrl+"), (mods::ALT, "Alt+"), (mods::SHIFT, "Shift+"), (mods::WIN, "Win+")] {
            if self.modifiers & bit != 0 {
                text.push_str(name);
            }
        }
        text + &key_name(self.vk)
    }

    /// The modifiers as RegisterHotKey wants them (MOD_ALT is 1 there and
    /// MOD_CONTROL 2, the other way round from `mods`).
    pub fn register_modifiers(self) -> u32 {
        let mut result = 0;
        for (ours, theirs) in [(mods::ALT, 0x1), (mods::CTRL, 0x2), (mods::SHIFT, 0x4), (mods::WIN, 0x8)] {
            if self.modifiers & ours != 0 {
                result |= theirs;
            }
        }
        result
    }

    /// Why a key combination can't be the hotkey, or None if it can.
    pub fn problem(vk: u32, modifiers: u32) -> Option<&'static str> {
        let function_key = (vk::F1..=vk::F24).contains(&vk);
        // Keys that do nothing much on their own are fine bare.
        let quiet_key = matches!(vk, 0x13 | 0x14 | 0x91 | 0x5D | 0x2D);
        if modifiers == 0 && !function_key && !quiet_key && !Self::is_modifier_key(vk) {
            return Some("Add a modifier key (Ctrl, Alt, Shift, Win), or use a function key.");
        }
        if modifiers == mods::CTRL && matches!(vk, 0x41 | 0x43 | 0x56 | 0x58 | 0x5A | 0x59 | 0x53 | 0x46 | 0x54 | 0x57) {
            return Some("That shortcut is used by Windows and most apps.");
        }
        if modifiers == mods::ALT && matches!(vk, 0x09 | 0x73 | vk::SPACE) {
            return Some("That shortcut is used by Windows.");
        }
        if modifiers & mods::WIN != 0 && vk != vk::LWIN && vk != vk::RWIN {
            return Some("Windows keeps most Win shortcuts for itself.");
        }
        None
    }
}

/// A readable name for a virtual-key code.
pub fn key_name(code: u32) -> String {
    match code {
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x13 => "Pause".into(),
        0x14 => "Caps Lock".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "Print Screen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(code).map(String::from).unwrap_or_default(),
        0x5B => "Left Win".into(),
        0x5C => "Right Win".into(),
        0x5D => "Menu".into(),
        0x60..=0x69 => format!("Num {}", code - 0x60),
        0x70..=0x87 => format!("F{}", code - 0x6F),
        0x90 => "Num Lock".into(),
        0x91 => "Scroll Lock".into(),
        0xA0 => "Left Shift".into(),
        0xA1 => "Right Shift".into(),
        0xA2 => "Left Ctrl".into(),
        0xA3 => "Right Ctrl".into(),
        0xA4 => "Left Alt".into(),
        0xA5 => "Right Alt".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("Key {code}"),
    }
}

/// The choices shown in settings, in the Mac's order. `custom` uses the recorded key.
pub const HOTKEY_PRESETS: &[(&str, &str)] = &[
    ("rightCtrl", "Right Ctrl"),
    ("rightAlt", "Right Alt"),
    ("ctrlWin", "Ctrl+Win"),
    ("controlSpace", "Ctrl+Space"),
    ("custom", "Custom…"),
];

/// Writing styles by name, as the core and the Mac app store them.
pub const WRITING_STYLES: &[(&str, &str, &str)] = &[
    ("casual", "Casual", "Relaxed, contractions, light punctuation"),
    ("prose", "Prose", "Full sentences and paragraphs"),
    ("code", "Code", "Identifiers and symbols kept exactly"),
];

/// The kind of app text goes into, to pick a default writing style. The
/// same three as the Mac, with Windows exe names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppCategory {
    Chat,
    Documents,
    Code,
}

impl AppCategory {
    pub const ALL: [AppCategory; 3] = [AppCategory::Chat, AppCategory::Documents, AppCategory::Code];

    pub fn key(self) -> &'static str {
        match self {
            AppCategory::Chat => "chat",
            AppCategory::Documents => "documents",
            AppCategory::Code => "code",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AppCategory::Chat => "Chat and messaging",
            AppCategory::Documents => "Email and documents",
            AppCategory::Code => "Code and terminals",
        }
    }

    pub fn default_style(self) -> &'static str {
        match self {
            AppCategory::Chat => "casual",
            AppCategory::Documents => "prose",
            AppCategory::Code => "code",
        }
    }

    fn exes(self) -> &'static [&'static str] {
        match self {
            AppCategory::Chat => &[
                "slack.exe",
                "discord.exe",
                "whatsapp.exe",
                "whatsapp.root.exe",
                "telegram.exe",
                "ms-teams.exe",
                "teams.exe",
                "signal.exe",
            ],
            AppCategory::Documents => {
                &["outlook.exe", "olk.exe", "winword.exe", "notion.exe", "obsidian.exe", "onenote.exe", "thunderbird.exe", "notepad.exe"]
            }
            AppCategory::Code => {
                &["code.exe", "cursor.exe", "windowsterminal.exe", "zed.exe", "devenv.exe", "powershell.exe", "pwsh.exe", "cmd.exe"]
            }
        }
    }

    pub fn of(app_id: &str) -> Option<AppCategory> {
        let app = app_id.to_lowercase();
        Self::ALL.into_iter().find(|c| c.exes().contains(&app.as_str()))
    }
}

/// Everything the user can set, under the Mac app's names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub onboarded: bool,
    pub paused: bool,
    /// `local`, `cloud`, `filterOnly` or `raw`.
    pub mode: String,
    /// `parakeet` or `whisper`. Parakeet on Windows: it's fast on the CPU,
    /// and Whisper is an optional extra in the build.
    pub speech_engine: String,
    /// `anthropic`, `groq`, `custom` or `fnspeak`.
    pub cloud_provider: String,
    pub cloud_model: String,
    pub cloud_light_model: String,
    #[serde(rename = "customBaseURL")]
    pub custom_base_url: String,
    pub projects_folder: String,
    pub index_contacts: bool,
    pub index_calendar: bool,
    pub history_days: u32,
    pub learn_from_corrections: bool,
    /// Exe name → `ax` (insert straight into the control) or `type`.
    pub insertion_overrides: BTreeMap<String, String>,
    /// `error`, `info` or `debug`.
    pub log_level: String,
    /// Exe names FnSpeak won't listen in.
    pub excluded_apps: Vec<String>,
    pub read_focused_field: bool,
    /// App category → writing style, where it differs from the default.
    pub category_styles: BTreeMap<String, String>,
    /// Exe name → writing style.
    pub style_overrides: BTreeMap<String, String>,
    /// `system`, `light` or `dark`.
    pub appearance: String,
    /// The notification-area icon. The Mac's menu bar item.
    pub show_in_menu_bar: bool,
    pub show_in_dock: bool,
    pub sounds_enabled: bool,
    pub start_sound: String,
    pub stop_sound: String,
    pub sound_volume: f64,
    /// `bottom`, `top`, `left`, `right`, `cursor` or `hidden`.
    pub overlay_position: String,
    /// `small`, `medium` or `large`.
    pub overlay_size: String,
    pub show_pill_when_idle: bool,
    /// One of `HOTKEY_PRESETS`.
    pub hotkey_preset: String,
    /// Keep the hotkey from reaching other apps, so a tap of Right Alt
    /// doesn't open a menu or Win the Start menu. The Mac's "Keep Fn".
    #[serde(alias = "keepFnKey")]
    pub keep_hotkey: bool,
    pub custom_hotkey_key_code: u32,
    pub custom_hotkey_modifiers: u32,
    /// `hold`, `toggle` or `both`.
    pub trigger_style: String,
    pub escape_cancels: bool,
    pub auto_stop_enabled: bool,
    pub auto_stop_seconds: f64,
    /// An input device name; empty is the Windows default.
    pub microphone_id: String,
    pub allow_send_command: bool,
    /// Word pack id → on, as chosen before choices were kept per platform
    /// in word-packs.json. Read once, to bring them over; no longer written.
    pub word_pack_choices: BTreeMap<String, bool>,
    /// File name of the cleanup model in the models folder; empty picks one.
    pub cleanup_model: String,
    /// File name of the fast model for simple dictations; empty is none.
    pub fast_cleanup_model: String,
    /// llama-server.exe, when it isn't next to FnSpeak or in the models folder.
    pub llama_server_path: String,
    pub setup_checklist_hidden: bool,
    pub calendar_prompt_hidden: bool,
    pub settings_tab: String,

    // Notes, meetings and connectors, under the Mac's names. Most
    // connectors aren't on Windows yet; their settings round-trip.
    pub notes_hotkey_key_code: u32,
    pub notes_hotkey_modifiers: u32,
    pub notes_bar_position: String,
    pub notes_auto_listen: bool,
    pub notes_auto_title: bool,
    pub notes_export_folder: String,
    pub save_dictations_as_notes: bool,
    pub dictation_note_min_words: u32,
    /// The Notes page shows the rendered Markdown rather than the text.
    pub notes_preview: bool,
    pub mcp_allow_write: bool,
    pub meeting_auto_detect: bool,
    pub meeting_system_audio: bool,
    pub meeting_ask_title: bool,
    pub meeting_export_folder: String,
    pub meeting_retention_days: u32,
    pub meeting_auto_export: bool,
    pub calendar_append_summary: bool,
    #[serde(rename = "webhookURL")]
    pub webhook_url: String,
    /// Webhook events switched off by name (`note.updated`…); all are on
    /// by default. The secret is kept with the API keys.
    pub webhook_disabled_events: Vec<String>,
    #[serde(rename = "serverURL")]
    pub server_url: String,
    /// The signed-in account, empty when signed out. The token itself is
    /// kept encrypted with the API keys, as `fnspeak`.
    pub account_email: String,
    pub account_user_id: String,
    pub account_token_id: String,
    /// Cleanup was on FnSpeak Cloud when the account was signed out.
    #[serde(rename = "resumeFnSpeakCloudOnSignIn")]
    pub resume_fnspeak_cloud: bool,
    pub sync_enabled: bool,
    pub sync_glossary: bool,
    pub sync_team_snippets: bool,
    pub url_commands_enabled: bool,
    /// Let the iPhone keyboard dictate through this PC. The key is kept
    /// with the API keys.
    pub phone_link_enabled: bool,
    /// The calendars FnSpeak reads, by their private iCalendar addresses.
    /// The addresses themselves are kept encrypted with the API keys.
    pub calendar_feeds: Vec<CalendarFeed>,
    /// Calendars switched off without being removed (the Mac's accounts
    /// switched off on the Connectors page).
    pub calendar_ignored_accounts: Vec<String>,
}

/// A calendar read from its private address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalendarFeed {
    /// Random; names the encrypted address in the Keys folder.
    pub id: String,
    /// `google`, `outlook`, `icloud` or `other`.
    pub service: String,
    /// The calendar's name, from the feed, or what it was called when added.
    pub label: String,
}

impl Settings {
    /// The calendars in use: added and not switched off.
    pub fn calendars_in_use(&self) -> impl Iterator<Item = &CalendarFeed> {
        self.calendar_feeds.iter().filter(|f| !self.calendar_ignored_accounts.contains(&f.id))
    }
}

/// Where FnSpeak Cloud lives, the Mac's `ServerClient.cloudURL`.
pub const CLOUD_URL: &str = "https://cloud.fnspeak.com";

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        let join = |rest: &str| if home.is_empty() { String::new() } else { format!("{home}\\{rest}") };
        Settings {
            onboarded: false,
            paused: false,
            mode: "filterOnly".into(),
            speech_engine: "parakeet".into(),
            cloud_provider: "groq".into(),
            cloud_model: "meta-llama/llama-4-scout-17b-16e-instruct".into(),
            cloud_light_model: "llama-3.1-8b-instant".into(),
            custom_base_url: "http://localhost:11434/v1".into(),
            projects_folder: join("Projects"),
            index_contacts: true,
            index_calendar: true,
            history_days: 30,
            learn_from_corrections: true,
            insertion_overrides: BTreeMap::new(),
            log_level: "info".into(),
            excluded_apps: Vec::new(),
            read_focused_field: true,
            category_styles: BTreeMap::new(),
            style_overrides: BTreeMap::new(),
            appearance: "system".into(),
            show_in_menu_bar: true,
            show_in_dock: false,
            sounds_enabled: true,
            start_sound: DEFAULT_START_SOUND.into(),
            stop_sound: DEFAULT_STOP_SOUND.into(),
            sound_volume: 0.35,
            overlay_position: "bottom".into(),
            overlay_size: "medium".into(),
            show_pill_when_idle: true,
            hotkey_preset: "rightCtrl".into(),
            keep_hotkey: true,
            custom_hotkey_key_code: vk::SPACE,
            custom_hotkey_modifiers: mods::CTRL | mods::ALT,
            trigger_style: "both".into(),
            escape_cancels: true,
            auto_stop_enabled: false,
            auto_stop_seconds: 3.0,
            microphone_id: String::new(),
            allow_send_command: false,
            word_pack_choices: BTreeMap::new(),
            cleanup_model: String::new(),
            fast_cleanup_model: String::new(),
            llama_server_path: String::new(),
            setup_checklist_hidden: false,
            calendar_prompt_hidden: false,
            settings_tab: "general".into(),
            notes_hotkey_key_code: vk::SPACE,
            notes_hotkey_modifiers: mods::CTRL | mods::ALT,
            notes_bar_position: "pill".into(),
            notes_auto_listen: true,
            notes_auto_title: true,
            notes_export_folder: String::new(),
            save_dictations_as_notes: false,
            dictation_note_min_words: 40,
            notes_preview: false,
            mcp_allow_write: false,
            meeting_auto_detect: true,
            meeting_system_audio: true,
            meeting_ask_title: false,
            meeting_export_folder: join("Documents"),
            meeting_retention_days: 0,
            meeting_auto_export: false,
            calendar_append_summary: false,
            webhook_url: String::new(),
            webhook_disabled_events: Vec::new(),
            server_url: CLOUD_URL.into(),
            account_email: String::new(),
            account_user_id: String::new(),
            account_token_id: String::new(),
            resume_fnspeak_cloud: false,
            sync_enabled: false,
            sync_glossary: true,
            sync_team_snippets: true,
            url_commands_enabled: true,
            phone_link_enabled: false,
            calendar_feeds: Vec::new(),
            calendar_ignored_accounts: Vec::new(),
        }
    }
}

/// Sounds from Windows' own Media folder, in place of the Mac's system sounds.
pub const SOUNDS: &[&str] = &[
    "Speech On",
    "Speech Off",
    "Speech Sleep",
    "Windows Navigation Start",
    "Windows Menu Command",
    "Windows Ding",
    "Windows Notify",
    "Windows Balloon",
    "Windows Pop-up Blocked",
    "Windows Information Bar",
];
pub const NO_SOUND: &str = "None";
pub const DEFAULT_START_SOUND: &str = "Speech On";
pub const DEFAULT_STOP_SOUND: &str = "Speech Off";

impl Settings {
    /// The settings on disk, or the defaults when there are none. A file
    /// that doesn't parse is kept aside rather than overwritten, so a
    /// hand edit gone wrong isn't silently lost.
    pub fn load(path: &Path) -> Settings {
        let Ok(text) = std::fs::read_to_string(path) else { return Settings::default() };
        match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.broken"));
                Settings::default()
            }
        }
    }

    /// Write to a temporary file and move it into place, so the tray never
    /// reads a half-written file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, path)
    }

    pub fn custom_hotkey(&self) -> Hotkey {
        Hotkey { vk: self.custom_hotkey_key_code, modifiers: self.custom_hotkey_modifiers & mods::ALL }
    }

    pub fn set_custom_hotkey(&mut self, key: Hotkey) {
        self.custom_hotkey_key_code = key.vk;
        self.custom_hotkey_modifiers = key.modifiers;
    }

    /// The key that starts dictation.
    pub fn hotkey(&self) -> Hotkey {
        match self.hotkey_preset.as_str() {
            "rightAlt" => Hotkey::RIGHT_ALT,
            "ctrlWin" => Hotkey::CTRL_WIN,
            "controlSpace" => Hotkey::CONTROL_SPACE,
            "custom" => self.custom_hotkey(),
            _ => Hotkey::RIGHT_CTRL,
        }
    }

    /// The shortcut that opens the notes bar.
    pub fn notes_hotkey(&self) -> Hotkey {
        Hotkey { vk: self.notes_hotkey_key_code, modifiers: self.notes_hotkey_modifiers & mods::ALL }
    }

    pub fn set_notes_hotkey(&mut self, key: Hotkey) {
        self.notes_hotkey_key_code = key.vk;
        self.notes_hotkey_modifiers = key.modifiers;
    }

    /// The notes shortcut is the dictation hotkey too, so it can't open the
    /// bar (NotesController.conflict on the Mac).
    pub fn notes_hotkey_conflicts(&self) -> bool {
        self.notes_hotkey() == self.hotkey()
    }

    pub fn category_style(&self, category: AppCategory) -> String {
        self.category_styles.get(category.key()).cloned().unwrap_or_else(|| category.default_style().into())
    }

    /// The style for text going into this app, if it has a category or an override.
    pub fn writing_style(&self, app_id: &str) -> Option<String> {
        let key = app_id.to_lowercase();
        if let Some(style) = self.style_overrides.iter().find(|(k, _)| k.to_lowercase() == key).map(|(_, v)| v.clone()) {
            return Some(style);
        }
        AppCategory::of(app_id).map(|c| self.category_style(c))
    }

    pub fn is_excluded(&self, app_id: &str) -> bool {
        self.excluded_apps.iter().any(|a| a.eq_ignore_ascii_case(app_id))
    }

    pub fn insertion_override(&self, app_id: &str) -> Option<&str> {
        self.insertion_overrides.iter().find(|(k, _)| k.eq_ignore_ascii_case(app_id)).map(|(_, v)| v.as_str())
    }

    /// Sensible model defaults when switching providers, as on the Mac.
    pub fn apply_provider_defaults(&mut self) {
        match self.cloud_provider.as_str() {
            "anthropic" => {
                self.cloud_model = "claude-haiku-5-5".into();
                self.cloud_light_model = "claude-haiku-5-5".into();
            }
            "groq" => {
                self.cloud_model = "meta-llama/llama-4-scout-17b-16e-instruct".into();
                self.cloud_light_model = "llama-3.1-8b-instant".into();
            }
            "fnspeak" => {
                self.cloud_model = "fnspeak".into();
                self.cloud_light_model = String::new();
            }
            _ => {}
        }
    }
}

pub fn cloud_provider_label(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "Anthropic (Claude)",
        "groq" => "Groq",
        "custom" => "Other OpenAI-compatible",
        _ => "FnSpeak Cloud",
    }
}

pub fn mode_label(mode: &str) -> &'static str {
    match mode {
        "local" => "Local cleanup",
        "cloud" => "Cloud cleanup",
        "raw" => "Raw",
        _ => "Filter only",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_fills_in_missing_fields() {
        let dir = std::env::temp_dir().join(format!("fnspeak-settings-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut s = Settings { hotkey_preset: "custom".into(), mode: "cloud".into(), ..Default::default() };
        s.set_custom_hotkey(Hotkey { vk: 0x7C, modifiers: 0 });
        s.word_pack_choices.insert("phone-apps".into(), false);
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        assert_eq!(s.hotkey(), Hotkey { vk: 0x7C, modifiers: 0 });

        // A file with only some keys, under the Mac's names, still loads.
        std::fs::write(&path, r#"{"onboarded": true, "hotkeyPreset": "rightAlt", "keepFnKey": false, "customBaseURL": "http://x"}"#)
            .unwrap();
        let old = Settings::load(&path);
        assert!(old.onboarded);
        assert_eq!(old.hotkey(), Hotkey::RIGHT_ALT);
        assert!(!old.keep_hotkey);
        assert_eq!(old.custom_base_url, "http://x");
        assert_eq!(old.history_days, 30);
        assert_eq!(old.mode, "filterOnly");

        // A broken file is moved aside and the defaults are used.
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(dir.join("settings.json.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_keys_and_checks_them() {
        assert_eq!(Hotkey::RIGHT_CTRL.display_name(), "Right Ctrl");
        assert_eq!(Hotkey::CTRL_WIN.display_name(), "Ctrl+Win");
        assert_eq!(Hotkey::CONTROL_SPACE.display_name(), "Ctrl+Space");
        assert_eq!(Hotkey { vk: 0x7C, modifiers: 0 }.display_name(), "F13");
        assert!(Hotkey::RIGHT_CTRL.is_modifier_only());
        assert!(!Hotkey::CTRL_WIN.is_modifier_only());
        assert!(Hotkey::problem(0x41, 0).is_some());
        assert!(Hotkey::problem(0x56, mods::CTRL).is_some());
        assert!(Hotkey::problem(0x7C, 0).is_none());
        assert!(Hotkey::problem(vk::SPACE, mods::CTRL | mods::ALT).is_none());
    }

    #[test]
    fn keeps_the_notes_shortcut_apart_from_dictation() {
        let mut s = Settings::default();
        assert_eq!(s.notes_hotkey(), Hotkey { vk: vk::SPACE, modifiers: mods::CTRL | mods::ALT });
        assert!(!s.notes_hotkey_conflicts());
        // The default custom dictation key is Ctrl+Alt+Space too.
        s.hotkey_preset = "custom".into();
        assert!(s.notes_hotkey_conflicts());
        s.set_notes_hotkey(Hotkey { vk: 0x4E, modifiers: mods::CTRL | mods::SHIFT });
        assert!(!s.notes_hotkey_conflicts());
        s.hotkey_preset = "controlSpace".into();
        s.set_notes_hotkey(Hotkey::CONTROL_SPACE);
        assert!(s.notes_hotkey_conflicts());
    }

    #[test]
    fn maps_modifiers_for_register_hotkey() {
        assert_eq!(Hotkey { vk: vk::SPACE, modifiers: mods::CTRL | mods::ALT }.register_modifiers(), 0x3);
        assert_eq!(Hotkey { vk: 0x4E, modifiers: mods::CTRL }.register_modifiers(), 0x2);
        assert_eq!(Hotkey { vk: 0x4E, modifiers: mods::ALT | mods::SHIFT | mods::WIN }.register_modifiers(), 0xD);
        assert_eq!(Hotkey { vk: 0x7C, modifiers: 0 }.register_modifiers(), 0);
    }

    #[test]
    fn styles_by_category_and_override() {
        let mut s = Settings::default();
        assert_eq!(s.writing_style("Slack.exe").as_deref(), Some("casual"));
        assert_eq!(s.writing_style("unknown.exe"), None);
        s.category_styles.insert("chat".into(), "prose".into());
        assert_eq!(s.writing_style("slack.exe").as_deref(), Some("prose"));
        s.style_overrides.insert("slack.exe".into(), "code".into());
        assert_eq!(s.writing_style("SLACK.EXE").as_deref(), Some("code"));
    }
}
