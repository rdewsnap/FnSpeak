// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Owns the engine, the Windows counterpart of EngineController.swift.
//! Loading models and dictating both block, so they run on a worker thread
//! of their own; results come back through a callback that posts them to
//! the tray's window. Loading runs on yet another thread, so a dictation
//! started while the model loads is told so instead of waiting behind it.

use crate::config::Settings;
use crate::paths;
use fnspeak_ffi::{
    CloudConfig, CloudProvider, Context, Dictation, EngineConfig, FnSpeakEngine, LocalModel, Mode, NoteInput, SpeechEngine, WritingStyle,
};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready { cleanup_warning: Option<String> },
    Failed(String),
}

pub fn mode(name: &str) -> Mode {
    match name {
        "local" => Mode::Local,
        "cloud" => Mode::Cloud,
        "raw" => Mode::Raw,
        _ => Mode::FilterOnly,
    }
}

pub fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Local => "local",
        Mode::Cloud => "cloud",
        Mode::Raw => "raw",
        Mode::FilterOnly => "filterOnly",
    }
}

pub fn writing_style(name: &str) -> Option<WritingStyle> {
    match name {
        "casual" => Some(WritingStyle::Casual),
        "prose" => Some(WritingStyle::Prose),
        "code" => Some(WritingStyle::Code),
        _ => None,
    }
}

fn speech(s: &Settings) -> Result<SpeechEngine, String> {
    if s.speech_engine == "whisper" {
        let file = paths::whisper_model().ok_or("The Whisper speech model isn't downloaded yet.")?;
        return Ok(SpeechEngine::Whisper { model_path: file.display().to_string() });
    }
    let dir = paths::parakeet_model().ok_or("The Parakeet speech model isn't downloaded yet.")?;
    Ok(SpeechEngine::Parakeet { model_dir: dir.display().to_string() })
}

pub fn local_model(s: &Settings) -> Option<LocalModel> {
    let server = paths::llama_server(&s.llama_server_path)?;
    let model = paths::cleanup_model(&s.cleanup_model)?;
    Some(LocalModel {
        server_binary: server.display().to_string(),
        model_path: model.display().to_string(),
        light_model_path: paths::fast_cleanup_model(&s.fast_cleanup_model, Some(&model)).map(|p| p.display().to_string()),
        summary_model_path: paths::summary_model(Some(&model)).map(|p| p.display().to_string()),
        cleanup_only: paths::is_fine_tune(&model),
    })
}

pub fn cloud_config(s: &Settings) -> Option<CloudConfig> {
    let provider = match s.cloud_provider.as_str() {
        "anthropic" => CloudProvider::Anthropic,
        "groq" => CloudProvider::OpenAiCompatible { base_url: "https://api.groq.com/openai/v1".into() },
        "custom" => CloudProvider::OpenAiCompatible { base_url: s.custom_base_url.clone() },
        _ => CloudProvider::FnSpeak { base_url: crate::account::text::api_base(&s.server_url) },
    };
    let key = crate::secret::read(&s.cloud_provider);
    if s.cloud_provider != "custom" && key.as_deref().unwrap_or("").is_empty() {
        return None;
    }
    let light = s.cloud_light_model.trim();
    Some(CloudConfig { provider, api_key: key, model: s.cloud_model.clone(), light_model: (!light.is_empty()).then(|| light.to_string()) })
}

pub fn config(s: &Settings) -> Result<EngineConfig, String> {
    Ok(EngineConfig {
        data_dir: paths::data_dir().display().to_string(),
        speech: speech(s)?,
        mode: mode(&s.mode),
        local: local_model(s),
        cloud: cloud_config(s),
        speaker_model: Some(paths::speaker_model().display().to_string()),
    })
}

