// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The surface the native shells talk to. Swift bindings are generated with
//! `uniffi-bindgen` (see `scripts/build-mac.sh`). The Windows app is Rust and
//! uses this crate directly as a library.

use fnspeak_core::apps::AppKnowledge;
use fnspeak_core::cleanup::{AnthropicCleaner, Cleaner, FnSpeakCleaner, LocalCleaner, LocalConfig, OpenAiCompatCleaner, RoutedCleaner};
use fnspeak_core::context::Style;
use fnspeak_core::history::History;
use fnspeak_core::hosted::{HostedConfig, HostedSpeech};
use fnspeak_core::meeting::{self as live, MeetingSession, PipelineTranscriber, SegmentListener, VadConfig};
use fnspeak_core::notes::{self, NotesStore};
use fnspeak_core::pipeline::{DictationSession, Privacy, SpeechWatch};
use fnspeak_core::snippets::{self, SnippetError, SnippetSource, SnippetStore};
use fnspeak_core::stt::{FixedTranscript, SttEngine};
use fnspeak_core::summary;
use fnspeak_core::tier::HardwareInfo;
use fnspeak_core::vocab::{self, VocabIndex, WordPacks};
use fnspeak_core::{CleanupMode, DictationContext, DictationResult, Pipeline};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

uniffi::setup_scaffolding!();

pub mod lists;
// The developer build's capture of each dictation's steps; not in customer builds.
#[cfg(feature = "capture")]
mod capture;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FnSpeakError {
    #[error("{0}")]
    Setup(String),
    #[error("{0}")]
    Dictation(String),
    #[error("{0}")]
    Storage(String),
    #[error("{0}")]
    Meeting(String),
    /// A dictation or meeting needed a speech model on this computer and
    /// there isn't one (the engine was started with
    /// `SpeechEngine::CloudOnly`). Carries why FnSpeak Cloud couldn't do it
    /// instead: a `HostedError::code` such as `offline`, `timeout` or
    /// `not_on_plan`; `no_cloud` when Cloud isn't in use or signed in; or
    /// `meeting` for a meeting, which is only ever transcribed here.
    #[error("no speech model on this computer, and FnSpeak Cloud couldn't take it: {0}")]
    NeedsSpeechModel(String),
}

fn setup_err(e: impl std::fmt::Display) -> FnSpeakError {
    FnSpeakError::Setup(e.to_string())
}

