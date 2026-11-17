// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `fnspeak://` links, for scripts, launchers and other apps, read the way
//! URLCommands.swift reads them on the Mac:
//!
//!     fnspeak://note?text=Buy%20milk     save a note
//!     fnspeak://dictate                  start or finish a dictation
//!     fnspeak://open?page=notes          open a page of the main window (also fnspeak://open/notes)
//!     fnspeak://meeting/start?title=…    start a meeting (and meeting/stop, meeting/open?id=…)
//!
//! Two more aren't commands at all but replies to FnSpeak itself, so they're
//! read whether or not links are allowed in Settings: `fnspeak://signin?token=…`
//! (a browser finishing a sign-in) and `fnspeak://pair?…` (pairing a phone).

/// What a link asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Note(String),
    Dictate,
    /// A page of the main window, by its key (`notesPage`, `history`…).
    Open(String),
    StartMeeting(Option<String>),
    StopMeeting,
    OpenMeeting(i64),
    /// The browser handing back a sign-in. The token is only there for an
    /// emailed link.
    SignIn {
        token: Option<String>,
    },
    /// A pairing code's fields, in order.
    Pair(Vec<(String, String)>),
}

impl Link {
    /// Whether other apps send this one, so the "fnspeak:// links" switch in
    /// Settings applies. Sign-in and pairing replies always get through.
    pub fn is_command(&self) -> bool {
        !matches!(self, Link::SignIn { .. } | Link::Pair(_))
    }
}

/// Whether a command-line argument is a link for FnSpeak.
pub fn is_link(arg: &str) -> bool {
    arg.len() >= 8 && arg[..8].eq_ignore_ascii_case("fnspeak:")
}

/// The link's command, or None when it isn't one FnSpeak knows.
pub fn parse(url: &str) -> Option<Link> {
    if !is_link(url) {
        return None;
    }
    let rest = url[8..].trim_start_matches('/');
    let rest = rest.split('#').next().unwrap_or_default();
    let (place, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = place.split_once('/').unwrap_or((place, ""));
    let host = host.to_lowercase();
    let path = path.trim_matches('/').to_lowercase();
    let fields = query_fields(query);
    let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.trim().to_string());
    match (host.as_str(), path.as_str()) {
        ("note", "") | ("note", "new") => field("text").filter(|t| !t.is_empty()).map(Link::Note),
        ("dictate", "") => Some(Link::Dictate),
        ("open", "") => field("page").and_then(|p| page_key(&p)).map(Link::Open),
        ("open", page) => page_key(page).map(Link::Open),
        ("meeting", "start") => Some(Link::StartMeeting(field("title").filter(|t| !t.is_empty()))),
        ("meeting", "stop") => Some(Link::StopMeeting),
        ("meeting", "open") => field("id").and_then(|id| id.parse().ok()).map(Link::OpenMeeting),
        ("signin", _) => Some(Link::SignIn { token: field("token").filter(|t| !t.is_empty()) }),
        ("pair", _) => Some(Link::Pair(fields)),
        _ => None,
    }
}

/// The main window's key for a page named in a link. Short names people
/// would guess map to the window's own keys; anything else passes through
/// if it's a plain word, and the window ignores pages it doesn't have.
fn page_key(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(
        match name.to_lowercase().as_str() {
            "notes" => "notesPage",
            "meetings" => "meetingsPage",
            "settings" => "general",
            _ => name,
        }
        .to_string(),
    )
}

/// `a=1&b=two%20words` as pairs, percent-decoded. A `+` stays a `+`, as
/// Foundation's URLComponents leaves it on the Mac.
fn query_fields(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_notes_like_the_mac() {
        assert_eq!(parse("fnspeak://note?text=Buy%20milk"), Some(Link::Note("Buy milk".into())));
        assert_eq!(parse("FNSPEAK://Note/new?text=caf%C3%A9%20at%203"), Some(Link::Note("café at 3".into())));
        assert_eq!(parse("fnspeak://note?text=a+b"), Some(Link::Note("a+b".into())));
        assert_eq!(parse("fnspeak://note?other=1&text=%20%20hi%20"), Some(Link::Note("hi".into())));
        // No text, nothing to save.
        assert_eq!(parse("fnspeak://note"), None);
        assert_eq!(parse("fnspeak://note?text=%20"), None);
    }

    #[test]
    fn reads_the_other_commands() {
        assert_eq!(parse("fnspeak://dictate"), Some(Link::Dictate));
        assert_eq!(parse("fnspeak://dictate/"), Some(Link::Dictate));
        assert_eq!(parse("fnspeak://meeting/start?title=Standup"), Some(Link::StartMeeting(Some("Standup".into()))));
        assert_eq!(parse("fnspeak://meeting/start"), Some(Link::StartMeeting(None)));
        assert_eq!(parse("fnspeak://meeting/stop"), Some(Link::StopMeeting));
        assert_eq!(parse("fnspeak://meeting/open?id=42"), Some(Link::OpenMeeting(42)));
        assert_eq!(parse("fnspeak://meeting/open?id=x"), None);
        assert_eq!(parse("fnspeak://launch-missiles"), None);
        assert_eq!(parse("https://note?text=hi"), None);
    }

    #[test]
    fn opens_pages_by_short_or_full_name() {
        assert_eq!(parse("fnspeak://open?page=notes"), Some(Link::Open("notesPage".into())));
        assert_eq!(parse("fnspeak://open/history"), Some(Link::Open("history".into())));
        assert_eq!(parse("fnspeak://open/Settings"), Some(Link::Open("general".into())));
        assert_eq!(parse("fnspeak://open?page=dictation"), Some(Link::Open("dictation".into())));
        // Nothing but a plain word goes on to the window.
        assert_eq!(parse("fnspeak://open?page=..%5Cx"), None);
        assert_eq!(parse("fnspeak://open"), None);
    }

    #[test]
    fn keeps_sign_in_and_pairing_apart_from_commands() {
        let signin = parse("fnspeak://signin?token=fsl_abc123").unwrap();
        assert_eq!(signin, Link::SignIn { token: Some("fsl_abc123".into()) });
        assert!(!signin.is_command());
        assert_eq!(parse("fnspeak://signin"), Some(Link::SignIn { token: None }));
        let pair = parse("fnspeak://pair?name=Ryan%27s%20iPhone&port=7070&key=abc-_").unwrap();
        assert_eq!(
            pair,
            Link::Pair(vec![("name".into(), "Ryan's iPhone".into()), ("port".into(), "7070".into()), ("key".into(), "abc-_".into())])
        );
        assert!(!pair.is_command());
        assert!(Link::Dictate.is_command());
    }

    #[test]
    fn tells_links_from_other_arguments() {
        assert!(is_link("fnspeak://note?text=x"));
        assert!(is_link("FnSpeak:dictate"));
        assert!(!is_link("--window"));
        assert!(!is_link("fnspeak"));
    }

    #[test]
    fn decodes_percent_escapes_and_leaves_broken_ones() {
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
    }
}