/// One line for Home and the menu when cleanup had to fall back.
fn cleanup_warning(s: &Settings, error: &str) -> String {
    if s.mode == "local" && paths::cleanup_model(&s.cleanup_model).is_none() {
        return "Local cleanup needs its model. Using the instant filter until it's downloaded.".into();
    }
    if s.mode == "local" && paths::llama_server(&s.llama_server_path).is_none() {
        return "Local cleanup needs its llama.cpp engine. Using the instant filter until it's downloaded in Cleanup.".into();
    }
    if s.mode == "cloud" && cloud_config(s).is_none() {
        return "Cloud cleanup needs an API key. Using the instant filter until one is saved in Cleanup.".into();
    }
    format!("The cleanup model didn't start ({error}). Using the instant filter.")
}

/// Load the engine as the app does: if the configured cleanup won't start,
/// keep dictating with the rule-based filter and say why.
pub fn load(s: &Settings) -> Result<(Arc<FnSpeakEngine>, Option<String>), String> {
    let config = config(s)?;
    let engine = match FnSpeakEngine::new(config.clone()) {
        Ok(engine) => (engine, None),
        Err(e) if !matches!(config.mode, Mode::FilterOnly | Mode::Raw) => {
            let fallback = EngineConfig { mode: Mode::FilterOnly, local: None, cloud: None, ..config };
            let engine = FnSpeakEngine::new(fallback).map_err(|_| e.to_string())?;
            (engine, Some(cleanup_warning(s, &e.to_string())))
        }
        Err(e) => return Err(e.to_string()),
    };
    let _ = engine.0.purge_history(s.history_days.max(1));
    load_word_packs(&engine.0, s);
    index_projects(&engine.0, s);
    Ok(engine)
}

/// Names from the projects folder, read again at each launch as the Mac does.
fn index_projects(engine: &FnSpeakEngine, s: &Settings) {
    if s.projects_folder.is_empty() || !std::path::Path::new(&s.projects_folder).is_dir() {
        return;
    }
    match fnspeak_ffi::scan_projects(s.projects_folder.clone()) {
        Ok(terms) => {
            let found = engine.replace_terms(fnspeak_ffi::TermSource::Project, terms).unwrap_or(0);
            log::info!("Indexed {found} project names");
        }
        Err(e) => log::warn!("Couldn't index the projects folder: {e}"),
    }
}

fn load_word_packs(engine: &FnSpeakEngine, s: &Settings) {
    let Some(dir) = paths::word_packs_dir() else {
        log::error!("No word packs found next to FnSpeak.exe");
        return;
    };
    // This PC's column of the word pack matrix (sync/word_packs.rs).
    let choices = crate::sync::word_packs::overrides(s);
    match engine.load_word_packs(dir.display().to_string(), choices) {
        Ok(packs) => log::info!("Loaded {} word pack(s)", packs.len()),
        Err(e) => log::error!("Failed loading word packs: {e}"),
    }
}