fn storage_err(e: impl std::fmt::Display) -> FnSpeakError {
    FnSpeakError::Storage(e.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum Mode {
    Local,
    Cloud,
    FilterOnly,
    Raw,
}

impl From<Mode> for CleanupMode {
    fn from(m: Mode) -> Self {
        match m {
            Mode::Local => CleanupMode::Local,
            Mode::Cloud => CleanupMode::Cloud,
            Mode::FilterOnly => CleanupMode::FilterOnly,
            Mode::Raw => CleanupMode::Raw,
        }
    }
}

impl From<CleanupMode> for Mode {
    fn from(m: CleanupMode) -> Self {
        match m {
            CleanupMode::Local => Mode::Local,
            CleanupMode::Cloud => Mode::Cloud,
            CleanupMode::FilterOnly => Mode::FilterOnly,
            CleanupMode::Raw => Mode::Raw,
        }
    }
}

#[derive(Clone, Debug, uniffi::Enum)]
pub enum SpeechEngine {
    Whisper {
        model_path: String,
    },
    Parakeet {
        model_dir: String,
    },
    /// No speech model on this computer: dictations only go through FnSpeak
    /// Cloud (`set_cloud_dictation`). When Cloud can't take one, it fails
    /// with `FnSpeakError::NeedsSpeechModel` instead of falling back.
    /// `set_speech_engine` adds a model later without a restart.
    CloudOnly,
}

#[derive(Clone, Debug, uniffi::Enum)]
pub enum CloudProvider {
    Anthropic,
    /// Groq, OpenRouter, OpenAI, Ollama, LM Studio.
    OpenAiCompatible {
        base_url: String,
    },
    /// A FnSpeak server's API root (`…/v1`), with the account token as
    /// the key. Cleanup and meeting summaries both run on the server.
    FnSpeak {
        base_url: String,
    },
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct CloudConfig {
    pub provider: CloudProvider,
    pub api_key: Option<String>,
    /// Model for dictations with self-corrections.
    pub model: String,
    /// Cheaper model for everything else; same as `model` when unset.
    pub light_model: Option<String>,
}

/// FnSpeak Cloud dictation: speech and cleanup both on the speech host.
#[derive(Clone, Debug, uniffi::Record)]
pub struct CloudDictation {
    /// The FnSpeak server the account is on, e.g. `https://cloud.fnspeak.com`.
    /// It hands out passes and says where the speech host is.
    pub server_url: String,
    /// The account's API token.
    pub token: String,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct LocalModel {
    /// The `llama-server` binary, bundled in the Mac app; chosen by the user on Windows.
    pub server_binary: String,
    /// GGUF cleanup model.
    pub model_path: String,
    /// A smaller, faster GGUF for dictations without self-corrections. Runs
    /// as a second server; unset or the same as `model_path` means one model
    /// does everything.
    pub light_model_path: Option<String>,
    /// A general-purpose GGUF for meeting summaries, when `model_path` is a
    /// model trained only for cleanup, which can't write one. Started for
    /// each summary and stopped after it.
    pub summary_model_path: Option<String>,
    /// `model_path` is a model trained only for cleanup: it tidies text but
    /// can't write a summary.
    pub cleanup_only: bool,
}

/// What writes meeting summaries.
#[derive(Clone, Debug)]
enum SummaryModel {
    /// Whatever cleanup uses.
    Cleanup,
    /// Its own server, on this binary and model.
    Separate(String, String),
    /// Nothing on this Mac can: the cleanup model is cleanup-only and
    /// there's no general one.
    Missing,
}

impl LocalModel {
    /// The server and model to summarize with, when it isn't the cleanup model.
    fn summary(&self) -> Option<(String, String)> {
        let model = self.summary_model_path.as_deref().filter(|m| !m.is_empty() && *m != self.model_path)?;
        Some((self.server_binary.clone(), model.to_string()))
    }
}

/// Room for a fair stretch of transcript at a time; the summary server only
/// lives as long as the summary.
const SUMMARY_CONTEXT_TOKENS: u32 = 8192;

/// One past dictation. Text only; audio is never kept.
#[derive(Clone, Debug, uniffi::Record)]
pub struct HistoryEntry {
    pub id: i64,
    /// Unix seconds.
    pub created_at: i64,
    pub app_id: String,
    pub raw: String,
    pub text: String,
    /// How long the speaker talked, in milliseconds.
    pub spoken_ms: i64,
}

/// Totals for the home screen.
#[derive(Clone, Debug, uniffi::Record)]
pub struct HistoryStats {
    pub dictations: i64,
    pub words: i64,
    pub spoken_ms: i64,
    /// Since the `since` passed to `history_stats`.
    pub recent_dictations: i64,
    pub recent_words: i64,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct EngineConfig {
    /// Where the vocabulary, history and notes databases live.
    pub data_dir: String,
    pub speech: SpeechEngine,
    pub mode: Mode,
    pub local: Option<LocalModel>,
    pub cloud: Option<CloudConfig>,
    /// Where the speaker-embedding model (a sherpa-onnx `.onnx`) is, or
    /// will be once it's downloaded. Checked each time a meeting starts:
    /// with the file there, far-side voices are told apart; without it they
    /// are all "others".
    pub speaker_model: Option<String>,
}

/// How the cleanup model should write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum WritingStyle {
    /// Chat: relaxed, light punctuation.
    Casual,
    /// Work documents: full sentences and paragraphs.
    Professional,
    /// Mail: greeting and sign-off on lines of their own.
    Email,
    /// Editors and terminals: identifiers and symbols kept exactly.
    Code,
    /// Notes: terse lines and "- " bullets.
    Notes,
}

impl From<WritingStyle> for Style {
    fn from(s: WritingStyle) -> Self {
        match s {
            WritingStyle::Casual => Style::Casual,
            WritingStyle::Professional => Style::Professional,
            WritingStyle::Email => Style::Email,
            WritingStyle::Code => Style::Code,
            WritingStyle::Notes => Style::Notes,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Context {
    pub app_id: String,
    pub app_name: String,
    pub window_title: String,
    pub url: Option<String>,
    pub text_before: String,
    /// The style chosen in settings for this app. None lets the core pick
    /// one from the app id and URL.
    #[uniffi(default)]
    pub style: Option<WritingStyle>,
    /// Text after the cursor (after the selection, if any). A short
    /// stretch is plenty; only its start is used.
    #[uniffi(default)]
    pub text_after: String,
    /// What FnSpeak typed last, only when the shell knows the cursor is
    /// in the same app and field it went into. The core checks the rest:
    /// that `text_before` still ends with it and that it's recent.
    #[uniffi(default)]
    pub last_insert: Option<LastInsert>,
    /// Capitalised words seen on screen around the focused field, nearest
    /// first, when the shell reads the field. Used to spell names already
    /// on screen right in this dictation; never stored, and not sent to
    /// FnSpeak Cloud.
    #[uniffi(default)]
    pub screen_names: Vec<String>,
    /// Said into a password field or while an app held secure input: the
    /// text comes back to be typed, but nothing of it is kept (no history,
    /// no vocabulary usage).
    #[uniffi(default)]
    pub secure: bool,
    /// With `secure`: the app didn't say whether it's a password field, so
    /// it's only suspected. Kept nowhere all the same, but with no speech
    /// model here it may go to FnSpeak Cloud, marked private.
    #[uniffi(default)]
    pub secure_unsure: bool,
}

/// A dictation the shell typed, for carrying it on in the next one.
#[derive(Clone, Debug, uniffi::Record)]
pub struct LastInsert {
    /// Exactly what was typed (`Dictation::insert`).
    pub text: String,
    /// Milliseconds since it was typed.
    pub age_ms: u64,
}

/// Hand the dictation's on-screen names to the vocabulary, or clear the
/// last dictation's. They stay on this computer: a dictation whose speech
/// or cleanup goes to a server (FnSpeak Cloud, the user's own key) gets
/// none, since the vocabulary goes with the request.
/// What a running dictation turned out to be, said after it began.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DictationPrivacy {
    /// Not near a password after all.
    Ordinary,
    /// The app didn't say whether it's a password field.
    Unsure,
    /// Secure input, or the app said it's a password field.
    Known,
}

#[cfg(feature = "capture")]
fn capture_epoch() -> u64 {
    capture::current_epoch()
}

#[cfg(not(feature = "capture"))]
fn capture_epoch() -> u64 {
    0
}

/// Run `work` with what the capture tap notes filed under `epoch`.
fn with_capture_epoch<T>(epoch: u64, work: impl FnOnce() -> T) -> T {
    #[cfg(feature = "capture")]
    return capture::with_epoch(epoch, work);
    #[cfg(not(feature = "capture"))]
    {
        let _ = epoch;
        work()
    }
}

/// The core's context for a dictation, and whether it's known private and so
/// only ever done here. One only suspected private (`secure_unsure`) may go
/// to FnSpeak Cloud, marked private, when there's no speech model here.
fn dictation_context(context: Context, local_speech: bool) -> (DictationContext, bool) {
    let may_use_host = context.secure && context.secure_unsure && !local_speech;
    let local_only = context.secure && !may_use_host;
    let mut ctx = DictationContext::from(context);
    ctx.secure_may_use_host = may_use_host;
    (ctx, local_only)
}

fn note_screen_names(p: &mut Pipeline, context: &Context) {
    let remote = p.uses_host() || p.mode == CleanupMode::Cloud;
    let names = if remote { &[][..] } else { &context.screen_names[..] };
    p.vocab.set_screen_names(names);
}

impl From<Context> for DictationContext {
    fn from(c: Context) -> Self {
        DictationContext {
            app_id: c.app_id,
            app_name: c.app_name,
            window_title: c.window_title,
            url: c.url,
            text_before: c.text_before,
            text_after: c.text_after,
            last_insert: c.last_insert.map(|l| fnspeak_core::context::LastInsert { text: l.text, age_ms: l.age_ms }),
            style: c.style.map(Style::from),
            secure: c.secure,
            secure_may_use_host: false,
        }
    }
}

/// How the field ends before the cursor and starts after it, as kinds of
/// character only, never the text (`before: ends ".", after: starts
/// lower`). For the log.
#[uniffi::export]
pub fn describe_cursor(text_before: String, text_after: String) -> String {
    fnspeak_core::cursor::describe(&text_before, &text_after)
}

/// App knowledge as the settings window shows it.
#[derive(Clone, Debug, uniffi::Record)]
pub struct AppKnowledgeStatus {
    pub enabled: bool,
    /// Where the user's own family files go.
    pub folder: String,
    /// Families in use, built-in and the user's.
    pub families: u32,
    /// How many of those the user added or changed.
    pub custom: u32,
    /// Files that couldn't be read, each with the reason.
    pub errors: Vec<String>,
}

const APPS_OFF: &str = ".off";

fn apps_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("Apps")
}

/// The built-in families plus the user's, with a note on the format left in
/// their folder.
fn load_app_knowledge(data_dir: &std::path::Path) -> AppKnowledge {
    let dir = apps_dir(data_dir);
    if std::fs::create_dir_all(&dir).is_ok() {
        // Rewritten each launch so it describes this version's format.
        let _ = std::fs::write(dir.join("README.md"), fnspeak_core::apps::README);
    }
    let mut apps = AppKnowledge::with_user_dir(&dir);
    apps.enabled = !dir.join(APPS_OFF).exists();
    for error in &apps.errors {
        eprintln!("fnspeak: skipped an app family file: {error}");
    }
    apps
}

fn app_knowledge_status(apps: &AppKnowledge, data_dir: &std::path::Path) -> AppKnowledgeStatus {
    AppKnowledgeStatus {
        enabled: apps.enabled,
        folder: apps_dir(data_dir).to_string_lossy().into_owned(),
        families: apps.families().len() as u32,
        custom: apps.custom_files as u32,
        errors: apps.errors.clone(),
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Dictation {
    pub raw: String,
    pub text: String,
    /// What to insert at the cursor, line breaks from "new line" included.
    pub insert: String,
    /// Characters right before the cursor to delete first: 1 when the full
    /// stop that ended the last dictation becomes a comma (the comma opens
    /// `insert`), otherwise 0.
    pub delete_before: u32,
    /// The dictation ended with "send it": press Return after inserting.
    /// Only ever true after `set_send_command(true)`.
    pub press_enter: bool,
    pub mode: Mode,
    pub cleaner: Option<String>,
    pub fallback_reason: Option<String>,
    /// How many snippets were expanded in `insert`. The app doesn't learn
    /// spellings from edits to such an insert.
    pub expanded_snippets: u32,
    /// The text was already clean, so the cleanup model wasn't asked.
    pub skipped_cleanup: bool,
    /// Set for FnSpeak Cloud but dictated on this Mac, and why: `signed_out`,
    /// `sign_in_expired`, `not_on_plan`, `no_host`, `pass_refused`,
    /// `offline`, `timeout`, `host_error` or `bad_answer`.
    pub cloud_fallback: Option<String>,
    /// Speech-to-text after the recording ended, what the user waited for.
    /// For a cloud dictation, the round trip to the speech host.
    pub stt_ms: u64,
    /// Speech-to-text that ran while still recording (sessions only).
    pub stt_live_ms: u64,
    pub cleanup_ms: u64,
    pub total_ms: u64,
    /// Sentences cleaned while the user talked and used as they were; 0 when
    /// the whole dictation was cleaned at release.
    pub parts_reused: u32,
    /// How the clip measured against the silence check, for the log: levels
    /// only, never what was said. Empty when it wasn't measured.
    pub sound_check: String,
    /// Vocabulary terms the speech model was prompted with, -1 if it wasn't run.
    pub prompt_terms: i32,
    /// The speech model's own guess that there was no speech (0 to 1), the
    /// highest across the clip's pieces; -1 if it wasn't run or can't tell.
    pub no_speech: f32,
}

impl From<DictationResult> for Dictation {
    fn from(r: DictationResult) -> Self {
        #[cfg(feature = "capture")]
        capture::note_result(&r);
        Dictation {
            raw: r.raw,
            text: r.text,
            insert: r.insert,
            delete_before: r.delete_before,
            press_enter: r.press_enter,
            mode: r.mode.into(),
            cleaner: r.cleaner,
            fallback_reason: r.fallback_reason,
            expanded_snippets: r.expanded_snippets,
            skipped_cleanup: r.skipped_cleanup,
            cloud_fallback: r.cloud_fallback,
            stt_ms: r.timings.stt_ms,
            stt_live_ms: r.timings.stt_live_ms,
            cleanup_ms: r.timings.cleanup_ms,
            total_ms: r.timings.total_ms,
            parts_reused: r.timings.parts_reused,
            sound_check: r.sound.map(|s| s.to_string()).unwrap_or_default(),
            prompt_terms: r.prompt_terms.map_or(-1, |n| n as i32),
            no_speech: r.no_speech.unwrap_or(-1.0),
        }
    }
}

/// The words a dictation has heard so far, for showing while the speaker
/// talks. Never typed anywhere: only the finished dictation is.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct LiveText {
    /// Settled: these won't change.
    pub settled: String,
    /// Still being worked on: redone if the speaker carries on. Show dimmed.
    pub pending: String,
}

impl From<fnspeak_core::pipeline::LiveText> for LiveText {
    fn from(t: fnspeak_core::pipeline::LiveText) -> Self {
        LiveText { settled: t.settled, pending: t.pending }
    }
}

fn dictation_err(e: impl std::fmt::Display) -> FnSpeakError {
    FnSpeakError::Dictation(e.to_string())
}

#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum TermSource {
    Project,
    Contact,
    Calendar,
    User,
    Correction,
    Learned,
    /// The shared glossary of the user's teams on a FnSpeak server.
    Team,
}

impl From<TermSource> for vocab::Source {
    fn from(s: TermSource) -> Self {
        match s {
            TermSource::Project => vocab::Source::Project,
            TermSource::Contact => vocab::Source::Contact,
            TermSource::Calendar => vocab::Source::Calendar,
            TermSource::User => vocab::Source::User,
            TermSource::Correction => vocab::Source::Correction,
            TermSource::Learned => vocab::Source::Learned,
            TermSource::Team => vocab::Source::Team,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct LearnedCorrection {
    /// What FnSpeak wrote, lowercased. Pass back to `forget_correction`.
    pub heard: String,
    /// The user's spelling, now applied to new dictations.
    pub corrected: String,
}

/// What came of a fix the user made to a dictated word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FixOutcome {
    /// Written the user's way from now on.
    Learned,
    /// Remembered. One more fix the same way and it's learned.
    NeedsAnother,
    /// Both spellings are real words that sound the same ("Mike" and
    /// "mic"), so no rule is made: the cleanup model picks by the sentence.
    SoundAlike,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Fix {
    /// What FnSpeak wrote, lowercased.
    pub heard: String,
    pub corrected: String,
    pub outcome: FixOutcome,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Term {
    pub text: String,
    pub source: String,
    pub hits: i64,
}

/// Which packs `load_word_packs` keeps: a pack can name its platforms.
const PACK_PLATFORM: &str = if cfg!(target_os = "ios") {
    "ios"
} else if cfg!(windows) {
    "windows"
} else {
    "macos"
};

/// A word pack: a shared list of known names (apps, brands) that misheard
/// spellings are corrected against. See `wordpacks/README.md`.
#[derive(Clone, Debug, uniffi::Record)]
pub struct WordPackInfo {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub version: String,
    /// How many names it knows.
    pub entries: u32,
    pub enabled: bool,
    pub default_enabled: bool,
}

/// The platform this build is: `macos`, `ios` or `windows`. Its column of
/// the word pack matrix is the one applied here.
/// Whether the computer has any network at all. While it has none,
/// FnSpeak Cloud dictations go to this computer at once (reason `offline`)
/// instead of waiting out the connection timeouts. A slow network is not
/// "none": leave this true for that. Never called, it stays true.
#[uniffi::export]
pub fn set_network_available(available: bool) {
    fnspeak_core::hosted::set_network_down(!available);
}

#[uniffi::export]
pub fn word_pack_platform() -> String {
    PACK_PLATFORM.into()
}

/// What one cell of the word pack matrix shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum WordPackCell {
    /// The pack doesn't apply to that platform: show a dash.
    NotApplicable,
    /// Nobody has chosen; the pack's own default.
    Default {
        enabled: bool,
    },
    Chosen {
        enabled: bool,
    },
}

impl From<vocab::pack_choices::Cell> for WordPackCell {
    fn from(c: vocab::pack_choices::Cell) -> Self {
        use vocab::pack_choices::Cell;
        match c {
            Cell::NotApplicable => WordPackCell::NotApplicable,
            Cell::Default(enabled) => WordPackCell::Default { enabled },
            Cell::Chosen(enabled) => WordPackCell::Chosen { enabled },
        }
    }
}

/// A pack's row in the matrix: one cell per platform.
#[derive(Clone, Debug, uniffi::Record)]
pub struct WordPackRow {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub entries: u32,
    pub macos: WordPackCell,
    pub ios: WordPackCell,
    pub windows: WordPackCell,
}

/// Which word packs are on for each platform, kept in a JSON file and
/// synced through the account. See fnspeak-core's vocab/pack_choices.rs.
/// Every call reads the file and writes it back if it changed.
#[derive(uniffi::Object)]
pub struct WordPackMatrix {
    path: PathBuf,
}

#[uniffi::export]
impl WordPackMatrix {
    #[uniffi::constructor]
    pub fn new(path: String) -> Arc<Self> {
        Arc::new(WordPackMatrix { path: PathBuf::from(path) })
    }

    /// Every pack in `dir`, whichever platforms it's for, with its cells.
    pub fn rows(&self, dir: String) -> Result<Vec<WordPackRow>, FnSpeakError> {
        let (packs, _) = vocab::WordPack::load_dir(Path::new(&dir)).map_err(storage_err)?;
        let matrix = vocab::PackMatrix::load(&self.path);
        Ok(packs
            .iter()
            .map(|p| {
                let [macos, ios, windows] = matrix.row(p).map(WordPackCell::from);
                WordPackRow {
                    id: p.id.clone(),
                    title: p.title.clone(),
                    summary: p.description.clone(),
                    entries: p.entries.len() as u32,
                    macos,
                    ios,
                    windows,
                }
            })
            .collect())
    }

    /// Turn a pack on or off for a platform: this one or another.
    pub fn set(&self, pack_id: String, platform: String, enabled: bool) -> Result<(), FnSpeakError> {
        vocab::PackMatrix::update(&self.path, |m| {
            m.set(&pack_id, &platform, enabled, now_ms());
        })
        .map_err(storage_err)
    }

    /// Pack id → on for this platform's choices, for `load_word_packs`.
    pub fn overrides(&self) -> HashMap<String, bool> {
        vocab::PackMatrix::load(&self.path).overrides(PACK_PLATFORM)
    }

    /// Bring the choices this device made before the matrix into its own
    /// column, the first time only. True if anything changed.
    pub fn migrate(&self, old: HashMap<String, bool>) -> Result<bool, FnSpeakError> {
        vocab::PackMatrix::update(&self.path, |m| m.migrate(PACK_PLATFORM, old)).map_err(storage_err)
    }

    /// Merge the server's answer to `GET` or `POST /v1/word-pack-choices`
    /// for `account` (`server|user id`). Returns the body to `POST` when
    /// the server is missing some of this device's choices.
    pub fn merge_remote(&self, account: String, json: String) -> Result<Option<String>, FnSpeakError> {
        let remote = vocab::pack_choices::parse_remote(&json).map_err(storage_err)?;
        let push = vocab::PackMatrix::update(&self.path, |m| {
            m.adopt_account(&account, PACK_PLATFORM);
            m.merge(&remote)
        })
        .map_err(storage_err)?;
        Ok((!push.is_empty()).then(|| vocab::pack_choices::push_body(&push)))
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Hardware {
    pub total_memory_gb: f64,
    pub apple_silicon: bool,
    pub gpu_memory_gb: Option<f64>,
    pub recommended_mode: Mode,
}

/// First-run hardware check. The shell can add GPU memory on Windows and
/// call `recommended_mode_for` again.
#[uniffi::export]
pub fn detect_hardware() -> Hardware {
    let hw = HardwareInfo::detect();
    Hardware {
        total_memory_gb: hw.total_memory_gb,
        apple_silicon: hw.apple_silicon,
        gpu_memory_gb: hw.gpu_memory_gb,
        recommended_mode: hw.default_cleanup_mode().into(),
    }
}

#[uniffi::export]
pub fn recommended_mode_for(
    total_memory_gb: f64,
    apple_silicon: bool,
    gpu_memory_gb: Option<f64>,
    measured_tokens_per_sec: Option<f64>,
) -> Mode {
    HardwareInfo { total_memory_gb, apple_silicon, gpu_memory_gb, measured_tokens_per_sec }.default_cleanup_mode().into()
}

/// Terms from a projects folder (project, package and README names).
#[uniffi::export]
pub fn scan_projects(root: String) -> Result<Vec<String>, FnSpeakError> {
    vocab::projects::index_projects(Path::new(&root)).map_err(storage_err)
}

/// A transcript with the spoken commands taken off its end.
#[derive(Clone, Debug, uniffi::Record)]
pub struct SpokenSplit {
    /// What was said before the commands.
    pub text: String,
    /// Line breaks asked for with "new line" and "new paragraph".
    pub breaks: String,
    /// "send it" was said, and `send` was on.
    pub press_enter: bool,
}

/// The names a meeting's participants go by in its transcript, for a
/// picker that names a speaker: first names, or full names where two
/// people share one. The same names automatic naming uses.
#[uniffi::export]
pub fn speaker_name_choices(participants: Vec<String>) -> Vec<String> {
    fnspeak_core::speaker_names::candidates(&participants).into_iter().map(|c| c.name).collect()
}

/// Take "scratch that", "new line" and friends off the end of a transcript,
/// the way a dictation does. `send` turns "send it" into a command too.
#[uniffi::export]
pub fn split_spoken_commands(text: String, send: bool) -> SpokenSplit {
    let (text, trailing) = fnspeak_core::commands::split_trailing(&text, send);
    SpokenSplit { text, breaks: trailing.breaks, press_enter: trailing.press_enter }
}

/// Text ready for the cursor, from `FnSpeakEngine::fit_text`.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FittedText {
    /// What to insert: snippets expanded, spacing and the first capital
    /// adjusted to the text before the cursor.
    pub insert: String,
    /// Characters right before the cursor to delete before typing
    /// `insert`, as `Dictation::delete_before`.
    pub delete_before: u32,
    /// The triggers of the snippets that were expanded, in order.
    pub snippet_triggers: Vec<String>,
}

/// Why `trigger` breaks the snippet trigger rules that need no store (length,
/// two words, not a command, not an everyday phrase), or nil if it passes.
#[uniffi::export]
pub fn check_snippet_trigger(trigger: String) -> Option<String> {
    fnspeak_core::snippets::check_trigger(&trigger).err().map(|e| e.to_string())
}

struct Recording {
    watch: Arc<SpeechWatch>,
    work: Mutex<Option<(DictationSession, Pipeline, bool)>>,
    /// Known private when it began: only ever done on this computer.
    local_only: bool,
    /// The capture tap's dictation number at the start: what this one
    /// notes is filed under it (developer builds; 0 otherwise).
    epoch: u64,
}

#[derive(uniffi::Object)]
pub struct FnSpeakEngine {
    // The dictation slot may acquire last_dictation to reserve a turn. Release
    // both before waiting. Release the pipeline and slot before taking a
    // recording's work lock or going to a model. Starting a meeting takes
    // the meeting slot before the notes store.
    pipeline: Arc<Mutex<Pipeline>>,
    // Each finisher waits for the preceding finisher's sender to be dropped.
    last_dictation: Mutex<Option<Receiver<()>>>,
    notes: Arc<Mutex<NotesStore>>,
    meeting: Mutex<Option<MeetingSession>>,
    speaker_model: Option<PathBuf>,
    data_dir: PathBuf,
    /// The dictation being recorded, if it's transcribed as it goes.
    dictation: Mutex<Option<Arc<Recording>>>,
    listener: Arc<RwLock<Option<Arc<dyn MeetingListener>>>>,
    /// In local mode, the server binary and the model summaries are written
    /// with, when that isn't the cleanup model.
    summary_model: Mutex<SummaryModel>,
    /// A speech model is loaded here. False after `SpeechEngine::CloudOnly`,
    /// until `set_speech_engine` loads one.
    local_speech: AtomicBool,
    shutting_down: AtomicBool,
}

#[uniffi::export]
impl FnSpeakEngine {
    #[uniffi::constructor]
    pub fn new(config: EngineConfig) -> Result<Arc<Self>, FnSpeakError> {
        let dir = PathBuf::from(&config.data_dir);
        std::fs::create_dir_all(&dir).map_err(storage_err)?;
        let vocab = VocabIndex::open(dir.join("vocabulary.db")).map_err(storage_err)?;
        let history = History::open(dir.join("history.db")).map_err(storage_err)?;
        let notes = NotesStore::open(dir.join("notes.db")).map_err(storage_err)?;
        // A meeting still "recording" means the app quit or crashed mid-meeting.
        notes.recover_interrupted().map_err(storage_err)?;

        // The speech model and the cleanup server each take seconds to
        // load; do both at once so the app is ready in the longer of the two.
        let mode: CleanupMode = config.mode.into();
        let (stt, cleaner) = std::thread::scope(|scope| {
            let cleaner = scope.spawn(|| build_cleaner(mode, config.local.as_ref(), config.cloud.as_ref()));
            let stt = build_stt(&config.speech);
            (stt, cleaner.join())
        });
        let stt = stt?;
        let cleaner = cleaner.map_err(|_| FnSpeakError::Setup("the cleanup model crashed while starting".into()))??;
        #[cfg(feature = "capture")]
        let (stt, cleaner) = (capture::tap_stt(stt), capture::tap_cleaner(cleaner));

        let mut pipeline = Pipeline::new(stt, vocab, mode).with_history(history);
        // Snippets are optional: without the store, dictation just doesn't expand them.
        pipeline.set_snippets(match SnippetStore::open(dir.join("snippets.db")) {
            Ok(store) => Some(store),
            Err(e) => {
                eprintln!("fnspeak: snippets are off, the store wouldn't open: {e}");
                None
            }
        });
        pipeline.apps = load_app_knowledge(&dir);
        pipeline.set_cleaner(cleaner);
        Ok(Arc::new(FnSpeakEngine {
            pipeline: Arc::new(Mutex::new(pipeline)),
            last_dictation: Mutex::new(None),
            notes: Arc::new(Mutex::new(notes)),
            meeting: Mutex::new(None),
            speaker_model: config.speaker_model.filter(|p| !p.is_empty()).map(PathBuf::from),
            data_dir: dir,
            dictation: Mutex::new(None),
            listener: Arc::new(RwLock::new(None)),
            summary_model: Mutex::new(summary_model(mode, config.local.as_ref())),
            local_speech: AtomicBool::new(!matches!(config.speech, SpeechEngine::CloudOnly)),
            shutting_down: AtomicBool::new(false),
        }))
    }

    /// An engine for a shell that brings its own speech-to-text, like the
    /// iPhone app: everything after the transcript (rules, vocabulary, app
    /// knowledge, cleanup, snippets, fitting to the cursor) with no speech
    /// model loaded. Starts with the cleanup model off; `configure_cleanup`
    /// turns one on. Audio calls on it return an empty transcript.
    #[uniffi::constructor]
    pub fn text_only(data_dir: String) -> Result<Arc<Self>, FnSpeakError> {
        let dir = PathBuf::from(&data_dir);
        std::fs::create_dir_all(&dir).map_err(storage_err)?;
        let vocab = VocabIndex::open(dir.join("vocabulary.db")).map_err(storage_err)?;
        let notes = NotesStore::open(dir.join("notes.db")).map_err(storage_err)?;
        let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), vocab, CleanupMode::FilterOnly);
        pipeline.set_snippets(match SnippetStore::open(dir.join("snippets.db")) {
            Ok(store) => Some(store),
            Err(e) => {
                eprintln!("fnspeak: snippets are off, the store wouldn't open: {e}");
                None
            }
        });
        pipeline.apps = load_app_knowledge(&dir);
        Ok(Arc::new(FnSpeakEngine {
            pipeline: Arc::new(Mutex::new(pipeline)),
            last_dictation: Mutex::new(None),
            notes: Arc::new(Mutex::new(notes)),
            meeting: Mutex::new(None),
            speaker_model: None,
            data_dir: dir,
            dictation: Mutex::new(None),
            listener: Arc::new(RwLock::new(None)),
            summary_model: Mutex::new(summary_model(CleanupMode::FilterOnly, None)),
            // Audio calls give an empty transcript, as they always have.
            local_speech: AtomicBool::new(true),
            shutting_down: AtomicBool::new(false),
        }))
    }

    /// Everything after speech-to-text, for a transcript that came from
    /// somewhere else. Uses the cleanup model if one is configured. Nothing
    /// is written to history; the caller keeps its own.
    pub fn clean_text(&self, raw: String, context: Context) -> Result<Dictation, FnSpeakError> {
        let mut p = self.model_pipeline()?.snapshot(false, true).map_err(storage_err)?;
        p.clean(&raw, &context.into()).map(Dictation::from).map_err(dictation_err)
    }

    /// `clean_text` with the cleanup model left out, whatever is configured:
    /// the rule stages only. For text shown while the speaker is still
    /// talking, where a model call per update would be too slow.
    pub fn rule_text(&self, raw: String, context: Context) -> Result<Dictation, FnSpeakError> {
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let mode = p.mode;
        p.mode = CleanupMode::FilterOnly;
        let result = p.clean(&raw, &context.into());
        p.mode = mode;
        result.map(Dictation::from).map_err(dictation_err)
    }

    /// Transcribe and clean a clip of 16 kHz mono f32 samples.
    /// Without a speech model here, it goes to FnSpeak Cloud or fails
    /// with `NeedsSpeechModel`; nothing is written to history then.
    pub fn dictate(&self, audio: Vec<f32>, context: Context) -> Result<Dictation, FnSpeakError> {
        let snapshot = self.dictation_pipeline()?;
        let (previous, _done) = self.queue_dictation();
        if let Some(previous) = previous {
            let _ = previous.recv();
        }
        let (mut p, local_speech) = snapshot;
        note_screen_names(&mut p, &context);
        let (ctx, local_only) = dictation_context(context, local_speech);
        with_capture_epoch(capture_epoch(), || {
            p.dictate(&audio, &ctx).map(Dictation::from).map_err(|e| Self::dictation_failed(local_speech, local_only, &p, e))
        })
    }

    /// Whether a speech model is loaded on this computer.
    pub fn has_local_speech(&self) -> bool {
        self.local_speech.load(Ordering::SeqCst)
    }

    /// Start a dictation that's transcribed while it's recorded. Feed it with
    /// `push_audio` and end it with `finish_dictation` or `cancel_dictation`.
    /// Replaces a dictation that was never finished.
    /// Fails at once with `NeedsSpeechModel` when there's no speech model
    /// here and FnSpeak Cloud isn't set up, so nothing is recorded for nothing.
    pub fn begin_dictation(&self, context: Context) -> Result<(), FnSpeakError> {
        let (mut p, local_speech) = self.dictation_pipeline()?;
        note_screen_names(&mut p, &context);
        let (ctx, local_only) = dictation_context(context, local_speech);
        let epoch = capture_epoch();
        let session = with_capture_epoch(epoch, || p.begin_dictation(&ctx)).map_err(dictation_err)?;
        let recording =
            Arc::new(Recording { watch: session.watch(), work: Mutex::new(Some((session, p, local_speech))), local_only, epoch });
        let previous = {
            let mut slot = self.dictation.lock().unwrap_or_else(|e| e.into_inner());
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err(shutdown_error());
            }
            slot.replace(recording)
        };
        if let Some(previous) = previous {
            previous.watch.let_go();
        }
        Ok(())
    }

    /// Let the running dictation hear a piece of audio as soon as it's
    /// recorded, before `push_audio` gets it. `offset` is where the piece
    /// starts, in samples from the start of the recording. Never blocks on
    /// transcription: call it from the recording thread. It's how a pass at
    /// a pause stops early when the speaker carries on.
    pub fn hear_audio(&self, offset: u64, samples: Vec<f32>) {
        let watch = self.dictation.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.watch.clone());
        if let Some(watch) = watch {
            watch.hear(offset as usize, &samples);
        }
    }

    /// The key came up on the running dictation. Call it straight away,
    /// from any thread, before `finish_dictation`: a pass that's only for
    /// showing words stops, so it doesn't hold up the text.
    pub fn let_go_dictation(&self) {
        let watch = self.dictation.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.watch.clone());
        if let Some(watch) = watch {
            watch.let_go();
        }
    }

    /// What the running dictation has heard so far, or nil when none is
    /// running (or it goes to FnSpeak Cloud, which sends nothing back
    /// until the end).
    pub fn live_text(&self) -> Option<LiveText> {
        let recording = self.dictation.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
        let work = recording.work.lock().unwrap_or_else(|e| e.into_inner());
        work.as_ref().map(|(session, _, _)| session.live_text().into())
    }

    /// Add 16 kHz mono samples to the running dictation. Blocks while a
    /// finished stretch of speech is transcribed. Does nothing when no
    /// dictation is running.
    pub fn push_audio(&self, samples: Vec<f32>) -> Result<(), FnSpeakError> {
        let recording = self.dictation.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(recording) = recording else { return Ok(()) };
        let mut work = recording.work.lock().unwrap_or_else(|e| e.into_inner());
        let Some((session, p, _)) = work.as_mut() else { return Ok(()) };
        with_capture_epoch(recording.epoch, || session.push(p, &samples)).map_err(dictation_err)
    }

    /// What the running dictation turned out to be, privacy-wise, after it
    /// began: say it as soon as it's known, and again before
    /// `finish_dictation`. Private stops any stream to FnSpeak Cloud at once
    /// and keeps nothing; only one merely suspected (`Unsure`) with no
    /// speech model here may still go to Cloud, whole and marked private.
    /// `Ordinary` undoes a suspicion from the start. Never waits on
    /// transcription.
    pub fn set_dictation_privacy(&self, privacy: DictationPrivacy) {
        let recording = self.dictation.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(recording) = recording else { return };
        recording.watch.set_privacy(match privacy {
            DictationPrivacy::Ordinary => Privacy::Ordinary,
            DictationPrivacy::Unsure if !self.has_local_speech() => Privacy::PrivateMayUseHost,
            DictationPrivacy::Unsure | DictationPrivacy::Known => Privacy::Private,
        });
        // Dropped now if the session is free; otherwise at its next piece.
        if let Ok(mut work) = recording.work.try_lock() {
            if let Some((session, _, _)) = work.as_mut() {
                session.apply_privacy();
            }
        };
    }

    /// Transcribe the rest of the running dictation and clean it up.
    pub fn finish_dictation(&self) -> Result<Dictation, FnSpeakError> {
        let (recording, (previous, _done)) = {
            let mut slot = self.dictation.lock().unwrap_or_else(|e| e.into_inner());
            let recording = slot.take().ok_or_else(|| FnSpeakError::Dictation("no dictation is running".into()))?;
            (recording, self.queue_dictation())
        };
        recording.watch.let_go();
        if let Some(previous) = previous {
            let _ = previous.recv();
        }
        let (session, mut p, local_speech) = recording.work.lock().unwrap_or_else(|e| e.into_inner()).take().expect("recording taken once");
        let local_only = match recording.watch.privacy() {
            Some(Privacy::Private) => true,
            Some(_) => false,
            None => recording.local_only,
        };
        with_capture_epoch(recording.epoch, || {
            session.finish(&mut p).map(Dictation::from).map_err(|e| Self::dictation_failed(local_speech, local_only, &p, e))
        })
    }

    /// Throw away the running dictation, if any.
    pub fn cancel_dictation(&self) {
        drop(self.take_recording());
    }

    pub fn configure_cleanup(&self, mode: Mode, local: Option<LocalModel>, cloud: Option<CloudConfig>) -> Result<(), FnSpeakError> {
        let _model_user = self.model_pipeline()?.model_user();
        let cleaner = build_cleaner(mode.into(), local.as_ref(), cloud.as_ref())?;
        #[cfg(feature = "capture")]
        let cleaner = capture::tap_cleaner(cleaner);
        let mut p = self.model_pipeline()?;
        *self.summary_model.lock().unwrap_or_else(|e| e.into_inner()) = summary_model(mode.into(), local.as_ref());
        p.mode = mode.into();
        let previous = p.set_cleaner(cleaner);
        drop(p);
        drop(previous);
        Ok(())
    }

    /// Send dictations to FnSpeak Cloud (speech and cleanup on the speech
    /// host) while the mode is `Cloud`, or stop with `None`. Separate from
    /// `configure_cleanup` so the cleanup provider can stay for meeting
    /// summaries. Any dictation the cloud can't take is done on this Mac.
    pub fn set_cloud_dictation(&self, cloud: Option<CloudDictation>) -> Result<(), FnSpeakError> {
        let hosted = match cloud {
            Some(c) => Some(
                HostedSpeech::new(HostedConfig { server_url: c.server_url, token: c.token, client: "mac".into() })
                    .map_err(|e| FnSpeakError::Setup(format!("FnSpeak Cloud: {e}")))?,
            ),
            None => None,
        };
        let previous = std::mem::replace(&mut self.model_pipeline()?.hosted, hosted);
        drop(previous);
        Ok(())
    }

    /// Load the cleanup model on this computer as FnSpeak Cloud's offline
    /// backup, or let it go with `None`. A dictation Cloud can't take is
    /// then cleaned with it instead of only the rule-based filter. Starts a
    /// cleanup server, so it takes a few seconds; call it off the main thread.
    pub fn set_offline_cleanup(&self, local: Option<LocalModel>) -> Result<(), FnSpeakError> {
        let _model_user = self.model_pipeline()?.model_user();
        let cleaner = match local {
            Some(local) => build_cleaner(CleanupMode::Local, Some(&LocalModel { light_model_path: None, ..local }), None)?,
            None => None,
        };
        #[cfg(feature = "capture")]
        let cleaner = capture::tap_cleaner(cleaner);
        let previous = self.model_pipeline()?.set_offline_cleaner(cleaner);
        drop(previous);
        Ok(())
    }

    /// Whether an offline cleanup model is loaded.
    pub fn has_offline_cleanup(&self) -> bool {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).has_offline_cleaner()
    }

    /// The last step of `clean_text` on its own: snippets expanded and the
    /// text fitted to the cursor. For a shell that applies rules of its own
    /// to `Dictation::text` first.
    pub fn fit_text(&self, text: String, context: Context) -> FittedText {
        self.fit_dictation(text, String::new(), context)
    }

    /// `fit_text` with the recognizer's own transcript, `raw`, which
    /// shows where the speaker trailed off mid-sentence.
    pub fn fit_dictation(&self, text: String, raw: String, context: Context) -> FittedText {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let (fitted, snippet_triggers) = p.expand_and_fit(&text, &raw, &context.into());
        FittedText { insert: fitted.insert, delete_before: fitted.delete_before as u32, snippet_triggers }
    }

    /// With the local cleanup model, clean each finished sentence of a
    /// dictation in the background while the speaker talks, so release only
    /// has the rest to clean. Takes effect from the next `begin_dictation`.
    pub fn set_clean_while_talking(&self, enabled: bool) {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).clean_while_talking = enabled;
    }

    /// While the speaker talks without pausing, transcribe every second and
    /// a half for `live_text` too, not only at pauses. For shells that show
    /// live words; costs speech-to-text while talking, never the text.
    /// Takes effect from the next `begin_dictation`.
    pub fn set_show_while_talking(&self, enabled: bool) {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).show_while_talking = enabled;
    }

    /// Let "send it" / "send that" at the end of a dictation set
    /// `press_enter`. Off by default: in a chat app it sends the message.
    pub fn set_send_command(&self, enabled: bool) {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).send_command = enabled;
    }

    /// Whether each app's own words and commands are applied, the folder
    /// the user's own family files go in, and any that couldn't be read.
    pub fn app_knowledge(&self) -> AppKnowledgeStatus {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        app_knowledge_status(&p.apps, &self.data_dir)
    }

    /// Switch app knowledge on or off. Remembered across launches.
    pub fn set_app_knowledge(&self, enabled: bool) {
        let marker = apps_dir(&self.data_dir).join(APPS_OFF);
        // If the marker can't be written the setting still holds until quit.
        let _ = if enabled { std::fs::remove_file(&marker) } else { std::fs::write(&marker, "") };
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).apps.enabled = enabled;
    }

    /// Read the user's family files again, after they edited one.
    pub fn reload_app_knowledge(&self) -> AppKnowledgeStatus {
        let apps = load_app_knowledge(&self.data_dir);
        let status = app_knowledge_status(&apps, &self.data_dir);
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).apps = apps;
        status
    }

    /// Let go of the speech model and stop the cleanup servers, before the
    /// app quits. Without this the servers outlive the app, and the speech
    /// model's Metal buffers are still alive when the process exits, which
    /// whisper.cpp treats as a crash. Waits a few seconds for a dictation in
    /// progress, then gives up.
    pub fn shutdown(&self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        self.shutting_down.store(true, Ordering::SeqCst);
        // An audio push may still own the recording and its snapshot.
        drop(self.take_recording());

        let mut retired = None;
        loop {
            if retired.is_none() {
                if let Ok(mut p) = self.pipeline.try_lock() {
                    let users = p.retire_model_users();
                    let models = (
                        p.set_cleaner(None),
                        p.set_offline_cleaner(None),
                        p.set_stt(Box::new(FixedTranscript(String::new()))),
                        p.hosted.take(),
                    );
                    retired = Some((users, models));
                }
            }
            if retired.as_ref().is_some_and(|(users, _)| users.strong_count() == 0) {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                log::warn!("shutdown timed out waiting for model users");
                break;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(50)));
        }
        drop(retired);
    }

    pub fn set_speech_engine(&self, speech: SpeechEngine) -> Result<(), FnSpeakError> {
        let _model_user = self.model_pipeline()?.model_user();
        let stt = build_stt(&speech)?;
        #[cfg(feature = "capture")]
        let stt = capture::tap_stt(stt);
        let mut p = self.model_pipeline()?;
        let previous = p.set_stt(stt);
        self.local_speech.store(!matches!(speech, SpeechEngine::CloudOnly), Ordering::SeqCst);
        drop(p);
        drop(previous);
        Ok(())
    }

    pub fn add_terms(&self, source: TermSource, terms: Vec<String>) -> Result<u32, FnSpeakError> {
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        p.vocab.add_terms(source.into(), terms).map(|n| n as u32).map_err(storage_err)
    }

    /// Replace every term from a source, e.g. after re-reading contacts.
    pub fn replace_terms(&self, source: TermSource, terms: Vec<String>) -> Result<u32, FnSpeakError> {
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        p.vocab.replace_source(source.into(), terms).map(|n| n as u32).map_err(storage_err)
    }

    pub fn remove_term(&self, term: String) -> Result<bool, FnSpeakError> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).vocab.remove_term(&term).map_err(storage_err)
    }

    pub fn terms(&self) -> Result<Vec<Term>, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let terms = p.vocab.terms(None).map_err(storage_err)?;
        Ok(terms.into_iter().map(|t| Term { text: t.text, source: source_name(t.source), hits: t.hits }).collect())
    }

    /// The user edited inserted text: learn the corrected spelling.
    pub fn record_correction(&self, heard: String, corrected: String) -> Result<(), FnSpeakError> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).vocab.record_correction(&heard, &corrected).map(|_| ()).map_err(storage_err)
    }

    /// The user edited a dictation after it was inserted. `inserted` is what
    /// FnSpeak typed, `final_text` the same region of the field now. Returns
    /// corrections that start applying because of this edit.
    pub fn learn_from_edit(&self, inserted: String, final_text: String) -> Result<Vec<LearnedCorrection>, FnSpeakError> {
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let learned = p.vocab.learn_from_edit(&inserted, &final_text).map_err(storage_err)?;
        Ok(learned.into_iter().map(|c| LearnedCorrection { heard: c.heard, corrected: c.corrected }).collect())
    }

    /// `learn_from_edit`, told where the fix was made: `seconds_after` from
    /// inserting the dictation to seeing the fix (in the same field), and
    /// whether the dictation went in raw. A lone misheard name put right
    /// soon after, outside raw mode, applies from the next dictation on.
    pub fn learn_from_edit_in(
        &self,
        inserted: String,
        final_text: String,
        seconds_after: Option<f64>,
        raw: bool,
    ) -> Result<Vec<LearnedCorrection>, FnSpeakError> {
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = vocab::FixContext { seconds_after, raw };
        let fixes = p.vocab.learn_from_fix_in(&inserted, &final_text, &[], &ctx).map_err(storage_err)?;
        Ok(fixes
            .into_iter()
            .filter(|f| f.outcome == vocab::FixOutcome::Learned)
            .map(|f| LearnedCorrection { heard: f.correction.heard, corrected: f.correction.corrected })
            .collect())
    }

    /// `learn_from_edit`, saying what came of every fix it found, and
    /// keeping swaps between two real sound-alike words as something for
    /// the cleanup model to weigh instead of a rule. `known_words` are the
    /// lowercase words of the two texts that the shell's spelling
    /// dictionary knows; pass none where there isn't one.
    pub fn learn_from_fix(&self, inserted: String, final_text: String, known_words: Vec<String>) -> Result<Vec<Fix>, FnSpeakError> {
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let fixes = p.vocab.learn_from_fix(&inserted, &final_text, &known_words).map_err(storage_err)?;
        Ok(fixes
            .into_iter()
            .map(|f| Fix {
                heard: f.correction.heard,
                corrected: f.correction.corrected,
                outcome: match f.outcome {
                    vocab::FixOutcome::Learned => FixOutcome::Learned,
                    vocab::FixOutcome::NeedsAnother => FixOutcome::NeedsAnother,
                    vocab::FixOutcome::SoundAlike => FixOutcome::SoundAlike,
                },
            })
            .collect())
    }

    /// The sound-alike swaps the user has made, newest first. `corrected`
    /// is the word they meant.
    pub fn sound_alikes(&self) -> Result<Vec<LearnedCorrection>, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let all = p.vocab.sound_alikes().map_err(storage_err)?;
        Ok(all.into_iter().map(|c| LearnedCorrection { heard: c.heard, corrected: c.corrected }).collect())
    }

    /// Keep a sound-alike swap without an edit to find it in: the undo of
    /// `forget_sound_alike`.
    pub fn record_sound_alike(&self, heard: String, meant: String) -> Result<(), FnSpeakError> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).vocab.record_sound_alike(&heard, &meant).map_err(storage_err)
    }

    /// Stop telling the cleanup model about one sound-alike swap.
    pub fn forget_sound_alike(&self, heard: String, meant: String) -> Result<bool, FnSpeakError> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).vocab.forget_sound_alike(&heard, &meant).map_err(storage_err)
    }

    /// Undo something `learn_from_edit` learned.
    pub fn forget_correction(&self, heard: String, corrected: String) -> Result<bool, FnSpeakError> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).vocab.forget_correction(&heard, &corrected).map_err(storage_err)
    }

    /// Raw transcript of the most recent dictation, for the swap-to-raw shortcut.
    pub fn last_raw(&self) -> Option<String> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let last = p.history().and_then(|h| h.last().ok().flatten());
        last.map(|e| e.raw)
    }

    /// Past dictations, newest first, optionally only those containing `query`.
    pub fn history(&self, query: Option<String>, limit: u32) -> Result<Vec<HistoryEntry>, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let Some(h) = p.history() else { return Ok(Vec::new()) };
        let entries = h.search(query.as_deref().unwrap_or(""), limit as usize).map_err(storage_err)?;
        Ok(entries
            .into_iter()
            .map(|e| HistoryEntry {
                id: e.id,
                created_at: e.created_at,
                app_id: e.app_id,
                raw: e.raw,
                text: e.text,
                spoken_ms: e.duration_ms,
            })
            .collect())
    }

    pub fn delete_history_entry(&self, id: i64) -> Result<bool, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let history = p.history();
        match history {
            Some(h) => h.delete(id).map_err(storage_err),
            None => Ok(false),
        }
    }

    /// Totals over the kept history; the `recent_` fields count from `since` (Unix seconds).
    pub fn history_stats(&self, since: i64) -> Result<HistoryStats, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let s = match p.history() {
            Some(h) => h.stats(since).map_err(storage_err)?,
            None => Default::default(),
        };
        Ok(HistoryStats {
            dictations: s.dictations,
            words: s.words,
            spoken_ms: s.spoken_ms,
            recent_dictations: s.recent_dictations,
            recent_words: s.recent_words,
        })
    }

    /// Load the word packs in `dir` (the app's bundled `wordpacks` folder),
    /// replacing any loaded before. Packs start on or off as the pack file
    /// says, then `overrides` (pack id → on) applies the user's choices.
    pub fn load_word_packs(&self, dir: String, overrides: HashMap<String, bool>) -> Result<Vec<WordPackInfo>, FnSpeakError> {
        let mut packs = WordPacks::load_dir(Path::new(&dir), PACK_PLATFORM).map_err(storage_err)?;
        for (id, on) in &overrides {
            packs.set_enabled(id, *on);
        }
        let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        p.word_packs = packs;
        Ok(word_pack_infos(&p.word_packs))
    }

    pub fn word_packs(&self) -> Vec<WordPackInfo> {
        word_pack_infos(&self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).word_packs)
    }

    /// Turn a loaded pack on or off. False if there's no such pack.
    pub fn set_word_pack_enabled(&self, id: String, enabled: bool) -> bool {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner()).word_packs.set_enabled(&id, enabled)
    }

    pub fn purge_history(&self, older_than_days: u32) -> Result<u32, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let history = p.history();
        match history {
            Some(h) => h.purge_older_than(now, older_than_days).map(|n| n as u32).map_err(storage_err),
            None => Ok(0),
        }
    }
}

