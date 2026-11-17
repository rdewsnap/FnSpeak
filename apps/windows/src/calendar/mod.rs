// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Calendars on Windows. The Mac reads them through EventKit; Windows has
//! nothing like it, so FnSpeak reads each calendar's private iCalendar
//! address (Google's "secret address in iCal format", Outlook's published
//! ICS link, an iCloud public calendar), read-only. What it does with the
//! events follows MeetingCalendar.swift and UpcomingMeetings.swift: the
//! event on now names a meeting and lists who's in it, the next one is
//! shown with its join link, and a call during an event is offered by name.

pub mod ics;
pub mod rrule;
pub mod zones;

#[cfg(windows)]
pub mod feeds;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use ics::Event;

/// The event on now, for a meeting's title and who's in it
/// (MeetingCalendar.Event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    /// The event's UID, kept with the meeting as its calendar event id.
    pub id: String,
    pub title: String,
    pub attendees: Vec<String>,
    pub start: i64,
    pub end: i64,
}

/// A meeting on now or coming up, as the window, the tray menu and the
/// pill show it (UpcomingMeeting).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Upcoming {
    /// The event and this occurrence: `uid@start`.
    pub id: String,
    pub title: String,
    /// Unix seconds.
    pub start: i64,
    pub end: i64,
    pub join_url: Option<String>,
}

impl Upcoming {
    pub fn is_now(&self, now: i64) -> bool {
        self.start <= now + 60 && self.end > now
    }

    /// "now", "in 12 min" or "2:30 PM".
    pub fn when(&self, now: i64) -> String {
        if self.is_now(now) {
            return "now".into();
        }
        let minutes = (self.start - now + 59).div_euclid(60);
        if minutes <= 60 {
            return format!("in {minutes} min");
        }
        clock(self.start)
    }

    /// "Zoom", "Google Meet"… for the button, or None without a link.
    pub fn service(&self) -> Option<&'static str> {
        self.join_url.as_deref().and_then(join_service)
    }
}

/// "2:30 PM" in this PC's time.
#[cfg(windows)]
pub fn clock(at: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(at, 0).single().map(|t| t.format("%-I:%M %p").to_string()).unwrap_or_default()
}

#[cfg(not(windows))]
pub fn clock(at: i64) -> String {
    DateTime::from_timestamp(at, 0).map(|t| t.format("%-I:%M %p").to_string()).unwrap_or_default()
}

/// Video call hosts and what to call them (JoinLink).
const HOSTS: &[(&str, &str)] = &[
    ("zoom.us/", "Zoom"),
    ("zoomgov.com/", "Zoom"),
    ("meet.google.com/", "Google Meet"),
    ("teams.microsoft.com/", "Teams"),
    ("teams.live.com/", "Teams"),
    ("webex.com/", "Webex"),
    ("facetime.apple.com/", "FaceTime"),
    ("whereby.com/", "Whereby"),
    ("chime.aws/", "Chime"),
    ("gotomeeting.com/", "GoTo"),
    ("meet.goto.com/", "GoTo"),
    ("around.co/", "Around"),
    ("slack.com/huddle", "Slack"),
];

fn is_call(link: &str) -> bool {
    let lower = link.to_lowercase();
    // zoom.us is also Zoom's website; only meeting paths count.
    if lower.contains("zoom.us/") || lower.contains("zoomgov.com/") {
        return ["/j/", "/my/", "/w/", "/s/"].iter().any(|p| lower.contains(p));
    }
    HOSTS.iter().any(|(host, _)| lower.contains(host))
}

pub fn join_service(url: &str) -> Option<&'static str> {
    let lower = url.to_lowercase();
    HOSTS.iter().find(|(host, _)| lower.contains(host)).map(|(_, name)| *name)
}

/// The first call link in any of the fields, checked in order. Invites
/// wrap links in punctuation and angle brackets; those aren't part of them.
pub fn find_join_link<'a>(fields: impl IntoIterator<Item = &'a str>) -> Option<String> {
    for text in fields {
        let mut rest = text;
        while let Some(at) = rest.find("http") {
            let tail = &rest[at..];
            let scheme_ok = tail.starts_with("http://") || tail.starts_with("https://");
            let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']')).unwrap_or(tail.len());
            let candidate = tail[..end].trim_end_matches(['.', ',', ';', '>']);
            if scheme_ok && is_call(candidate) {
                return Some(candidate.to_string());
            }
            rest = &tail[end.max(4)..];
        }
    }
    None
}

/// Whether an event is the calendar owner's own (an attendee who is "me").
fn is_me(email: &str, owners: &[String]) -> bool {
    owners.iter().any(|o| o.eq_ignore_ascii_case(email))
}