/// Work for the engine thread.
pub enum Job {
    Load(Box<Settings>),
    /// The cleanup mode, provider or model changed: build a new cleaner.
    /// Asked for while a load is running, it's applied when that finishes.
    Reconfigure(Box<Settings>),
    /// History length or word packs changed. Cheap, and leaves the cleaner
    /// (and its llama-server) alone.
    Refresh(Box<Settings>),
    /// Start a live dictation once the context arrives. UI Automation can
    /// be slow, so it's gathered elsewhere; this waits for it briefly, then
    /// goes on with `fallback`. Audio pushed meanwhile queues behind.
    BeginWith(Receiver<Context>, Box<Context>),
    Push(Vec<f32>),
    /// Finish the running dictation. `audio` is the whole recording, used
    /// if the live session couldn't be started.
    Finish {
        audio: Vec<f32>,
        context: Box<Context>,
        send_command: bool,
        id: u64,
    },
    Cancel,
    /// A whole recording from the phone link: transcribe and clean it up as
    /// a dictation, without touching a live one, and hand the result to
    /// `done`. "Send it" stays as words: it can't press Return on the phone.
    DictateClip {
        audio: Vec<f32>,
        context: Box<Context>,
        done: Box<dyn FnOnce(Result<Dictation, String>) + Send>,
    },
    LearnFromEdit {
        inserted: String,
        edited: String,
    },
    Forget(Vec<(String, String)>),
    /// Have the cleanup model title note `id`, unless it's no longer
    /// titled `current` (someone renamed it meanwhile). Waits for a load.
    Retitle {
        id: i64,
        current: String,
        export_folder: String,
    },
    /// Start recording a meeting. The engine comes back with it, so the
    /// capture threads can feed it audio directly.
    StartMeeting {
        title: String,
        calendar_event_id: Option<String>,
        participants: Vec<String>,
    },
    /// Stop meeting `id`: transcribe what's left and write the summary, on
    /// a thread of its own. Dictation carries on meanwhile.
    FinishMeeting {
        id: i64,
    },
    /// Meeting `id` never got going (the microphone wouldn't open): stop
    /// it and delete it.
    AbandonMeeting {
        id: i64,
    },
    /// Write a finished meeting's summary again.
    Summarize(i64),
    /// Sent by the finishing thread: a reload held back meanwhile can run.
    MeetingEnded,
    /// Replace the team glossary's terms in the vocabulary, or the team
    /// snippets, with what the server has now (sync). Answers on `reply`.
    ReplaceTeamTerms(Vec<String>, Sender<Result<(), String>>),
    ReplaceTeamSnippets(Vec<fnspeak_ffi::TeamSnippetInput>, Sender<Result<(), String>>),
    /// Names from the calendars, in place of the last ones (PersonalIndexer.indexCalendar).
    ReplaceCalendarTerms(Vec<String>),
    Shutdown,
    Loaded(Result<(Arc<FnSpeakEngine>, Option<String>), String>),
}

/// What the engine thread reports.
pub enum Event {
    Status(Status),
    Dictated {
        id: u64,
        result: Result<Dictation, String>,
    },
    Learned(Vec<(String, String)>),
    MeetingStarted(Result<Started, String>),
    /// Meeting `id`'s summary is written, or it failed (the transcript is
    /// still saved when the meeting is still there: `kept`).
    MeetingFinished {
        id: i64,
        result: Result<(), String>,
        kept: bool,
    },
    Summarized {
        id: i64,
        result: Result<(), String>,
    },
    ShutDown,
}

/// A meeting the engine started, and the engine, so the capture threads can
/// feed it audio directly.
pub struct Started {
    pub id: i64,
    pub title: String,
    pub engine: Arc<FnSpeakEngine>,
}

type Report = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Clone)]
pub struct Worker {
    tx: Sender<Job>,
}

impl Worker {
    pub fn spawn(report: impl Fn(Event) + Send + Sync + 'static) -> Worker {
        let (tx, rx) = channel();
        let loader_tx = tx.clone();
        let report: Report = Arc::new(report);
        std::thread::Builder::new().name("engine".into()).spawn(move || run(rx, loader_tx, report)).expect("engine thread");
        Worker { tx }
    }

    pub fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }
}