/*
 * Notes and meetings. Everything is stored in `notes.db` in the data dir.
 *
 * Notes:     create_note, update_note, delete_note, notes(limit)
 * Search:    search(query) covers notes, meeting titles and summaries, and
 *            transcripts; snippets mark matches with **bold**.
 * Meetings:  start_meeting → feed_meeting_audio (repeatedly, from the audio
 *            threads) → finish_meeting. One meeting at a time.
 *            meetings(limit), meeting(id), delete_meeting(id),
 *            summarize_meeting(id) to retry a summary,
 *            export_meeting_markdown(id). Afterwards: rename_meeting,
 *            update_meeting_participants, set_action_item_done.
 *            attach_meeting_calendar_event(id, ...) when the meeting's
 *            invite is found after it started; it and
 *            update_meeting_participants also reset how many far-side
 *            voices the meeting being recorded expects.
 *            rename_meeting_speaker works during and after a meeting.
 * Live view: set_meeting_listener; segment() is called on a background
 *            thread as each utterance is transcribed. Segments can arrive
 *            slightly out of order across the two sources; sort by
 *            started_ms.
 *
 * Speakers: the mic stream is "me". The system-audio stream is "others",
 * or "Speaker 1", "Speaker 2"… (numbered in the order they first speak)
 * when EngineConfig.speaker_model points at a model on disk. When the
 * meeting ends, voices are named after participants where the transcript
 * makes it clear (someone answering to their name, introducing
 * themselves, or the only other person on a 1:1), so speakers can also be
 * plain names. rename_meeting_speaker lets the user fix one; their choice
 * wins. Only names are stored, never anything about how someone sounds.
 * Feed both streams continuously from the start, silence included, at
 * 16 kHz mono f32: timestamps are counted in samples per stream.
 *
 * Calls that may run the cleanup model (finish_meeting, summarize_meeting,
 * create_note and update_note with an empty title) block for as long as
 * the model takes; call them off the main thread.
 */

