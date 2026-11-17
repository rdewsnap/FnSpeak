// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The calendar addresses themselves: kept encrypted with the API keys
//! (each works like a password to its calendar), fetched off the tray's
//! thread, and never written to the log.

use super::{ics, owners, Source};
use crate::secret;
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

/// Fetch every feed this often. EventKit on the Mac is read every minute
/// from what macOS already synced; here each read is a download, so the
/// minute is spent on working out what's on from the last download.
pub const FETCH_EVERY: Duration = Duration::from_secs(5 * 60);
/// Biggest feed taken. A busy calendar over years is a few megabytes.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

fn account(id: &str) -> String {
    format!("calendar-feed-{id}")
}

pub fn read_url(id: &str) -> Option<String> {
    secret::read(&account(id))
}

pub fn save_url(id: &str, url: &str) -> std::io::Result<()> {
    secret::write(&account(id), url)
}

pub fn forget_url(id: &str) {
    let _ = secret::write(&account(id), "");
}

/// A new feed's id: random, so it says nothing about the address.
pub fn new_id() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 6];
    let _ = ring::rand::SystemRandom::new().fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The address as it's fetched: `webcal://` is https, and plain http is
/// only taken for this PC (a test server), never for a real calendar.
pub fn normalize(text: &str) -> Result<String, &'static str> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let url =
        if let Some(rest) = lower.strip_prefix("webcal://").map(|_| &text[9..]) { format!("https://{rest}") } else { text.to_string() };
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") && url.len() > 12 {
        return Ok(url);
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        let host = rest.split(['/', ':', '?']).next().unwrap_or_default();
        if matches!(host, "localhost" | "127.0.0.1") || rest.starts_with("[::1]") {
            return Ok(url);
        }
        return Err("That address isn't https. Copy the private address again; calendars give out https or webcal links.");
    }
    Err("That doesn't look like a calendar address. It should start with https:// or webcal://.")
}

/// Which service an address is from, for the right card.
pub fn service(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.contains("calendar.google.com") || lower.contains("google.com/calendar") {
        "google"
    } else if lower.contains("outlook.") || lower.contains("office365.com") || lower.contains("live.com") || lower.contains("office.com") {
        "outlook"
    } else if lower.contains("icloud.com") {
        "icloud"
    } else {
        "other"
    }
}

/// What a fetch of one feed came to.
pub struct Fetched {
    pub id: String,
    pub result: Result<(Source, String), String>,
    /// Unix seconds.
    pub at: i64,
}

fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

/// Download and read one feed. Errors say what went wrong without the
/// address, which is secret.
pub fn fetch(url: &str) -> Result<(Source, String), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("FnSpeak/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let response = client.get(url).send().map_err(|e| {
        if e.is_timeout() {
            "The calendar didn't answer in time.".to_string()
        } else if e.is_connect() {
            "Couldn't reach the calendar. Check the internet connection.".to_string()
        } else {
            format!("Couldn't download the calendar ({}).", e.without_url())
        }
    })?;
    let status = response.status();
    if status.as_u16() == 404 || status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(format!(
            "The calendar said the address is no longer valid (HTTP {}). Copy its private address again.",
            status.as_u16()
        ));
    }
    if !status.is_success() {
        return Err(format!("The calendar answered HTTP {}.", status.as_u16()));
    }
    let mut body = Vec::new();
    use std::io::Read;
    response.take(MAX_BYTES).read_to_end(&mut body).map_err(|e| format!("The download broke off ({e})."))?;
    let text = String::from_utf8_lossy(&body);
    if !text.trim_start_matches('\u{feff}').trim_start().to_ascii_uppercase().starts_with("BEGIN:VCALENDAR") {
        return Err("That address doesn't give a calendar. Use the private address in iCal (.ics) format.".into());
    }
    let at = now();
    let feed = ics::parse(&text, at - chrono::Duration::days(31), at + chrono::Duration::days(31));
    let owners = owners(url, &feed.name);
    Ok((Source { events: feed.events, owners }, feed.name))
}

/// Fetches feeds on a thread of its own and hands back what each came to.
pub struct Runner {
    tx: Sender<Vec<(String, String)>>,
}

impl Runner {
    pub fn spawn(report: impl Fn(Vec<Fetched>) + Send + 'static) -> Runner {
        let (tx, rx) = channel::<Vec<(String, String)>>();
        let _ = std::thread::Builder::new().name("calendars".into()).spawn(move || {
            while let Ok(mut feeds) = rx.recv() {
                // Only the latest list matters when several requests piled up.
                while let Ok(newer) = rx.try_recv() {
                    feeds = newer;
                }
                let results = feeds
                    .into_iter()
                    .map(|(id, url)| {
                        let started = std::time::Instant::now();
                        let result = fetch(&url);
                        match &result {
                            Ok((source, _)) => log::info!(
                                "Calendar {id}: {} events in the next and last month ({} ms)",
                                source.events.len(),
                                started.elapsed().as_millis()
                            ),
                            Err(e) => log::warn!("Calendar {id}: {e}"),
                        }
                        Fetched { id, result, at: now().timestamp() }
                    })
                    .collect();
                report(results);
            }
        });
        Runner { tx }
    }

    /// Fetch these feeds (id and address) now.
    pub fn fetch(&self, feeds: Vec<(String, String)>) {
        let _ = self.tx.send(feeds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_https_and_webcal_and_only_local_http() {
        assert_eq!(
            normalize(" webcal://p01-caldav.icloud.com/published/2/abc "),
            Ok("https://p01-caldav.icloud.com/published/2/abc".into())
        );
        assert_eq!(normalize("WEBCAL://x.example.com/a.ics"), Ok("https://x.example.com/a.ics".into()));
        assert!(normalize("https://calendar.google.com/calendar/ical/a/private-b/basic.ics").is_ok());
        assert!(normalize("http://127.0.0.1:8123/work.ics").is_ok());
        assert!(normalize("http://localhost/work.ics").is_ok());
        assert!(normalize("http://calendar.example.com/a.ics").is_err());
        assert!(normalize("calendar.google.com/x").is_err());
        assert!(normalize("").is_err());
    }

    #[test]
    fn tells_the_services_apart() {
        assert_eq!(service("https://calendar.google.com/calendar/ical/x/private-y/basic.ics"), "google");
        assert_eq!(service("https://outlook.office365.com/owa/calendar/a/b/calendar.ics"), "outlook");
        assert_eq!(service("https://outlook.live.com/owa/calendar/a/b/calendar.ics"), "outlook");
        assert_eq!(service("https://p01-caldav.icloud.com/published/2/abc"), "icloud");
        assert_eq!(service("http://127.0.0.1:8123/a.ics"), "other");
    }

    #[test]
    fn ids_are_random_hex() {
        let (a, b) = (new_id(), new_id());
        assert_eq!(a.len(), 12);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