fn run(rx: Receiver<Job>, me: Sender<Job>, report: Report) {
    let mut engine: Option<Arc<FnSpeakEngine>> = None;
    let mut session = false;
    let mut started_context: Option<Context> = None;
    let mut loading = false;
    // A meeting is being recorded or finished on this engine. Reloading
    // would drop it mid-sentence, so a reload waits for it.
    let mut meeting = false;
    // A reload asked for while one is running starts when it ends.
    let mut queued_load: Option<Box<Settings>> = None;
    // Likewise a cleanup change made while loading: the load is running
    // with the old settings, so the change has to be applied after it.
    let mut queued_reconfigure: Option<Box<Settings>> = None;
    // Notes saved while the engine loads get their titles once it's up.
    let mut queued_retitles: Vec<(i64, String, String)> = Vec::new();
    let start_load = |settings: Box<Settings>| {
        report(Event::Status(Status::Loading));
        let me = me.clone();
        std::thread::Builder::new()
            .name("engine-load".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let result = load(&settings);
                match &result {
                    Ok(_) => {
                        log::info!("Engine ready ({}, {}) in {} ms", settings.speech_engine, settings.mode, started.elapsed().as_millis())
                    }
                    Err(e) => log::error!("Engine failed to load: {e}"),
                }
                let _ = me.send(Job::Loaded(result));
            })
            .expect("loader thread");
    };
    while let Ok(job) = rx.recv() {
        match job {
            Job::Load(settings) => {
                // A load reads every setting, so it covers any queued change.
                queued_reconfigure = None;
                if loading || meeting {
                    queued_load = Some(settings);
                } else {
                    loading = true;
                    // Let go of the old engine first: its cleanup server and
                    // model memory shouldn't overlap the new one's.
                    if let Some(old) = engine.take() {
                        old.shutdown();
                    }
                    session = false;
                    start_load(settings);
                }
            }
            Job::Loaded(result) => {
                loading = false;
                match result {
                    Ok((e, warning)) => {
                        for (id, current, folder) in queued_retitles.drain(..) {
                            retitle(e.clone(), id, current, folder);
                        }
                        engine = Some(e);
                        if queued_load.is_none() && queued_reconfigure.is_none() {
                            report(Event::Status(Status::Ready { cleanup_warning: warning }));
                        }
                    }
                    Err(e) => report(Event::Status(Status::Failed(e))),
                }
                if let Some(settings) = queued_load.take() {
                    loading = true;
                    if let Some(old) = engine.take() {
                        old.shutdown();
                    }
                    start_load(settings);
                } else if let Some(settings) = queued_reconfigure.take() {
                    let _ = me.send(Job::Reconfigure(settings));
                }
            }
            Job::Reconfigure(settings) => {
                if loading {
                    queued_reconfigure = Some(settings);
                    continue;
                }
                let Some(e) = &engine else { continue };
                let result = e.configure_cleanup(mode(&settings.mode), local_model(&settings), cloud_config(&settings));
                let warning = match result {
                    Ok(()) => None,
                    Err(err) => {
                        let _ = e.configure_cleanup(Mode::FilterOnly, None, None);
                        Some(cleanup_warning(&settings, &err.to_string()))
                    }
                };
                let _ = e.purge_history(settings.history_days.max(1));
                load_word_packs(e, &settings);
                report(Event::Status(Status::Ready { cleanup_warning: warning }));
            }
            Job::Refresh(settings) => {
                if let Some(e) = &engine {
                    let _ = e.purge_history(settings.history_days.max(1));
                    load_word_packs(e, &settings);
                }
            }
            Job::BeginWith(arrives, fallback) => {
                session = false;
                let context = arrives.recv_timeout(std::time::Duration::from_millis(400)).unwrap_or(*fallback);
                // Kept for finishing without a live session, so cleanup
                // still sees the text before the cursor.
                started_context = Some(context.clone());
                if let Some(e) = &engine {
                    match e.begin_dictation(context) {
                        Ok(()) => session = true,
                        Err(err) => log::error!("Couldn't start live transcription: {err}"),
                    }
                }
            }
            Job::Push(samples) => {
                if let (Some(e), true) = (&engine, session) {
                    if let Err(err) = e.push_audio(samples) {
                        // The audio stays in the session; finishing tries it again.
                        log::error!("Live transcription failed: {err}");
                    }
                }
            }
            Job::Finish { audio, context, send_command, id } => {
                let result = match &engine {
                    None if loading => Err("Still loading the speech model".to_string()),
                    None => Err("The speech model isn't loaded".to_string()),
                    Some(e) => {
                        e.set_send_command(send_command);
                        let live = std::mem::take(&mut session);
                        let context = started_context.take().unwrap_or(*context);
                        let r = if live { e.finish_dictation() } else { e.dictate(audio, context) };
                        r.map_err(|err| err.to_string())
                    }
                };
                report(Event::Dictated { id, result });
            }
            Job::DictateClip { audio, context, done } => {
                let result = match &engine {
                    None if loading => Err("Still loading the speech model".to_string()),
                    None => Err("The speech model isn't loaded".to_string()),
                    Some(e) => {
                        e.set_send_command(false);
                        e.dictate(audio, *context).map_err(|err| err.to_string())
                    }
                };
                done(result);
            }
            Job::Cancel => {
                session = false;
                started_context = None;
                if let Some(e) = &engine {
                    e.cancel_dictation();
                }
            }
            Job::LearnFromEdit { inserted, edited } => {
                if let Some(e) = &engine {
                    match e.learn_from_edit(inserted, edited) {
                        Ok(learned) if !learned.is_empty() => {
                            report(Event::Learned(learned.into_iter().map(|c| (c.heard, c.corrected)).collect()))
                        }
                        Ok(_) => {}
                        Err(err) => log::error!("Failed learning from an edit: {err}"),
                    }
                }
            }
            Job::Forget(corrections) => {
                if let Some(e) = &engine {
                    for (heard, corrected) in corrections {
                        let _ = e.forget_correction(heard, corrected);
                    }
                }
            }
            Job::Retitle { id, current, export_folder } => match &engine {
                Some(e) => retitle(e.clone(), id, current, export_folder),
                None if loading => queued_retitles.push((id, current, export_folder)),
                None => log::info!("Kept note {id}'s first-line title: the engine isn't loaded"),
            },
            Job::StartMeeting { title, calendar_event_id, participants } => {
                let result = match &engine {
                    None if loading => Err("Still loading the speech model".to_string()),
                    None => Err("The speech model isn't loaded".to_string()),
                    Some(e) => e
                        .start_meeting(title, calendar_event_id, participants)
                        .map(|m| Started { id: m.id, title: m.title, engine: e.clone() })
                        .map_err(|err| err.to_string()),
                };
                meeting = result.is_ok();
                report(Event::MeetingStarted(result));
            }
            Job::FinishMeeting { id } => match &engine {
                Some(e) => finish_meeting(e.clone(), id, report.clone(), me.clone()),
                None => {
                    meeting = false;
                    report(Event::MeetingFinished { id, result: Err("The speech model isn't loaded".into()), kept: false });
                }
            },
            Job::AbandonMeeting { id } => {
                if let Some(e) = engine.clone() {
                    let me = me.clone();
                    let _ = std::thread::Builder::new().name("meeting-abandon".into()).spawn(move || {
                        let _ = e.finish_meeting();
                        let _ = e.delete_meeting(id);
                        let _ = me.send(Job::MeetingEnded);
                    });
                } else {
                    meeting = false;
                }
            }
            Job::Summarize(id) => match engine.clone() {
                Some(e) => {
                    let report = report.clone();
                    let _ = std::thread::Builder::new().name("meeting-summary".into()).spawn(move || {
                        let started = std::time::Instant::now();
                        let result = e.summarize_meeting(id).map(|_| ()).map_err(|err| err.to_string());
                        log::info!("Summarized meeting {id} again in {} ms", started.elapsed().as_millis());
                        report(Event::Summarized { id, result });
                    });
                }
                None => report(Event::Summarized {
                    id,
                    result: Err(if loading { "Still loading the speech model".into() } else { "The speech model isn't loaded".into() }),
                }),
            },
            Job::MeetingEnded => {
                meeting = false;
                if let (Some(settings), false) = (queued_load.take(), loading) {
                    loading = true;
                    if let Some(old) = engine.take() {
                        old.shutdown();
                    }
                    session = false;
                    start_load(settings);
                }
            }
            Job::ReplaceTeamTerms(terms, reply) => {
                let result = match &engine {
                    Some(e) => e.replace_terms(fnspeak_ffi::TermSource::Team, terms).map(|_| ()).map_err(|err| err.to_string()),
                    None => Err("The speech model isn't loaded".into()),
                };
                let _ = reply.send(result);
            }
            Job::ReplaceTeamSnippets(snippets, reply) => {
                let result = match &engine {
                    Some(e) => e.replace_team_snippets(snippets).map(|_| ()).map_err(|err| err.to_string()),
                    None => Err("The speech model isn't loaded".into()),
                };
                let _ = reply.send(result);
            }
            Job::ReplaceCalendarTerms(terms) => {
                if let Some(e) = &engine {
                    match e.replace_terms(fnspeak_ffi::TermSource::Calendar, terms) {
                        Ok(n) => log::info!("Indexed {n} names from calendars"),
                        Err(err) => log::warn!("Couldn't index calendar names: {err}"),
                    }
                }
            }
            Job::Shutdown => {
                if let Some(e) = engine.take() {
                    e.shutdown();
                }
                report(Event::ShutDown);
                return;
            }
        }
    }
}