/// A trigger phrase and the text it expands to.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Snippet {
    pub id: String,
    pub trigger: String,
    pub text: String,
    /// Pulled from a team rather than the user's own.
    pub team: bool,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub can_edit: bool,
    /// A team snippet that doesn't fire because the user has their own
    /// snippet with the same trigger.
    pub shadowed: bool,
}

/// A team snippet as the server sent it.
#[derive(Clone, Debug, uniffi::Record)]
pub struct TeamSnippetInput {
    pub id: String,
    pub trigger: String,
    pub text: String,
    pub team_id: String,
    pub team_name: String,
    pub can_edit: bool,
    pub updated_at: i64,
}

fn snippet_record(s: snippets::Snippet, shadowed: bool) -> Snippet {
    Snippet {
        id: s.id,
        trigger: s.trigger,
        text: s.text,
        team: s.source == SnippetSource::Team,
        team_id: s.team_id,
        team_name: s.team_name,
        can_edit: s.can_edit,
        shadowed,
    }
}

impl FnSpeakEngine {
    fn take_recording(&self) -> Option<Arc<Recording>> {
        let recording = self.dictation.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(recording) = &recording {
            recording.watch.let_go();
        }
        recording
    }

    fn queue_dictation(&self) -> (Option<Receiver<()>>, Sender<()>) {
        let (done, receiver) = channel();
        let previous = self.last_dictation.lock().unwrap_or_else(|e| e.into_inner()).replace(receiver);
        (previous, done)
    }

