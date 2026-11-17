// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Runs meetings from the tray, the Windows counterpart of
//! MeetingController.swift: starts and stops recording, owns the meeting's
//! audio, and reports where things are in status.json for the dock and the
//! Meetings page, which are processes of their own. The engine calls that
//! block (finishing, summarizing) run on threads of their own in engine.rs.

use super::capture::Capture;
use super::detect::{Change, Detector};
use super::phase::{Phase, Start};
use super::saving;
use super::text::sentence;
use crate::config::Settings;
use crate::engine::{self, Job, Started, Worker};
use crate::ipc::MeetingState;
use crate::notes::store::{local_time, Store};
use chrono::TimeZone;
use fnspeak_core::notes::MeetingStatus;
use std::sync::Arc;

/// The dock's tabs, by the names status.json gives them.
pub const TAB_NOTES: &str = "notes";
pub const TAB_TRANSCRIPT: &str = "transcript";
pub const TAB_SUMMARY: &str = "summary";

/// The meeting being recorded.
struct Recording {
    id: i64,
    started_at: i64,
    since: std::time::Instant,
    capture: Capture,
}

pub struct Controller {
    pub phase: Phase,
    /// The title being asked for, or the meeting's.
    title: String,
    /// While starting, recording or finishing: the meeting's id.
    id: Option<i64>,
    recording: Option<Recording>,
    /// The meeting the dock shows once recording is over.
    finished: Option<i64>,
    error: Option<String>,
    system_audio_note: Option<String>,
    system_audio: bool,
    dock_out: bool,
    dock_tab: &'static str,
    dock_tab_seq: u64,
    summarizing: Vec<i64>,
    summary_problem: Option<(i64, String)>,
    /// System audio is being recorded and hears FnSpeak's own sounds too.
    hears_own_sounds: bool,
    detector: Detector,
    /// The call on offer ("Zoom call", or the calendar event's title), until
    /// when (the event's end; None for one noticed with no event), and
    /// whether it was waved away.
    call: Option<(String, Option<i64>)>,
    call_dismissed: bool,
    /// The calendar event the meeting being set up or recorded is for:
    /// its id and who's in it (MeetingController.Draft).
    draft_event: Option<String>,
    draft_participants: Vec<String>,
    worker: Worker,
    notify: Notify,
}

/// "Meeting Nov 17, 2026 at 9:30 AM", as the Mac names an untitled one.
pub fn default_title() -> String {
    format!("Meeting {}", chrono::Local::now().format("%b %-d, %Y at %-I:%M %p"))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Delete transcripts older than the retention setting, off the tray's
/// thread, as MeetingController.purgeOld does at launch.
pub fn purge_old(days: u32) {
    if days == 0 {
        return;
    }
    let _ = std::thread::Builder::new().name("meeting-purge".into()).spawn(move || {
        let Some(store) = Store::open() else { return };
        let meetings: Vec<(i64, i64, bool)> =
            store.meetings(usize::MAX).iter().map(|m| (m.id, m.started_at, m.status == MeetingStatus::Recording)).collect();
        let removed = saving::expired(&meetings, now(), days).into_iter().filter(|id| store.delete_meeting(*id)).count();
        if removed > 0 {
            log::info!("Deleted {removed} meeting transcripts older than {days} days");
        }
    });
}

/// Save a finished meeting as Markdown in the meetings folder, as
/// Integrations.meetingFinished does when that's on.
fn export(id: i64, folder: String) {
    let _ = std::thread::Builder::new().name("meeting-export".into()).spawn(move || {
        let Some(store) = Store::open() else { return };
        let (Some((meeting, _)), Some(markdown)) = (store.meeting(id), store.meeting_markdown(id)) else { return };
        let day = chrono::Local.timestamp_opt(meeting.started_at, 0).single().map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default();
        let file = saving::Export {
            id,
            title: &meeting.title,
            started_at: meeting.started_at,
            ended_at: meeting.ended_at,
            participants: &meeting.participants,
            markdown: &markdown,
        };
        match saving::write(&file, &day, std::path::Path::new(&folder), local_time) {
            Ok(path) => log::info!("Saved meeting {id} to {}", path.display()),
            Err(e) => log::error!("Couldn't save meeting {id} as Markdown: {e}"),
        }
    });
}

/// News from the audio threads, handed back to the tray's thread.
pub enum Notice {
    /// System audio started (and whether FnSpeak's own sounds are left
    /// out of it), or couldn't.
    SystemAudio(Result<bool, String>),
    /// System audio stopped by itself mid-meeting.
    SystemAudioStopped,
    /// The call detector looked.
    CallChecked(super::detector::CallCheck),
}

pub type Notify = Arc<dyn Fn(Notice) + Send + Sync>;

/// What the tray should do after a call here, beyond writing status.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    /// Say this on the pill.
    Message(String),
    Error(String),
}