/// The people in an event other than the calendar's owner, by name or
/// address, each once.
fn attendees(event: &Event, owners: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut names = Vec::new();
    for a in &event.attendees {
        if is_me(&a.email, owners) {
            continue;
        }
        let name = if a.name.is_empty() { a.email.clone() } else { a.name.clone() };
        if !name.is_empty() && seen.insert(name.to_lowercase()) {
            names.push(name);
        }
    }
    names
}

/// A feed's events with the addresses that are its owner's.
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub events: Vec<Event>,
    pub owners: Vec<String>,
}

fn title(event: &Event) -> String {
    if event.title.trim().is_empty() {
        "Meeting".into()
    } else {
        event.title.trim().to_string()
    }
}

/// The timed event in progress now; when several overlap, the one that
/// started most recently (MeetingCalendar.current).
pub fn current(sources: &[Source], now: DateTime<Utc>) -> Option<Current> {
    let soon = now + chrono::Duration::seconds(60);
    sources
        .iter()
        .flat_map(|s| s.events.iter().map(move |e| (e, s)))
        .filter(|(e, _)| !e.all_day && e.start <= soon && e.end > now && !e.free && !e.cancelled)
        .max_by_key(|(e, _)| e.start)
        .map(|(e, s)| Current {
            id: e.uid.clone(),
            title: title(e),
            attendees: attendees(e, &s.owners),
            start: e.start.timestamp(),
            end: e.end.timestamp(),
        })
}

/// Timed events on now or starting within `hours`, soonest first, leaving
/// out cancelled ones, ones marked free and ones the owner declined
/// (MeetingCalendar.upcoming).
pub fn upcoming(sources: &[Source], now: DateTime<Utc>, hours: f64, limit: usize) -> Vec<Upcoming> {
    let until = now + chrono::Duration::seconds((hours * 3600.0) as i64);
    let mut found: Vec<(&Event, &Source)> = sources
        .iter()
        .flat_map(|s| s.events.iter().map(move |e| (e, s)))
        .filter(|(e, s)| {
            !e.all_day
                && e.end > now
                && e.start < until
                && !e.cancelled
                && !e.free
                && !e.attendees.iter().any(|a| a.declined && is_me(&a.email, &s.owners))
        })
        .collect();
    found.sort_by_key(|(e, _)| e.start);
    found.dedup_by(|a, b| a.0.uid == b.0.uid && a.0.start == b.0.start);
    found
        .into_iter()
        .take(limit)
        .map(|(e, _)| Upcoming {
            id: format!("{}@{}", e.uid, e.start.timestamp()),
            title: title(e),
            start: e.start.timestamp(),
            end: e.end.timestamp(),
            join_url: find_join_link(e.links.iter().map(String::as_str).chain([e.location.as_str(), e.description.as_str()])),
        })
        .collect()
}

/// The meeting worth putting in front of the user: one that's on now, or
/// the next one if it starts within the hour (UpcomingMeetings.next).
pub fn next(meetings: &[Upcoming], now: i64) -> Option<&Upcoming> {
    meetings.iter().find(|m| m.is_now(now) || m.start - now <= 3600)
}

/// Names for the vocabulary from the last and next 30 days, as
/// PersonalIndexer.indexCalendar picks them: short titles (usually names,
/// like "Corvane standup") and attendees' full names.
pub fn names(sources: &[Source], now: DateTime<Utc>) -> Vec<String> {
    let from = now - chrono::Duration::days(30);
    let to = now + chrono::Duration::days(30);
    let mut terms = std::collections::BTreeSet::new();
    for e in sources.iter().flat_map(|s| s.events.iter()).filter(|e| e.end > from && e.start < to) {
        let title = e.title.trim();
        if !title.is_empty() && title.split_whitespace().count() <= 4 {
            terms.insert(title.to_string());
        }
        for a in &e.attendees {
            if a.name.contains(' ') && !a.name.contains('@') {
                terms.insert(a.name.trim().to_string());
            }
        }
    }
    terms.into_iter().collect()
}

/// The address a feed belongs to, when it says: Google's secret address
/// has the calendar's id (the owner's address, for a main calendar) in its
/// path, and its X-WR-CALNAME is that address too.
pub fn owners(url: &str, calendar_name: &str) -> Vec<String> {
    let mut found = Vec::new();
    let looks_like_email = |s: &str| {
        let parts: Vec<&str> = s.split('@').collect();
        parts.len() == 2 && !parts[0].is_empty() && parts[1].contains('.') && !s.contains(' ')
    };
    if looks_like_email(calendar_name.trim()) {
        found.push(calendar_name.trim().to_lowercase());
    }
    if let Some(rest) = url.split("/calendar/ical/").nth(1) {
        let id = rest.split('/').next().unwrap_or_default().replace("%40", "@");
        if looks_like_email(&id) && !found.contains(&id.to_lowercase()) {
            found.push(id.to_lowercase());
        }
    }
    found
}

#[cfg(test)]
mod tests;