    fn with_snippets<T>(&self, work: impl FnOnce(&mut SnippetStore) -> Result<T, SnippetError>) -> Result<T, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = p.snippets().ok_or_else(|| FnSpeakError::Storage("Snippets are unavailable.".into()))?;
        work(&mut store).map_err(storage_err)
    }
}

#[uniffi::export]
impl FnSpeakEngine {
    /// Every snippet, the user's own first.
    pub fn snippets(&self) -> Result<Vec<Snippet>, FnSpeakError> {
        self.with_snippets(|store| {
            let all = store.list()?;
            let mine: std::collections::HashSet<String> =
                all.iter().filter(|s| s.source == SnippetSource::Personal).map(|s| s.trigger_key.clone()).collect();
            Ok(all
                .into_iter()
                .map(|s| {
                    let shadowed = s.source == SnippetSource::Team && mine.contains(&s.trigger_key);
                    snippet_record(s, shadowed)
                })
                .collect())
        })
    }

    pub fn add_snippet(&self, trigger: String, text: String) -> Result<Snippet, FnSpeakError> {
        self.with_snippets(|store| store.add(&trigger, &text)).map(|s| snippet_record(s, false))
    }

    pub fn update_snippet(&self, id: String, trigger: String, text: String) -> Result<Snippet, FnSpeakError> {
        self.with_snippets(|store| store.update(&id, &trigger, &text)).map(|s| snippet_record(s, false))
    }

    pub fn remove_snippet(&self, id: String) -> Result<bool, FnSpeakError> {
        self.with_snippets(|store| store.remove(&id))
    }

    /// Replace every team snippet with what the server has now.
    pub fn replace_team_snippets(&self, snippets: Vec<TeamSnippetInput>) -> Result<u32, FnSpeakError> {
        let snippets = snippets
            .into_iter()
            .map(|s| snippets::TeamSnippet {
                id: s.id,
                trigger: s.trigger,
                text: s.text,
                team_id: s.team_id,
                team_name: s.team_name,
                can_edit: s.can_edit,
                updated_at: s.updated_at,
            })
            .collect();
        self.with_snippets(|store| store.replace_team(snippets)).map(|n| n as u32)
    }