/// Finish a meeting, as MeetingController.stop does on its queue: the rest
/// of the transcript, then the summary, which can take a minute with a
/// local model. On a thread of its own so dictation goes on meanwhile.
fn finish_meeting(engine: Arc<FnSpeakEngine>, id: i64, report: Report, me: Sender<Job>) {
    let spawned = std::thread::Builder::new().name("meeting-finish".into()).spawn(move || {
        let started = std::time::Instant::now();
        let result = engine.finish_meeting().map(|_| ()).map_err(|e| e.to_string());
        match &result {
            Ok(_) => log::info!("Meeting {id} summarized in {} ms", started.elapsed().as_millis()),
            Err(e) => log::error!("Meeting {id} didn't finish cleanly: {e}"),
        }
        // On failure the transcript is still saved; show what there is.
        let kept = result.is_ok() || engine.meeting(id).ok().flatten().is_some();
        report(Event::MeetingFinished { id, result, kept });
        let _ = me.send(Job::MeetingEnded);
    });
    if let Err(e) = spawned {
        log::error!("Couldn't start finishing meeting {id}: {e}");
    }
}

/// Title a note with the cleanup model, as NotesBar.swift does by saving it
/// again with an empty title. On a thread of its own: the model can take a
/// few seconds, and a dictation shouldn't wait behind it.
fn retitle(engine: Arc<FnSpeakEngine>, id: i64, current: String, export_folder: String) {
    let spawned = std::thread::Builder::new().name("retitle".into()).spawn(move || {
        let Some(store) = crate::notes::store::Store::open() else { return };
        let Some(note) = store.note(id) else { return };
        if note.title != current {
            log::info!("Note {id} was renamed meanwhile; keeping its title");
            return;
        }
        let input = NoteInput {
            title: String::new(),
            body_md: note.body_md,
            source: note.source.into(),
            meeting_id: note.meeting_id,
            tags: note.tags,
            pinned: note.pinned,
        };
        let started = std::time::Instant::now();
        match engine.update_note(id, input) {
            Ok(_) => {
                log::info!("Wrote a title for note {id} in {} ms", started.elapsed().as_millis());
                if let Some(note) = store.note(id) {
                    crate::notes::store::export_note(&note, &export_folder);
                    crate::integrations::note_updated(&note);
                }
            }
            Err(e) => log::info!("Kept note {id}'s first-line title: {e}"),
        }
    });
    if let Err(e) = spawned {
        log::error!("Couldn't start titling a note: {e}");
    }
}

/// The pill's one-line reason for a failure, like Overlay.reason on the Mac.
pub fn reason(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("model")
        && (lower.contains("no whisper")
            || lower.contains("no parakeet")
            || lower.contains("not found")
            || lower.contains("no such file")
            || lower.contains("missing"))
    {
        return "Model not found".into();
    }
    let line = text.lines().next().unwrap_or(text);
    if line.chars().count() > 70 {
        format!("{}…", line.chars().take(67).collect::<String>())
    } else {
        line.to_string()
    }
}
