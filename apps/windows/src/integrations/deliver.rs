// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sending webhook events: fire and forget, each on a thread of its own so
//! a slow endpoint and its retries never hold anything up.

use super::webhook::{self, ActionItemData, Event, MeetingData, NoteData};
use crate::config::Settings;
use crate::{paths, secret};
use fnspeak_core::notes::{Meeting, Note};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

fn note_data(note: &Note) -> NoteData {
    NoteData {
        id: note.id,
        title: note.title.clone(),
        body_md: note.body_md.clone(),
        tags: note.tags.clone(),
        pinned: note.pinned,
        source: note.source.as_str().into(),
        meeting_id: note.meeting_id,
        created_at: note.created_at,
        updated_at: note.updated_at,
    }
}

fn meeting_data(meeting: &Meeting) -> MeetingData {
    MeetingData {
        id: meeting.id,
        title: meeting.title.clone(),
        started_at: meeting.started_at,
        ended_at: meeting.ended_at,
        participants: meeting.participants.clone(),
        calendar_event_id: meeting.calendar_event_id.clone(),
        summary_md: meeting.summary_md.clone(),
        action_items: meeting
            .action_items
            .iter()
            .map(|a| ActionItemData { task: a.task.clone(), owner: a.owner.clone(), due: a.due.clone(), done: a.done })
            .collect(),
        transcript_md: meeting.raw_transcript_md.clone(),
    }
}

fn settings() -> Settings {
    Settings::load(&paths::settings_file())
}

/// Send `event` if a URL is set and the event is switched on.
fn post(event: Event, data: Value) {
    let s = settings();
    if !webhook::enabled(&s.webhook_url, &s.webhook_disabled_events, event) {
        return;
    }
    let spawned = std::thread::Builder::new().name("webhook".into()).spawn(move || {
        let _ = send(event.as_str(), data);
    });
    if let Err(e) = spawned {
        log::error!("Couldn't start the webhook: {e}");
    }
}

pub fn note_created(note: &Note) {
    post(Event::NoteCreated, webhook::data(&note_data(note)));
}

/// Queued, and sent once the note hasn't changed for a few seconds.
pub fn note_updated(note: &Note) {
    if let Ok(tx) = updates().lock() {
        let _ = tx.send(note_data(note));
    }
}

/// A meeting was recorded and summarized (or the summary failed and only
/// the transcript is there). Read from notes.db off the caller's thread.
pub fn meeting_finished(id: i64) {
    let s = settings();
    if !webhook::enabled(&s.webhook_url, &s.webhook_disabled_events, Event::MeetingFinished) {
        return;
    }
    let _ = std::thread::Builder::new().name("webhook".into()).spawn(move || {
        let Some(meeting) = crate::notes::store::Store::open().and_then(|s| s.meeting(id)).map(|(m, _)| m) else { return };
        let _ = send(Event::MeetingFinished.as_str(), webhook::data(&meeting_data(&meeting)));
    });
}

/// The thread that holds note.updated until typing stops.
fn updates() -> &'static Mutex<Sender<NoteData>> {
    static TX: OnceLock<Mutex<Sender<NoteData>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<NoteData>();
        let _ = std::thread::Builder::new().name("webhook-updates".into()).spawn(move || {
            let mut pending: HashMap<i64, (Instant, NoteData)> = HashMap::new();
            loop {
                let now = Instant::now();
                let wait = pending.values().map(|(due, _)| due.saturating_duration_since(now)).min();
                let received = match wait {
                    Some(wait) => rx.recv_timeout(wait),
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match received {
                    Ok(note) => {
                        pending.insert(note.id, (Instant::now() + webhook::UPDATE_DELAY, note));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let now = Instant::now();
                let due: Vec<i64> = pending.iter().filter(|(_, (at, _))| *at <= now).map(|(id, _)| *id).collect();
                for id in due {
                    if let Some((_, note)) = pending.remove(&id) {
                        post(Event::NoteUpdated, webhook::data(&note));
                    }
                }
            }
        });
        Mutex::new(tx)
    })
}

/// Post any event name now, with retries, and wait for the outcome: the
/// last HTTP status, or why there was no answer. For the settings' Send
/// test as well as the events.
pub fn send(event: &str, data: Value) -> Result<u16, String> {
    let s = settings();
    let Some(url) = webhook::endpoint(&s.webhook_url) else { return Err("That doesn't look like an http or https URL.".into()) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let body = webhook::body(event, &crate::notes::export::iso8601(now, 0), data);
    let secret = secret::read(webhook::SECRET_ACCOUNT);
    let client = reqwest::blocking::Client::builder().timeout(webhook::TIMEOUT).build().map_err(|e| e.to_string())?;
    let mut retry = 0;
    loop {
        let mut request = client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(webhook::EVENT_HEADER, event)
            .header(reqwest::header::USER_AGENT, format!("FnSpeak/{}", env!("CARGO_PKG_VERSION")))
            .body(body.clone());
        if let Some(secret) = &secret {
            request = request.header(webhook::SIGNATURE_HEADER, format!("sha256={}", webhook::signature(&body, secret)));
        }
        let (status, error) = match request.send() {
            Ok(response) => (Some(response.status().as_u16()), None),
            // Without the URL: it can carry a token of the endpoint's.
            Err(e) => (None, Some(e.without_url().to_string())),
        };
        if webhook::retryable(status) && retry < webhook::RETRIES {
            std::thread::sleep(webhook::retry_delay(retry));
            retry += 1;
            continue;
        }
        if let Some(error) = &error {
            log::error!("Webhook {event} failed: {error}");
        } else if let Some(status) = status.filter(|s| !(200..300).contains(s)) {
            log::error!("Webhook {event} got HTTP {status}");
        }
        return status.ok_or_else(|| error.unwrap_or_else(|| "No answer".into()));
    }
}