    /// Why `trigger` can't be used for a personal snippet, or `None` if it
    /// can. `ignoring_id` is the snippet being edited.
    pub fn validate_snippet_trigger(&self, trigger: String, ignoring_id: Option<String>) -> Option<String> {
        self.with_snippets(|store| store.validate_trigger(&trigger, ignoring_id.as_deref())).err().map(|e| e.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NoteSource {
    Quick,
    Meeting,
    Dictation,
}

impl From<NoteSource> for notes::NoteSource {
    fn from(s: NoteSource) -> Self {
        match s {
            NoteSource::Quick => notes::NoteSource::Quick,
            NoteSource::Meeting => notes::NoteSource::Meeting,
            NoteSource::Dictation => notes::NoteSource::Dictation,
        }
    }
}

impl From<notes::NoteSource> for NoteSource {
    fn from(s: notes::NoteSource) -> Self {
        match s {
            notes::NoteSource::Quick => NoteSource::Quick,
            notes::NoteSource::Meeting => NoteSource::Meeting,
            notes::NoteSource::Dictation => NoteSource::Dictation,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Note {
    pub id: i64,
    /// Unix seconds.
    pub created_at: i64,
    pub updated_at: i64,
    pub title: String,
    pub body_md: String,
    pub source: NoteSource,
    pub meeting_id: Option<i64>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

impl From<notes::Note> for Note {
    fn from(n: notes::Note) -> Self {
        Note {
            id: n.id,
            created_at: n.created_at,
            updated_at: n.updated_at,
            title: n.title,
            body_md: n.body_md,
            source: n.source.into(),
            meeting_id: n.meeting_id,
            tags: n.tags,
            pinned: n.pinned,
        }
    }
}

/// What the app sends to create or replace a note.
#[derive(Clone, Debug, uniffi::Record)]
pub struct NoteInput {
    /// Leave empty to have one written: by the cleanup model when there is
    /// one, otherwise from the note's first words.
    pub title: String,
    pub body_md: String,
    pub source: NoteSource,
    pub meeting_id: Option<i64>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MeetingStatus {
    Recording,
    /// Recording stopped; the summary isn't there yet (or failed: retry with
    /// `summarize_meeting`).
    Processing,
    Done,
}

impl From<notes::MeetingStatus> for MeetingStatus {
    fn from(s: notes::MeetingStatus) -> Self {
        match s {
            notes::MeetingStatus::Recording => MeetingStatus::Recording,
            notes::MeetingStatus::Processing => MeetingStatus::Processing,
            notes::MeetingStatus::Done => MeetingStatus::Done,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ActionItem {
    /// Only when the meeting said who.
    pub owner: Option<String>,
    pub task: String,
    /// Only when the meeting said when, in the words used ("Friday").
    pub due: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Segment {
    pub id: i64,
    pub meeting_id: i64,
    /// Offsets from the start of the meeting.
    pub started_ms: i64,
    pub ended_ms: i64,
    /// "me", "others", "Speaker 1" and up, or a name.
    pub speaker: String,
    /// Exactly what the speech engine heard.
    pub raw: String,
    /// Fillers removed and vocabulary fixed; never rewritten by a model.
    pub text: String,
}

impl From<notes::Segment> for Segment {
    fn from(s: notes::Segment) -> Self {
        Segment {
            id: s.id,
            meeting_id: s.meeting_id,
            started_ms: s.started_ms,
            ended_ms: s.ended_ms,
            speaker: s.speaker,
            raw: s.raw,
            text: s.text,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Meeting {
    pub id: i64,
    /// Unix seconds.
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub participants: Vec<String>,
    pub status: MeetingStatus,
    /// Markdown with Summary, Decisions, Action items and Open questions.
    pub summary_md: Option<String>,
    pub action_items: Vec<ActionItem>,
    /// The timestamped transcript, frozen when recording stopped.
    pub transcript_md: Option<String>,
    /// What the user typed on the meeting's pad.
    pub notes_md: Option<String>,
    /// Filled by `meeting(id)` and `finish_meeting`; empty in `meetings(limit)`.
    pub segments: Vec<Segment>,
}

impl Meeting {
    fn new(m: notes::Meeting, segments: Vec<notes::Segment>) -> Self {
        Meeting {
            id: m.id,
            started_at: m.started_at,
            ended_at: m.ended_at,
            title: m.title,
            calendar_event_id: m.calendar_event_id,
            participants: m.participants,
            status: m.status.into(),
            summary_md: m.summary_md,
            action_items: m
                .action_items
                .into_iter()
                .map(|a| ActionItem { owner: a.owner, task: a.task, due: a.due, done: a.done })
                .collect(),
            transcript_md: m.raw_transcript_md,
            notes_md: m.notes_md,
            segments: segments.into_iter().map(Segment::from).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SearchHitKind {
    Note,
    /// The meeting's title or summary matched.
    Meeting,
    /// Something said in the meeting matched; see `started_ms`.
    Segment,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct SearchHit {
    pub kind: SearchHitKind,
    pub note_id: Option<i64>,
    pub meeting_id: Option<i64>,
    pub segment_id: Option<i64>,
    /// The note's or meeting's title.
    pub title: String,
    /// Matching text with the matched words in **bold**.
    pub snippet: String,
    /// When the note was last edited, or when the meeting started (Unix seconds).
    pub at: i64,
    pub started_ms: Option<i64>,
}

impl From<notes::SearchHit> for SearchHit {
    fn from(h: notes::SearchHit) -> Self {
        SearchHit {
            kind: match h.kind {
                notes::HitKind::Note => SearchHitKind::Note,
                notes::HitKind::Meeting => SearchHitKind::Meeting,
                notes::HitKind::Segment => SearchHitKind::Segment,
            },
            note_id: h.note_id,
            meeting_id: h.meeting_id,
            segment_id: h.segment_id,
            title: h.title,
            snippet: h.snippet,
            at: h.at,
            started_ms: h.started_ms,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AudioSource {
    /// The user's microphone: transcribed as "me".
    Mic,
    /// What the computer plays (the call): transcribed as "others", or as
    /// numbered speakers when the speaker model is there.
    System,
}

impl From<AudioSource> for live::AudioSource {
    fn from(s: AudioSource) -> Self {
        match s {
            AudioSource::Mic => live::AudioSource::Mic,
            AudioSource::System => live::AudioSource::System,
        }
    }
}

/// Implemented by the app to show transcript segments as they land.
#[uniffi::export(callback_interface)]
pub trait MeetingListener: Send + Sync {
    /// Called on a background thread.
    fn segment(&self, segment: Segment);
}

/// Forwards to whichever listener is set when a segment lands, so the app
/// can set or clear it mid-meeting.
struct ListenerSlot(Arc<RwLock<Option<Arc<dyn MeetingListener>>>>);

impl SegmentListener for ListenerSlot {
    fn segment(&self, segment: &notes::Segment) {
        let listener = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(listener) = listener {
            listener.segment(segment.clone().into());
        }
    }
}

const SEARCH_LIMIT: usize = 50;
/// Vocabulary terms given to the summary model.
const SUMMARY_VOCAB: usize = 40;

#[uniffi::export]
impl FnSpeakEngine {
    pub fn create_note(&self, note: NoteInput) -> Result<Note, FnSpeakError> {
        let draft = self.note_draft(note);
        self.store().create_note(&draft).map(Note::from).map_err(storage_err)
    }

    pub fn update_note(&self, id: i64, note: NoteInput) -> Result<Note, FnSpeakError> {
        let draft = self.note_draft(note);
        self.store().update_note(id, &draft).map(Note::from).map_err(storage_err)
    }

    /// False if there was no such note.
    pub fn delete_note(&self, id: i64) -> Result<bool, FnSpeakError> {
        self.store().delete_note(id).map_err(storage_err)
    }

    /// Pinned first, then most recently edited.
    pub fn notes(&self, limit: u32) -> Result<Vec<Note>, FnSpeakError> {
        Ok(self.store().notes(limit as usize).map_err(storage_err)?.into_iter().map(Note::from).collect())
    }

    /// Best matches first, each meeting once at its best match. Every word
    /// must match; the last may be a prefix.
    pub fn search(&self, query: String) -> Result<Vec<SearchHit>, FnSpeakError> {
        Ok(self.store().search_one_per_meeting(&query, SEARCH_LIMIT).map_err(storage_err)?.into_iter().map(SearchHit::from).collect())
    }

    /// Start recording a meeting. Fails if one is already being recorded.
    pub fn start_meeting(
        &self,
        title: String,
        calendar_event_id: Option<String>,
        participants: Vec<String>,
    ) -> Result<Meeting, FnSpeakError> {
        let mut current = self.meeting.lock().unwrap_or_else(|e| e.into_inner());
        if current.is_some() {
            return Err(FnSpeakError::Meeting("a meeting is already being recorded".into()));
        }
        // Meetings are only ever transcribed here, never by FnSpeak Cloud.
        if !self.has_local_speech() {
            return Err(FnSpeakError::NeedsSpeechModel(MEETING.into()));
        }
        let meeting = self.store().start_meeting(&title, calendar_event_id.as_deref(), &participants).map_err(storage_err)?;
        let transcriber = PipelineTranscriber { pipeline: self.pipeline.clone(), context: vocab_context(&meeting) };
        let listener: Arc<dyn SegmentListener> = Arc::new(ListenerSlot(self.listener.clone()));
        // While the match threshold is being tuned, each meeting leaves its
        // similarity scores (no audio, words or fingerprints) in Diagnostics.
        let diagnostics = fnspeak_core::speakers::diagnostics_file(&self.data_dir.join("Diagnostics"), meeting.id);
        // The invite lists everyone but the user: that many voices at most.
        let labeller = fnspeak_core::speakers::voice_labeller(
            self.speaker_model.as_deref(),
            Some(diagnostics),
            far_side_people(&meeting.participants),
        );
        *current = Some(MeetingSession::start(
            meeting.id,
            self.notes.clone(),
            Box::new(transcriber),
            labeller,
            Some(listener),
            VadConfig::default(),
        ));
        Ok(Meeting::new(meeting, vec![]))
    }

    /// Queue 16 kHz mono f32 samples from one source. Cheap enough for an
    /// audio callback; does nothing when no meeting is being recorded.
    pub fn feed_meeting_audio(&self, source: AudioSource, samples: Vec<f32>) {
        if let Some(session) = self.meeting.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            session.feed(source.into(), samples);
        }
    }

    /// Stop recording, transcribe what's still queued, and summarize. Blocks
    /// until done. If summarizing fails the transcript is still saved and
    /// the meeting stays in Processing; retry with `summarize_meeting`.
    pub fn finish_meeting(&self) -> Result<Meeting, FnSpeakError> {
        let session = self
            .meeting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or_else(|| FnSpeakError::Meeting("no meeting is being recorded".into()))?;
        let id = session.meeting_id();
        session.finish();
        self.store().finish_meeting(id).map_err(storage_err)?;
        self.summarize_meeting(id)
    }

    /// Summarize a finished meeting again, e.g. after a failure or after
    /// switching to a mode with a cleanup model.
    pub fn summarize_meeting(&self, id: i64) -> Result<Meeting, FnSpeakError> {
        let meeting = self.store().meeting(id).map_err(storage_err)?.ok_or_else(|| FnSpeakError::Meeting(format!("no meeting {id}")))?.0;
        let (_model_user, cleaner, vocabulary) = {
            let p = self.model_pipeline()?;
            (p.model_user(), p.summary_cleaner(), p.vocab.relevant_terms(&vocab_context(&meeting), &[], SUMMARY_VOCAB).unwrap_or_default())
        };
        let llm = cleaner.as_ref().and_then(Cleaner::llm);
        // A cleanup-only model can't summarize; bring up the general one
        // for as long as this takes. If it won't start, use what's loaded.
        let summary_model = self.summary_model.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut summarizer = None;
        let llm = match summary_model {
            SummaryModel::Cleanup => llm,
            SummaryModel::Separate(server, model) => {
                let mut config = LocalConfig::new(&server, &model);
                config.context_tokens = SUMMARY_CONTEXT_TOKENS;
                match LocalCleaner::start(config) {
                    Ok(cleaner) => summarizer.insert(cleaner).llm(),
                    Err(e) => {
                        log::warn!("summary model didn't start: {e}");
                        return Err(FnSpeakError::Meeting(SUMMARY_FAILED.into()));
                    }
                }
            }
            // Better no summary than the cleanup model's guess at one.
            SummaryModel::Missing => None,
        };
        let without_model = if summarizer.is_none()
            && llm.is_none()
            && matches!(*self.summary_model.lock().unwrap_or_else(|e| e.into_inner()), SummaryModel::Missing)
        {
            summary::NEEDS_GENERAL_MODEL_SUMMARY
        } else {
            summary::NO_MODEL_SUMMARY
        };
        summary::summarize_meeting_or(&self.notes, llm.as_deref(), &vocabulary, id, without_model).map_err(|e| {
            // The detail is for the log; the person gets what to do next.
            log::warn!("meeting {id}: summary failed: {e}");
            FnSpeakError::Meeting(SUMMARY_FAILED.into())
        })?;
        self.meeting(id)?.ok_or_else(|| FnSpeakError::Meeting(format!("no meeting {id}")))
    }

    /// Most recent first, without segments.
    pub fn meetings(&self, limit: u32) -> Result<Vec<Meeting>, FnSpeakError> {
        let meetings = self.store().recent_meetings(limit as usize).map_err(storage_err)?;
        Ok(meetings.into_iter().map(|m| Meeting::new(m, vec![])).collect())
    }

    /// A meeting with its segments in order.
    pub fn meeting(&self, id: i64) -> Result<Option<Meeting>, FnSpeakError> {
        Ok(self.store().meeting(id).map_err(storage_err)?.map(|(m, segments)| Meeting::new(m, segments)))
    }

    /// Delete a meeting and its transcript; notes taken in it are kept.
    /// Refuses the meeting being recorded.
    pub fn delete_meeting(&self, id: i64) -> Result<bool, FnSpeakError> {
        if self.meeting.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.meeting_id() == id) {
            return Err(FnSpeakError::Meeting("finish the meeting before deleting it".into()));
        }
        self.store().delete_meeting(id).map_err(storage_err)
    }

    /// Save the meeting's pad: what the user typed during it. It goes into
    /// the summary as context the next time one is written.
    pub fn set_meeting_notes(&self, id: i64, notes: String) -> Result<(), FnSpeakError> {
        self.store().set_meeting_notes(id, &notes).map_err(|e| missing_meeting(e, id))
    }

    pub fn rename_meeting(&self, id: i64, title: String) -> Result<Meeting, FnSpeakError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(FnSpeakError::Meeting("a meeting needs a title".into()));
        }
        self.store().rename_meeting(id, title).map_err(|e| missing_meeting(e, id))?;
        self.full_meeting(id)
    }

    /// Tick off (or untick) the action item at `index` in `action_items`.
    pub fn set_action_item_done(&self, meeting_id: i64, index: u32, done: bool) -> Result<Meeting, FnSpeakError> {
        self.store().set_action_item_done(meeting_id, index as usize, done).map_err(|e| missing_meeting(e, meeting_id))?;
        self.full_meeting(meeting_id)
    }

    /// Replace the participant list. Blank names are dropped.
    pub fn update_meeting_participants(&self, id: i64, participants: Vec<String>) -> Result<Meeting, FnSpeakError> {
        let participants: Vec<String> = participants.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        let meeting = self.store().set_participants(id, &participants).map_err(|e| missing_meeting(e, id))?;
        self.expect_far_side(&meeting);
        self.full_meeting(id)
    }

    /// A meeting turned out to be this calendar event, found after it
    /// started (the invite was in the future when recording began, or was
    /// found by the call's link). Stores the event id. The attendees go on
    /// the meeting only if nobody is on it yet, never over names the user
    /// typed. `event_title` replaces the meeting's title only while it is
    /// still `placeholder_title`, the one the app made up. While the
    /// meeting records, voices are sorted out at the end expecting as many
    /// far-side people as the meeting then lists.
    pub fn attach_meeting_calendar_event(
        &self,
        id: i64,
        calendar_event_id: String,
        event_title: String,
        attendees: Vec<String>,
        placeholder_title: Option<String>,
    ) -> Result<Meeting, FnSpeakError> {
        let attendees: Vec<String> = attendees.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        let meeting = self
            .store()
            .attach_calendar_event(id, &calendar_event_id, &event_title, &attendees, placeholder_title.as_deref())
            .map_err(|e| missing_meeting(e, id))?;
        self.expect_far_side(&meeting);
        self.full_meeting(id)
    }

    /// Give one speaker of a meeting a name: every segment `from` said is
    /// `to`'s from now on, including what that voice says later if the
    /// meeting is still being recorded. `from` is a segment's `speaker` as
    /// stored; "me" can't be renamed, and `to` can't be "me" or "others".
    pub fn rename_meeting_speaker(&self, id: i64, from: String, to: String) -> Result<Meeting, FnSpeakError> {
        let to = to.trim();
        let reserved = |s: &str| s.eq_ignore_ascii_case(notes::SPEAKER_ME) || s.eq_ignore_ascii_case(notes::SPEAKER_OTHERS);
        if from == notes::SPEAKER_ME {
            return Err(FnSpeakError::Meeting("your own lines are always \"Me\"".into()));
        }
        if to.is_empty() || reserved(to) {
            return Err(FnSpeakError::Meeting("pick a name for this speaker".into()));
        }
        self.store().rename_speaker(id, &from, to).map_err(|e| missing_meeting(e, id))?;
        self.full_meeting(id)
    }

    pub fn export_meeting_markdown(&self, id: i64) -> Result<String, FnSpeakError> {
        self.store().export_meeting_markdown(id).map_err(storage_err)
    }

    /// Pass None to stop receiving segments.
    pub fn set_meeting_listener(&self, listener: Option<Box<dyn MeetingListener>>) {
        *self.listener.write().unwrap() = listener.map(Arc::from);
    }
}

impl FnSpeakEngine {
    fn store(&self) -> std::sync::MutexGuard<'_, NotesStore> {
        self.notes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn full_meeting(&self, id: i64) -> Result<Meeting, FnSpeakError> {
        self.meeting(id)?.ok_or_else(|| FnSpeakError::Meeting(format!("no meeting {id}")))
    }

    fn note_draft(&self, note: NoteInput) -> notes::NoteDraft {
        let title = if note.title.trim().is_empty() {
            let (_model_user, cleaner) = self.model_pipeline().map(|p| (Some(p.model_user()), p.summary_cleaner())).unwrap_or_default();
            let llm = cleaner.as_ref().and_then(Cleaner::llm);
            summary::title_note(llm.as_deref(), &note.body_md)
        } else {
            note.title
        };
        notes::NoteDraft {
            title,
            body_md: note.body_md,
            source: note.source.into(),
            meeting_id: note.meeting_id,
            tags: note.tags,
            pinned: note.pinned,
        }
    }
}

fn missing_meeting(e: notes::Error, id: i64) -> FnSpeakError {
    match e {
        notes::Error::QueryReturnedNoRows => FnSpeakError::Meeting(format!("no meeting {id}, or no such action item")),
        other => storage_err(other),
    }
}

impl FnSpeakEngine {
    /// When `meeting` is the one recording, tell its labeller how many
    /// people are on the far side now.
    fn expect_far_side(&self, meeting: &notes::Meeting) {
        if let Some(session) = self.meeting.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if session.meeting_id() == meeting.id {
                session.expect_voices(far_side_people(&meeting.participants));
            }
        }
    }
}

/// The invite lists everyone but the user: that many voices at most on the
/// far side. `None` when nobody is listed.
fn far_side_people(participants: &[String]) -> Option<usize> {
    Some(participants.len()).filter(|&n| n > 0)
}

/// Text the vocabulary index scans for hints during a meeting.
fn vocab_context(meeting: &notes::Meeting) -> String {
    format!("{}\n{}", meeting.title, meeting.participants.join("\n"))
}

fn word_pack_infos(packs: &WordPacks) -> Vec<WordPackInfo> {
    packs
        .packs()
        .iter()
        .map(|p| WordPackInfo {
            id: p.id.clone(),
            title: p.title.clone(),
            summary: p.description.clone(),
            version: p.version.clone(),
            entries: p.entries.len() as u32,
            enabled: packs.is_enabled(&p.id),
            default_enabled: p.default_enabled,
        })
        .collect()
}

fn source_name(s: vocab::Source) -> String {
    match s {
        vocab::Source::Project => "project",
        vocab::Source::Contact => "contact",
        vocab::Source::Calendar => "calendar",
        vocab::Source::User => "user",
        vocab::Source::Correction => "correction",
        vocab::Source::Learned => "learned",
        vocab::Source::Team => "team",
    }
    .to_string()
}

fn build_stt(speech: &SpeechEngine) -> Result<Box<dyn SttEngine>, FnSpeakError> {
    match speech {
        SpeechEngine::CloudOnly => Ok(Box::new(NoSpeechModel)),
        #[cfg(feature = "whisper")]
        SpeechEngine::Whisper { model_path } => {
            Ok(Box::new(fnspeak_core::stt::WhisperEngine::load(fnspeak_core::stt::WhisperConfig::new(model_path)).map_err(setup_err)?))
        }
        #[cfg(feature = "parakeet")]
        SpeechEngine::Parakeet { model_dir } => {
            Ok(Box::new(fnspeak_core::stt::ParakeetEngine::load(fnspeak_core::stt::ParakeetConfig::new(model_dir)).map_err(setup_err)?))
        }
        #[allow(unreachable_patterns)]
        other => Err(FnSpeakError::Setup(format!("{other:?} isn't compiled into this build"))),
    }
}

/// The recognizer of an engine with no speech model: every transcription
/// fails, so a dictation FnSpeak Cloud couldn't take fails too, rather than
/// coming back empty.
struct NoSpeechModel;

impl SttEngine for NoSpeechModel {
    fn name(&self) -> &'static str {
        "none"
    }

    fn transcribe(&mut self, _audio: &[f32], _hints: &fnspeak_core::stt::SttHints) -> Result<String, fnspeak_core::stt::SttError> {
        Err(fnspeak_core::stt::SttError::Load("no speech model on this computer".into()))
    }
}

/// `NeedsSpeechModel` codes of the engine's own.
const NO_CLOUD: &str = "no_cloud";
const MEETING: &str = "meeting";

fn shutdown_error() -> FnSpeakError {
    FnSpeakError::Setup("the engine is shutting down".into())
}

impl FnSpeakEngine {
    fn model_pipeline(&self) -> Result<MutexGuard<'_, Pipeline>, FnSpeakError> {
        let p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(shutdown_error());
        }
        Ok(p)
    }

    /// Without a speech model here, a dictation can only go to FnSpeak Cloud.
    fn dictation_pipeline(&self) -> Result<(Pipeline, bool), FnSpeakError> {
        let p = self.model_pipeline()?;
        let local = self.has_local_speech();
        if !local && !p.uses_host() {
            return Err(FnSpeakError::NeedsSpeechModel(NO_CLOUD.into()));
        }
        Ok((p.snapshot(true, true).map_err(storage_err)?, local))
    }

    /// A failed dictation. Without a speech model here, a speech-to-text
    /// failure can only be the stand-in after FnSpeak Cloud couldn't take
    /// it: say why Cloud couldn't.
    fn dictation_failed(local_speech: bool, local_only: bool, p: &Pipeline, e: fnspeak_core::pipeline::PipelineError) -> FnSpeakError {
        if local_speech || !matches!(e, fnspeak_core::pipeline::PipelineError::Stt(_)) {
            return dictation_err(e);
        }
        // A password is only ever done here, and there's no model to do it.
        if local_only {
            return FnSpeakError::NeedsSpeechModel(SECURE_FIELD.into());
        }
        let why = p.hosted.as_ref().filter(|_| p.uses_host()).map(|h| h.last_failure().map_or("offline", |f| f.code()));
        FnSpeakError::NeedsSpeechModel(why.unwrap_or(NO_CLOUD).into())
    }
}

/// `NeedsSpeechModel` for a password-field dictation with no speech model
/// here: it never goes to FnSpeak Cloud.
const SECURE_FIELD: &str = "secure_field";

const SUMMARY_FAILED: &str = "the transcript is saved, but the summary couldn't be written. Try Summarize again.";

fn summary_model(mode: CleanupMode, local: Option<&LocalModel>) -> SummaryModel {
    match (mode, local) {
        (CleanupMode::Local, Some(local)) => match local.summary() {
            Some((server, model)) => SummaryModel::Separate(server, model),
            None if local.cleanup_only => SummaryModel::Missing,
            None => SummaryModel::Cleanup,
        },
        _ => SummaryModel::Cleanup,
    }
}

fn build_cleaner(
    mode: CleanupMode,
    local: Option<&LocalModel>,
    cloud: Option<&CloudConfig>,
) -> Result<Option<Box<dyn Cleaner>>, FnSpeakError> {
    match mode {
        CleanupMode::Raw | CleanupMode::FilterOnly => Ok(None),
        CleanupMode::Local => {
            let local = local.ok_or_else(|| FnSpeakError::Setup("local mode needs a cleanup model".into()))?;
            let start = |model: &str| LocalCleaner::start(LocalConfig::new(&local.server_binary, model)).map_err(setup_err);
            let heavy = start(&local.model_path)?;
            Ok(Some(match local.light_model_path.as_deref() {
                Some(light) if !light.is_empty() && light != local.model_path => {
                    Box::new(RoutedCleaner { light: Box::new(start(light)?), heavy: Box::new(heavy) })
                }
                _ => Box::new(heavy),
            }))
        }
        CleanupMode::Cloud => {
            let cloud = cloud.ok_or_else(|| FnSpeakError::Setup("cloud mode needs a provider".into()))?;
            if let CloudProvider::FnSpeak { base_url } = &cloud.provider {
                let token = cloud
                    .api_key
                    .clone()
                    .filter(|k| !k.is_empty())
                    .ok_or_else(|| FnSpeakError::Setup("sign in to use the FnSpeak server".into()))?;
                return Ok(Some(Box::new(FnSpeakCleaner::new(base_url.clone(), token).map_err(setup_err)?)));
            }
            let make = |model: &str| -> Result<Box<dyn Cleaner>, FnSpeakError> {
                Ok(match &cloud.provider {
                    CloudProvider::Anthropic => Box::new(
                        AnthropicCleaner::new(cloud.api_key.clone().unwrap_or_default(), Some(model.to_string())).map_err(setup_err)?,
                    ),
                    CloudProvider::OpenAiCompatible { base_url } | CloudProvider::FnSpeak { base_url } => {
                        Box::new(OpenAiCompatCleaner::new(base_url.clone(), cloud.api_key.clone(), model).map_err(setup_err)?)
                    }
                })
            };
            let heavy = make(&cloud.model)?;
            Ok(Some(match cloud.light_model.as_deref() {
                Some(light) if light != cloud.model => Box::new(RoutedCleaner { light: make(light)?, heavy }),
                _ => heavy,
            }))
        }
    }
}

/// Implemented by the app to receive the core's debug log lines (cleanup
/// timings, for one), so they land in the same log file as the app's own.
#[uniffi::export(callback_interface)]
pub trait LogSink: Send + Sync {
    /// Called on whichever thread logged.
    fn debug(&self, message: String);
}

struct SinkLogger(Arc<dyn LogSink>);

impl log::Log for SinkLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Debug && metadata.target().starts_with("fnspeak_core")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            self.0.debug(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

/// Send the core's debug logging to `sink`. Only the first call in a process
/// takes effect.
#[uniffi::export]
pub fn set_log_sink(sink: Box<dyn LogSink>) {
    // The app calls this on every engine load. Only the first sink is kept;
    // later ones are dropped here instead of leaked.
    static LOGGER: std::sync::OnceLock<SinkLogger> = std::sync::OnceLock::new();
    if LOGGER.set(SinkLogger(Arc::from(sink))).is_err() {
        return;
    }
    let Some(logger) = LOGGER.get() else { return };
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
        // A panic in the core is otherwise only on stderr, which nobody sees
        // in an app. Put where it happened in the log; the message itself is
        // left out, since it can quote what was dictated.
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown".into());
            log::error!("the core panicked at {place}");
            previous(info);
        }));
    }
}

/*
 * Sync: writing what a FnSpeak server sent back. These keep the given
 * timestamps (Unix seconds) and never call the cleanup model; the app keeps
 * the mapping between local ids and the server's ids itself.
 */

/// A transcript line pulled from a server.
#[derive(Clone, Debug, uniffi::Record)]
pub struct SyncedSegment {
    pub started_ms: i64,
    pub ended_ms: i64,
    pub speaker: String,
    pub text: String,
}

/// A whole meeting pulled from a server.
#[derive(Clone, Debug, uniffi::Record)]
pub struct SyncedMeeting {
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub title: String,
    pub participants: Vec<String>,
    pub status: MeetingStatus,
    pub summary_md: Option<String>,
    pub action_items: Vec<ActionItem>,
    pub transcript_md: Option<String>,
    pub segments: Vec<SyncedSegment>,
}

impl From<MeetingStatus> for notes::MeetingStatus {
    fn from(s: MeetingStatus) -> Self {
        match s {
            MeetingStatus::Recording => notes::MeetingStatus::Recording,
            MeetingStatus::Processing => notes::MeetingStatus::Processing,
            MeetingStatus::Done => notes::MeetingStatus::Done,
        }
    }
}

#[uniffi::export]
impl FnSpeakEngine {
    /// Create (`id` None) or overwrite a note with a synced copy. The title
    /// is used as is, even when empty.
    pub fn put_synced_note(&self, id: Option<i64>, note: NoteInput, created_at: i64, updated_at: i64) -> Result<Note, FnSpeakError> {
        let draft = notes::NoteDraft {
            title: note.title,
            body_md: note.body_md,
            source: note.source.into(),
            meeting_id: note.meeting_id,
            tags: note.tags,
            pinned: note.pinned,
        };
        self.store().put_synced_note(id, &draft, created_at, updated_at).map(Note::from).map_err(storage_err)
    }

    /// Create (`id` None) or replace a meeting and its segments with a
    /// synced copy. Refuses the meeting being recorded.
    pub fn put_synced_meeting(&self, id: Option<i64>, meeting: SyncedMeeting) -> Result<Meeting, FnSpeakError> {
        if let Some(id) = id {
            if self.meeting.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.meeting_id() == id) {
                return Err(FnSpeakError::Meeting("this meeting is being recorded".into()));
            }
        }
        let import = notes::MeetingImport {
            started_at: meeting.started_at,
            ended_at: meeting.ended_at,
            title: meeting.title,
            participants: meeting.participants,
            status: meeting.status.into(),
            summary_md: meeting.summary_md,
            action_items: meeting
                .action_items
                .into_iter()
                .map(|a| notes::ActionItem { owner: a.owner, task: a.task, due: a.due, done: a.done })
                .collect(),
            raw_transcript_md: meeting.transcript_md,
            segments: meeting
                .segments
                .into_iter()
                .map(|s| notes::SegmentImport { started_ms: s.started_ms, ended_ms: s.ended_ms, speaker: s.speaker, text: s.text })
                .collect(),
        };
        let store = self.store();
        let m = store.put_synced_meeting(id, &import).map_err(storage_err)?;
        let segments = store.segments(m.id).map_err(storage_err)?;
        Ok(Meeting::new(m, segments))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Engine dictations go through the capture tap, which is one per
    /// process: with capture on, they take turns with its tests.
    fn tap_turn() -> Option<std::sync::MutexGuard<'static, ()>> {
        #[cfg(feature = "capture")]
        return Some(crate::capture::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()));
        #[cfg(not(feature = "capture"))]
        None
    }

    fn context() -> Context {
        Context {
            app_id: String::new(),
            app_name: String::new(),
            window_title: String::new(),
            text_before: String::new(),
            url: None,
            style: None,
            text_after: String::new(),
            last_insert: None,
            screen_names: Vec::new(),
            secure: false,
            secure_unsure: false,
        }
    }

    #[test]
    fn an_unsure_dictation_found_ordinary_is_kept_and_a_known_one_is_not() {
        let _tap = tap_turn();
        let (engine, dir) = cloud_only("privacy-later", Mode::FilterOnly);
        engine.pipeline.lock().unwrap().set_stt(Box::new(FixedTranscript("Ship the build.".into())));
        engine.local_speech.store(true, Ordering::SeqCst);
        let audio: Vec<_> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * if i % 3_200 < 1_920 { 0.2 } else { 0.04 }).collect();
        let mut unsure = context();
        unsure.secure = true;
        unsure.secure_unsure = true;
        engine.begin_dictation(unsure.clone()).unwrap();
        engine.push_audio(audio.clone()).unwrap();
        engine.set_dictation_privacy(DictationPrivacy::Ordinary);
        engine.finish_dictation().unwrap();
        assert_eq!(engine.history(None, 10).unwrap().len(), 1, "the app answered: not a password");
        engine.begin_dictation(unsure).unwrap();
        engine.push_audio(audio).unwrap();
        engine.set_dictation_privacy(DictationPrivacy::Known);
        engine.finish_dictation().unwrap();
        assert_eq!(engine.history(None, 10).unwrap().len(), 1, "known: kept nowhere");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dictation_kept_private_is_typed_but_not_in_history() {
        let _tap = tap_turn();
        let (engine, dir) = cloud_only("private", Mode::FilterOnly);
        engine.pipeline.lock().unwrap().set_stt(Box::new(FixedTranscript("Ship the build.".into())));
        engine.local_speech.store(true, Ordering::SeqCst);
        let audio: Vec<_> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * if i % 3_200 < 1_920 { 0.2 } else { 0.04 }).collect();

        engine.begin_dictation(context()).unwrap();
        engine.push_audio(audio.clone()).unwrap();
        assert_eq!(engine.finish_dictation().unwrap().raw, "Ship the build.");
        assert_eq!(engine.history(None, 10).unwrap().len(), 1);

        // Found out at the end.
        engine.begin_dictation(context()).unwrap();
        engine.push_audio(audio.clone()).unwrap();
        engine.set_dictation_privacy(DictationPrivacy::Known);
        assert_eq!(engine.finish_dictation().unwrap().raw, "Ship the build.");
        // Known at the start, whole clip.
        let mut secure = context();
        secure.secure = true;
        assert_eq!(engine.dictate(audio, secure).unwrap().raw, "Ship the build.");
        assert_eq!(engine.history(None, 10).unwrap().len(), 1);
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_text_follows_the_running_dictation() {
        let _tap = tap_turn();
        let dir = std::env::temp_dir().join(format!("fnspeak-ffi-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = FnSpeakEngine::text_only(dir.display().to_string()).unwrap();
        assert_eq!(engine.live_text(), None);
        // Heard with nothing running: nothing happens.
        engine.hear_audio(0, vec![0.1; 4_000]);
        engine.begin_dictation(context()).unwrap();
        engine.hear_audio(0, vec![0.0; 4_000]);
        engine.push_audio(vec![0.0; 4_000]).unwrap();
        assert_eq!(engine.live_text(), Some(LiveText::default()));
        engine.cancel_dictation();
        assert_eq!(engine.live_text(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct BlockedSpeech(Option<(Sender<()>, Receiver<()>)>);

    impl SttEngine for BlockedSpeech {
        fn name(&self) -> &'static str {
            "blocked speech"
        }

        fn transcribe(&mut self, _: &[f32], _: &fnspeak_core::stt::SttHints) -> Result<String, fnspeak_core::stt::SttError> {
            if let Some((started, release)) = self.0.take() {
                started.send(()).unwrap();
                release.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            }
            Ok("Ship the build.".into())
        }
    }

    #[test]
    fn shutdown_waits_for_a_meeting_to_release_a_replaced_model() {
        check_shutdown_during_meeting(true);
    }

    #[test]
    fn shutdown_stops_waiting_for_a_blocked_meeting_at_the_deadline() {
        check_shutdown_during_meeting(false);
    }

    fn check_shutdown_during_meeting(replace_model_and_release: bool) {
        use fnspeak_core::meeting::Transcriber;
        use std::time::{Duration, Instant};

        let name = if replace_model_and_release { "shutdown-release" } else { "shutdown-deadline" };
        let (engine, dir) = cloud_only(name, Mode::FilterOnly);
        let (started, is_started) = channel();
        let (release, blocked) = channel();
        engine.pipeline.lock().unwrap().set_stt(Box::new(BlockedSpeech(Some((started, blocked)))));
        let mut meeting = PipelineTranscriber { pipeline: engine.pipeline.clone(), context: String::new() };

        std::thread::scope(|scope| {
            let speaking = scope.spawn(move || meeting.transcribe(&speech()).unwrap());
            is_started.recv_timeout(Duration::from_secs(3)).unwrap();
            if replace_model_and_release {
                engine.pipeline.lock().unwrap().set_stt(Box::new(FixedTranscript(String::new())));
            }

            let (calling, is_calling) = channel();
            let (returned, did_return) = channel();
            let engine = &engine;
            scope.spawn(move || {
                let start = Instant::now();
                calling.send(()).unwrap();
                engine.shutdown();
                returned.send(start.elapsed()).unwrap();
            });
            is_calling.recv_timeout(Duration::from_secs(3)).unwrap();

            if replace_model_and_release {
                let early = did_return.recv_timeout(Duration::from_millis(200));
                release.send(()).unwrap();
                assert!(early.is_err(), "shutdown returned while the retired model was in use");
                let elapsed = did_return.recv_timeout(Duration::from_secs(2)).expect("shutdown kept waiting after the model was released");
                assert!(elapsed < Duration::from_secs(3));
            } else {
                let elapsed = did_return.recv_timeout(Duration::from_secs(6));
                release.send(()).unwrap();
                let elapsed = elapsed.expect("shutdown did not return with the model still blocked");
                assert!(elapsed >= Duration::from_secs(3), "shutdown returned too early: {elapsed:?}");
            }

            assert_eq!(speaking.join().unwrap().0, "Ship the build.");
        });
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_remains_available_while_finishing_a_dictation() {
        let _tap = tap_turn();
        use std::time::Duration;

        let (engine, dir) = cloud_only("lock-contention", Mode::FilterOnly);
        let (started, is_started) = channel();
        let (release, blocked) = channel();
        engine.pipeline.lock().unwrap().set_stt(Box::new(BlockedSpeech(Some((started, blocked)))));
        engine.local_speech.store(true, Ordering::SeqCst);
        let mut first = context();
        first.app_id = "first".into();
        let mut next = context();
        next.app_id = "next".into();
        let audio: Vec<_> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * if i % 3_200 < 1_920 { 0.2 } else { 0.04 }).collect();
        engine.begin_dictation(first).unwrap();
        engine.push_audio(audio.clone()).unwrap();

        let (ready, is_ready) = channel();
        std::thread::scope(|scope| {
            let finishing = scope.spawn(|| engine.finish_dictation().unwrap());
            is_started.recv_timeout(Duration::from_secs(2)).unwrap();
            let other = scope.spawn(|| {
                assert!(engine.history(None, 10).unwrap().is_empty());
                engine.add_terms(TermSource::User, vec!["FnSpeak".into()]).unwrap();
                engine.configure_cleanup(Mode::Raw, None, None).unwrap();
                engine.begin_dictation(next).unwrap();
                ready.send(()).unwrap();
                engine.push_audio(audio).unwrap();
                engine.finish_dictation().unwrap()
            });
            let available = is_ready.recv_timeout(Duration::from_secs(3));
            release.send(()).unwrap();
            let first = finishing.join().unwrap();
            assert!(available.is_ok(), "settings, vocabulary, history or begin waited for speech");
            assert!(matches!(first.mode, Mode::FilterOnly));
            assert!(matches!(other.join().unwrap().mode, Mode::Raw));
        });
        let rows = engine.history(None, 10).unwrap();
        assert_eq!(rows.iter().map(|row| row.app_id.as_str()).collect::<Vec<_>>(), ["next", "first"]);
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_calendar_event_attaches_to_the_meeting_being_recorded() {
        let dir = std::env::temp_dir().join(format!("fnspeak-ffi-invite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = FnSpeakEngine::text_only(dir.display().to_string()).unwrap();
        let placeholder = "Meeting Nov 30, 2026 at 9:58 AM".to_string();
        let started = engine.start_meeting(placeholder.clone(), None, vec![]).unwrap();
        let attached = engine
            .attach_meeting_calendar_event(
                started.id,
                "evt-1".into(),
                "Design review".into(),
                vec![" Priya ".into(), "".into(), "Sam".into()],
                Some(placeholder.clone()),
            )
            .unwrap();
        assert_eq!(attached.calendar_event_id.as_deref(), Some("evt-1"));
        assert_eq!(attached.title, "Design review");
        assert_eq!(attached.participants, ["Priya", "Sam"]);
        // Edited by hand while it records: kept, and a later invite doesn't undo it.
        engine.update_meeting_participants(started.id, vec!["Priya".into()]).unwrap();
        let again = engine.attach_meeting_calendar_event(started.id, "evt-2".into(), "Other".into(), vec!["Zed".into()], None).unwrap();
        assert_eq!((again.title.as_str(), again.participants.clone()), ("Design review", vec!["Priya".to_string()]));
        assert!(matches!(engine.attach_meeting_calendar_event(9999, "e".into(), "t".into(), vec![], None), Err(FnSpeakError::Meeting(_))));
        engine.finish_meeting().ok();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn cloud_only(name: &str, mode: Mode) -> (Arc<FnSpeakEngine>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("fnspeak-ffi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cloud = matches!(mode, Mode::Cloud).then(|| CloudConfig {
            provider: CloudProvider::FnSpeak { base_url: "http://127.0.0.1:9/v1".into() },
            api_key: Some("fst_test".into()),
            model: "fnspeak".into(),
            light_model: None,
        });
        let config = EngineConfig {
            data_dir: dir.display().to_string(),
            speech: SpeechEngine::CloudOnly,
            mode,
            local: None,
            cloud,
            speaker_model: None,
        };
        (FnSpeakEngine::new(config).expect("starts with no speech model"), dir)
    }

    /// Two seconds that rise and fall like talking, so they aren't taken for silence.
    fn speech() -> Vec<f32> {
        (0..32_000).map(|i| (i as f32 * 0.05).sin() * if i % 3_200 < 1_920 { 0.2 } else { 0.04 }).collect()
    }

    fn needs_model(r: Result<impl std::fmt::Debug, FnSpeakError>) -> String {
        match r {
            Err(FnSpeakError::NeedsSpeechModel(code)) => code,
            other => panic!("expected NeedsSpeechModel, got {other:?}"),
        }
    }

    /// The FnSpeak server and speech host on one port, answering every
    /// dictation with `answer`. No streaming, so dictations are uploaded.
    fn fake_cloud(answer: impl Fn() -> &'static str + Send + Sync + 'static) -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let me = url.clone();
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let me = me.clone();
                let answer = answer.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut first = String::new();
                    if reader.read_line(&mut first).is_err() {
                        return;
                    }
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0; length];
                    let _ = reader.read_exact(&mut body);
                    let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                    let reply = match path.as_str() {
                        "/v1/dictate/pass" => format!(r#"{{"url":"{me}","pass":"p","expires_at":{}}}"#, now_ms() + 600_000),
                        "/v1/dictate" => answer().to_string(),
                        _ => "{}".to_string(),
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                });
            }
        });
        url
    }

    #[test]
    fn an_engine_starts_without_a_speech_model() {
        let (engine, dir) = cloud_only("no-model", Mode::FilterOnly);
        assert!(!engine.has_local_speech());
        // Everything that isn't audio works as usual.
        assert!(engine.history(None, 10).unwrap().is_empty());
        assert!(!engine.rule_text("hello there".into(), context()).unwrap().text.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_cloud_a_dictation_fails_at_once() {
        let _tap = tap_turn();
        let (engine, dir) = cloud_only("no-cloud", Mode::FilterOnly);
        let started = std::time::Instant::now();
        assert_eq!(needs_model(engine.dictate(speech(), context())), NO_CLOUD);
        assert_eq!(needs_model(engine.begin_dictation(context())), NO_CLOUD);
        assert!(started.elapsed() < std::time::Duration::from_millis(500), "fails fast");
        assert!(engine.history(None, 10).unwrap().is_empty(), "nothing is written");
        // Meetings are only transcribed here.
        assert_eq!(needs_model(engine.start_meeting("Standup".into(), None, vec![])), MEETING);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cloud_out_of_reach_says_so_instead_of_an_empty_transcript() {
        let _tap = tap_turn();
        let (engine, dir) = cloud_only("offline", Mode::Cloud);
        engine.set_cloud_dictation(Some(CloudDictation { server_url: "http://127.0.0.1:9".into(), token: "fst_test".into() })).unwrap();
        assert_eq!(needs_model(engine.dictate(speech(), context())), "offline");
        // A dictation transcribed as it's recorded fails the same way at the end.
        engine.begin_dictation(context()).unwrap();
        engine.push_audio(speech()).unwrap();
        assert_eq!(needs_model(engine.finish_dictation()), "offline");
        assert!(engine.history(None, 10).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_password_with_no_speech_model_here_is_not_sent_to_the_cloud() {
        let _tap = tap_turn();
        let (engine, dir) = cloud_only("secure-no-model", Mode::Cloud);
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = hits.clone();
        let url = fake_cloud(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            r#"{"text":"Sent.","raw":"sent","cleaned":true}"#
        });
        engine.set_cloud_dictation(Some(CloudDictation { server_url: url, token: "fst_test".into() })).unwrap();
        let mut secure = context();
        secure.secure = true;
        assert_eq!(needs_model(engine.dictate(speech(), secure.clone())), SECURE_FIELD);
        engine.begin_dictation(secure).unwrap();
        engine.push_audio(speech()).unwrap();
        assert_eq!(needs_model(engine.finish_dictation()), SECURE_FIELD);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(hits.load(Ordering::SeqCst), 0, "nothing reached the server");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unsure_password_with_no_speech_model_here_goes_to_the_cloud_marked_private() {
        let _tap = tap_turn();
        let (engine, dir) = cloud_only("unsure-no-model", Mode::Cloud);
        let url = fake_cloud(|| r#"{"text":"Sent.","raw":"sent","cleaned":true}"#);
        engine.set_cloud_dictation(Some(CloudDictation { server_url: url, token: "fst_test".into() })).unwrap();
        let mut unsure = context();
        unsure.secure = true;
        unsure.secure_unsure = true;
        assert_eq!(engine.dictate(speech(), unsure.clone()).unwrap().text, "Sent.");
        engine.begin_dictation(unsure).unwrap();
        engine.push_audio(speech()).unwrap();
        assert_eq!(engine.finish_dictation().unwrap().text, "Sent.");
        assert!(engine.history(None, 10).unwrap().is_empty(), "kept nowhere");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unsure_password_with_a_speech_model_here_stays_here() {
        let (ctx, local_only) = dictation_context(Context { secure: true, secure_unsure: true, ..context() }, true);
        assert!(local_only && !ctx.secure_may_use_host);
        let (ctx, local_only) = dictation_context(Context { secure: true, secure_unsure: true, ..context() }, false);
        assert!(!local_only && ctx.secure && ctx.secure_may_use_host);
        let (ctx, local_only) = dictation_context(Context { secure: true, ..context() }, false);
        assert!(local_only && !ctx.secure_may_use_host, "known private never goes");
    }

    #[test]
    fn cloud_dictates_with_no_speech_model_and_keeps_history() {
        let _tap = tap_turn();
        use std::time::Duration;

        let (engine, dir) = cloud_only("cloud", Mode::Cloud);
        let (arrived, uploading) = channel();
        let (release, blocked) = channel();
        let delay = Mutex::new(Some((arrived, blocked)));
        let url = fake_cloud(move || {
            let wait = delay.lock().unwrap().take();
            if let Some((arrived, blocked)) = wait {
                arrived.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            r#"{"text":"Hello there.","raw":"hello there","cleaned":true}"#
        });
        engine.set_cloud_dictation(Some(CloudDictation { server_url: url, token: "fst_test".into() })).unwrap();
        let d = std::thread::scope(|scope| {
            let dictating = scope.spawn(|| engine.dictate(speech(), context()).unwrap());
            uploading.recv_timeout(Duration::from_secs(2)).unwrap();
            let (checked, done) = channel();
            let engine = &engine;
            scope.spawn(move || {
                let history = engine.history(None, 10).unwrap();
                let _ = checked.send(history);
            });
            let history = done.recv_timeout(Duration::from_secs(3));
            release.send(()).unwrap();
            assert!(history.expect("history waited for FnSpeak Cloud").is_empty());
            dictating.join().unwrap()
        });
        assert_eq!((d.text.as_str(), d.cloud_fallback.as_deref()), ("Hello there.", None));
        engine.begin_dictation(context()).unwrap();
        engine.push_audio(speech()).unwrap();
        assert_eq!(engine.finish_dictation().unwrap().text, "Hello there.");
        let history = engine.history(None, 10).unwrap();
        assert_eq!(history.len(), 2, "written as normal");
        assert_eq!(history[0].text, "Hello there.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn swapping_the_speech_engine_moves_the_flag_with_it() {
        let _tap = tap_turn();
        let dir = std::env::temp_dir().join(format!("fnspeak-ffi-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // An engine with a recognizer of its own: audio is heard here.
        let engine = FnSpeakEngine::text_only(dir.display().to_string()).unwrap();
        assert!(engine.has_local_speech());
        engine.begin_dictation(context()).unwrap();
        engine.cancel_dictation();
        // Taken away: dictation now needs FnSpeak Cloud, and says so.
        engine.set_speech_engine(SpeechEngine::CloudOnly).unwrap();
        assert!(!engine.has_local_speech());
        assert_eq!(needs_model(engine.begin_dictation(context())), NO_CLOUD);
        // A model that won't load changes nothing: still cloud-only, still a clear failure.
        assert!(engine.set_speech_engine(SpeechEngine::Whisper { model_path: "/nowhere/ggml.bin".into() }).is_err());
        assert!(!engine.has_local_speech());
        assert_eq!(needs_model(engine.dictate(speech(), context())), NO_CLOUD);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_offline_cleanup_model_that_wont_start_leaves_none() {
        let (engine, dir) = cloud_only("offline-cleanup", Mode::Cloud);
        assert!(!engine.has_offline_cleanup());
        let local = LocalModel {
            server_binary: "/nowhere/llama-server".into(),
            model_path: "/nowhere/model.gguf".into(),
            light_model_path: None,
            summary_model_path: None,
            cleanup_only: true,
        };
        assert!(engine.set_offline_cleanup(Some(local)).is_err());
        assert!(!engine.has_offline_cleanup());
        engine.set_offline_cleanup(None).unwrap();
        assert!(!engine.has_offline_cleanup());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn far_side_people_counts_the_invite() {
        assert_eq!(far_side_people(&[]), None);
        assert_eq!(far_side_people(&["Ana".into(), "Ben".into()]), Some(2));
    }

    #[test]
    fn word_pack_matrix_round_trip() {
        let dir = std::env::temp_dir().join(format!("fnspeak-ffi-matrix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let matrix = WordPackMatrix::new(dir.join("word-packs.json").display().to_string());
        let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wordpacks/packs").display().to_string();

        assert!(matrix.migrate(HashMap::from([("phone-apps".to_string(), false)])).unwrap());
        assert!(!matrix.migrate(HashMap::new()).unwrap());
        assert_eq!(matrix.overrides(), HashMap::from([("phone-apps".to_string(), false)]));
        // Signing in to an empty account: the carried-over choice goes up.
        let first = matrix.merge_remote("http://localhost|u1".into(), r#"{"choices":[]}"#.into()).unwrap().expect("a push");
        assert_eq!(vocab::pack_choices::parse_remote(&first).unwrap()[0].updated_at, vocab::pack_choices::CARRIED_OVER_AT);
        matrix.set("phone-apps".into(), "ios".into(), false).unwrap();
        let row = matrix.rows(packs.clone()).unwrap().into_iter().find(|r| r.id == "phone-apps").unwrap();
        assert_eq!(row.ios, WordPackCell::Chosen { enabled: false });
        let own = match PACK_PLATFORM {
            "windows" => row.windows,
            "ios" => row.ios,
            _ => row.macos,
        };
        assert_eq!(own, WordPackCell::Chosen { enabled: false });

        // The server has a newer choice for this platform and none for the
        // iPhone: take the one, push the other.
        let server = format!(r#"{{"choices":[{{"pack_id":"phone-apps","platform":"{PACK_PLATFORM}","enabled":true,"updated_at":5}}]}}"#);
        let push = matrix.merge_remote("http://localhost|u1".into(), server).unwrap().expect("a push");
        let pushed = vocab::pack_choices::parse_remote(&push).unwrap();
        assert_eq!(pushed.iter().map(|c| c.platform.as_str()).collect::<Vec<_>>(), ["ios"]);
        assert_eq!(matrix.overrides(), HashMap::from([("phone-apps".to_string(), true)]));
        assert!(matrix.merge_remote("http://localhost|u1".into(), "nonsense".into()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