impl Controller {
    pub fn new(worker: Worker, notify: Notify) -> Controller {
        Controller {
            phase: Phase::Idle,
            title: String::new(),
            id: None,
            recording: None,
            finished: None,
            error: None,
            system_audio_note: None,
            system_audio: false,
            dock_out: false,
            dock_tab: TAB_TRANSCRIPT,
            dock_tab_seq: 0,
            summarizing: Vec::new(),
            summary_problem: None,
            hears_own_sounds: false,
            detector: Detector::default(),
            call: None,
            call_dismissed: false,
            draft_event: None,
            draft_participants: Vec::new(),
            worker,
            notify,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Recording
    }

    /// The start and stop sounds would land in the meeting's transcript:
    /// only Windows' process loopback leaves them out.
    pub fn hears_own_sounds(&self) -> bool {
        self.is_recording() && self.hears_own_sounds
    }

    /// What the call detector found with nothing on the calendar. Its Offer
    /// is for the tray to announce.
    pub fn call_checked(&mut self, call: Option<&str>) -> Change {
        let change = self.detector.check(call);
        match &change {
            Change::Offer(title) => {
                self.call = Some((title.clone(), None));
                self.call_dismissed = false;
            }
            Change::Withdraw => self.call = None,
            Change::Nothing => {}
        }
        change
    }

    /// A call app in use during a calendar event: offer the event by name,
    /// until it ends (MeetingDetector.check with an event). Any call
    /// noticed without one is over.
    pub fn offer_event(&mut self, title: &str, until: i64) {
        self.detector.check(None);
        self.call = Some((title.to_string(), Some(until)));
        self.call_dismissed = false;
    }

    /// Stop offering any call (suggestions were switched off).
    pub fn withdraw_call(&mut self) {
        self.detector.check(None);
        self.call = None;
    }

    /// There's an event on now: stop counting towards an unscheduled call,
    /// and withdraw one on offer.
    pub fn during_event(&mut self) {
        if self.detector.check(None) == Change::Withdraw {
            self.call = None;
        }
    }

    /// The call the idle pill offers to record, unless it was waved away,
    /// its event is over, or a meeting is under way.
    pub fn prompt(&self) -> Option<String> {
        let (title, until) = self.call.clone()?;
        let over = until.is_some_and(|end| end <= now());
        (!self.call_dismissed && !over && self.phase == Phase::Idle).then_some(title)
    }

    /// "Not this one", or it was taken up.
    pub fn dismiss_call(&mut self) {
        self.call_dismissed = true;
    }

    pub fn notice(&mut self, notice: Notice) {
        if !self.is_recording() {
            return;
        }
        match notice {
            Notice::CallChecked(_) => {}
            Notice::SystemAudio(Ok(excludes_own_sounds)) => self.hears_own_sounds = !excludes_own_sounds,
            Notice::SystemAudio(Err(e)) => {
                log::info!("Meeting: system audio unavailable: {e}");
                self.system_audio_note = Some(format!("System audio unavailable: {e}"));
            }
            Notice::SystemAudioStopped => {
                self.hears_own_sounds = false;
                self.system_audio_note = Some("System audio stopped; only your microphone is being recorded now.".into());
            }
        }
    }

    /// Start a meeting, or show the one under way. With a title (from a
    /// link) recording starts straight away, without asking. `event` is the
    /// calendar event on now, which names the meeting and says who's in it
    /// (MeetingController.draftFromCalendar).
    pub fn request_start(
        &mut self,
        title: Option<String>,
        settings: &Settings,
        engine: &engine::Status,
        event: Option<crate::calendar::Current>,
    ) -> Outcome {
        let title = title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let start = self.phase.start(settings.meeting_ask_title, title.is_some());
        // The dock's Start recording after it asked keeps the draft it showed.
        if self.phase == Phase::Idle {
            self.draft_event = event.as_ref().map(|e| e.id.clone());
            self.draft_participants = event.as_ref().map(|e| e.attendees.clone()).unwrap_or_default();
        }
        let event_title = event.map(|e| e.title);
        if start == Start::ShowDock {
            self.show_dock(None);
            return Outcome::Nothing;
        }
        // The dock's Start recording, after it asked: checked already.
        if self.phase != Phase::Setup {
            match engine {
                engine::Status::Failed(m) => return Outcome::Error(engine::reason(m)),
                engine::Status::Loading => return Outcome::Message("Still loading the speech model".into()),
                engine::Status::Ready { .. } => {}
            }
            if !crate::ui::data::microphone_allowed() {
                return Outcome::Error("Microphone access is off".into());
            }
        }
        if start == Start::AskTitle {
            self.finished = None;
            self.error = None;
            self.title = event_title.unwrap_or_else(default_title);
            self.system_audio = settings.meeting_system_audio;
            self.phase = Phase::Setup;
            self.show_dock(None);
        } else {
            self.begin(title.or(event_title).unwrap_or_else(default_title), settings);
        }
        Outcome::Nothing
    }

    /// The dock's Cancel, or folding it away before recording started.
    pub fn cancel_setup(&mut self) {
        if self.phase == Phase::Setup {
            self.phase = Phase::Idle;
            self.dock_out = false;
            self.draft_event = None;
            self.draft_participants.clear();
        }
    }

    fn begin(&mut self, title: String, settings: &Settings) {
        if !self.phase.can_begin() {
            return;
        }
        self.phase = Phase::Starting;
        self.error = None;
        self.system_audio_note = None;
        self.finished = None;
        self.system_audio = settings.meeting_system_audio;
        self.title = title.clone();
        self.worker.send(Job::StartMeeting {
            title,
            calendar_event_id: self.draft_event.clone(),
            participants: self.draft_participants.clone(),
        });
    }

    /// The engine started the meeting, or couldn't. Opens the audio.
    pub fn started(&mut self, result: Result<Started, String>, settings: &Settings) {
        let meeting = match result {
            Ok(started) => started,
            Err(e) => {
                log::error!("Meeting failed to start: {e}");
                self.phase = Phase::Idle;
                self.error = Some(sentence(&e));
                self.show_dock(None);
                return;
            }
        };
        let capture = match Capture::start(meeting.engine.clone(), &settings.microphone_id) {
            Ok(capture) => capture,
            Err(e) => {
                log::error!("Meeting: microphone failed to start ({e})");
                self.error = Some(format!("Couldn't start the microphone: {e}"));
                self.phase = Phase::Idle;
                self.worker.send(Job::AbandonMeeting { id: meeting.id });
                self.show_dock(None);
                return;
            }
        };
        log::info!("Meeting {} started", meeting.id);
        self.id = Some(meeting.id);
        self.title = meeting.title.clone();
        self.hears_own_sounds = false;
        if settings.meeting_system_audio {
            let (started, stopped) = (self.notify.clone(), self.notify.clone());
            capture.start_system(move |result| started(Notice::SystemAudio(result)), move |_| stopped(Notice::SystemAudioStopped));
        } else {
            self.system_audio_note = Some("System audio is off in Settings, so only your microphone is recorded.".into());
        }
        self.recording = Some(Recording { id: meeting.id, started_at: now(), since: std::time::Instant::now(), capture });
        self.phase = Phase::Recording;
        self.show_dock(Some(TAB_TRANSCRIPT));
    }

    /// Stop recording, then transcribe the rest and summarize.
    pub fn stop(&mut self) {
        if self.phase != Phase::Recording {
            return;
        }
        let Some(recording) = self.recording.take() else { return };
        recording.capture.stop();
        self.phase = Phase::Processing;
        // Stopped from anywhere, the summary turns up in the dock.
        self.show_dock(Some(TAB_SUMMARY));
        self.worker.send(Job::FinishMeeting { id: recording.id });
    }

    /// The summary is written, or the meeting was finished without one.
    pub fn finished(&mut self, id: i64, result: Result<(), String>, kept: bool, settings: &Settings) {
        if let Err(e) = result {
            self.error = Some(sentence(&e));
        }
        self.finished = kept.then_some(id);
        if kept {
            crate::integrations::meeting_finished(id);
        }
        if kept && settings.meeting_auto_export && !settings.meeting_export_folder.is_empty() {
            export(id, settings.meeting_export_folder.clone());
        }
        if self.id == Some(id) {
            self.id = None;
        }
        self.phase = Phase::Idle;
        self.draft_event = None;
        self.draft_participants.clear();
    }

    /// Write a finished meeting's summary again.
    pub fn summarize(&mut self, id: i64) {
        if self.summarizing.contains(&id) {
            return;
        }
        self.summarizing.push(id);
        if self.summary_problem.as_ref().is_some_and(|(m, _)| *m == id) {
            self.summary_problem = None;
        }
        self.worker.send(Job::Summarize(id));
    }

    pub fn summarized(&mut self, id: i64, result: Result<(), String>) {
        self.summarizing.retain(|m| *m != id);
        if let Err(e) = result {
            log::warn!("Meeting {id}: summary failed again: {e}");
            self.summary_problem = Some((id, sentence(&e)));
        }
    }

    // ---- The dock ----

    /// Whether the dock has anything to show (MeetingDock.hasContent).
    fn has_content(&self) -> bool {
        self.phase != Phase::Idle || self.finished.is_some() || self.error.is_some()
    }

    /// Slide the dock out, on `tab` if given. Nothing to show, nothing happens.
    pub fn show_dock(&mut self, tab: Option<&'static str>) {
        if !self.has_content() {
            return;
        }
        if let Some(tab) = tab {
            self.dock_tab = tab;
            self.dock_tab_seq += 1;
        }
        self.dock_out = true;
    }

    /// Fold the dock into the edge. Put away before recording started, the
    /// meeting isn't happening; put away after, it's done with.
    pub fn fold_dock(&mut self) {
        self.dock_out = false;
        self.cancel_setup();
        if self.phase == Phase::Idle {
            self.finished = None;
            self.error = None;
        }
    }

    /// The pill's click while recording: fold the dock in, or bring it out.
    pub fn toggle_dock(&mut self) {
        if self.dock_out {
            self.dock_out = false;
        } else {
            self.show_dock(None);
        }
    }

    /// When recording started, for the pill's clock.
    pub fn recording_since(&self) -> Option<std::time::Instant> {
        self.recording.as_ref().map(|r| r.since)
    }

    pub fn state(&self) -> MeetingState {
        MeetingState {
            phase: self.phase.as_str().into(),
            id: self.id,
            title: self.title.clone(),
            started_at: self.recording.as_ref().map(|r| r.started_at),
            finished_id: self.finished,
            error: self.error.clone(),
            system_audio_note: self.system_audio_note.clone(),
            system_audio: self.system_audio,
            dock_out: self.dock_out,
            dock_tab: self.dock_tab.into(),
            dock_tab_seq: self.dock_tab_seq,
            summarizing: self.summarizing.clone(),
            summary_problem: self.summary_problem.clone(),
            from_calendar: self.draft_event.is_some() && self.phase != Phase::Idle,
            participants: if self.phase == Phase::Idle { Vec::new() } else { self.draft_participants.clone() },
        }
    }
}
