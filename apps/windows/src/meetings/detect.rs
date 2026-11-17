// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Noticing a call, after MeetingDetector.swift. During a calendar event, a
//! call app in use is enough, and the event is offered by name. With
//! nothing on the calendar there's less to go on: a call app that is plainly
//! mid-call (by its window titles) while something other than FnSpeak has
//! the microphone, for two checks running. It only ever suggests; recording
//! starts when you say so.
//!
//! Plain rules over what's on screen, tested everywhere; detector.rs reads
//! the windows and the microphone.

/// A visible top-level window: its exe's file name and its title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub exe: String,
    pub title: String,
}

impl Window {
    pub fn new(exe: &str, title: &str) -> Window {
        Window { exe: exe.to_lowercase(), title: title.to_string() }
    }
}

/// Call apps that stay open all day, so they only count with a call window
/// up: (exe, name, what a call window's title contains).
const CALL_WINDOWS: [(&str, &str, &[&str]); 2] =
    [("zoom.exe", "Zoom", &["Zoom Meeting", "Zoom Webinar"]), ("slack.exe", "Slack", &["Huddle"])];

/// Call apps that count whenever they're open with the microphone in use.
const CALL_APPS: [(&str, &str); 6] = [
    ("ms-teams.exe", "Microsoft Teams"),
    ("teams.exe", "Microsoft Teams"),
    ("webex.exe", "Webex"),
    ("ciscocollabhost.exe", "Webex"),
    ("atmgr.exe", "Webex"),
    ("webexmta.exe", "Webex"),
];

/// Browsers whose window titles can show a call (Meet, Teams on the web).
const BROWSERS: [(&str, &str); 7] = [
    ("chrome.exe", "Google Chrome"),
    ("msedge.exe", "Microsoft Edge"),
    ("firefox.exe", "Firefox"),
    ("brave.exe", "Brave"),
    ("arc.exe", "Arc"),
    ("opera.exe", "Opera"),
    ("vivaldi.exe", "Vivaldi"),
];

const BROWSER_CALL_TITLES: [&str; 6] = ["Meet - ", "Meet – ", "meet.google.com", "Microsoft Teams", "Zoom Meeting", "Whereby"];

/// The call app that looks mid-call, wherever it is on screen.
pub fn app_in_call(windows: &[Window]) -> Option<&'static str> {
    for window in windows {
        let exe = window.exe.as_str();
        if let Some((_, name, titles)) = CALL_WINDOWS.iter().find(|(e, _, _)| *e == exe) {
            if titles.iter().any(|t| window.title.contains(t)) {
                return Some(name);
            }
        } else if let Some((_, name)) = CALL_APPS.iter().find(|(e, _)| *e == exe) {
            return Some(name);
        } else if let Some((_, name)) = BROWSERS.iter().find(|(e, _)| *e == exe) {
            if BROWSER_CALL_TITLES.iter().any(|t| window.title.contains(t)) {
                return Some(name);
            }
        }
    }
    None
}

/// The call app in use, during a calendar event (MeetingDetector's
/// callAppInUse): a call app or a browser showing a call in front, or with
/// the microphone in use elsewhere, one anywhere on screen. Looser than
/// `app_in_call`, since the calendar already says there's a meeting.
pub fn app_in_use(front: Option<&Window>, windows: &[Window], mic_elsewhere: bool) -> Option<&'static str> {
    let named = |w: &Window| -> Option<&'static str> {
        let exe = w.exe.as_str();
        if let Some((_, name, _)) = CALL_WINDOWS.iter().find(|(e, _, _)| *e == exe) {
            return Some(name);
        }
        if let Some((_, name)) = CALL_APPS.iter().find(|(e, _)| *e == exe) {
            return Some(name);
        }
        BROWSERS.iter().find(|(e, _)| *e == exe).filter(|_| BROWSER_CALL_TITLES.iter().any(|t| w.title.contains(t))).map(|(_, name)| *name)
    };
    if let Some(app) = front.and_then(named) {
        return Some(app);
    }
    if !mic_elsewhere {
        return None;
    }
    windows.iter().find_map(named)
}

/// What changed after a check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// Offer to record "Zoom call".
    Offer(String),
    /// The call is over, or never was one: stop offering it.
    Withdraw,
}

/// Checks in a row that looked like a call, and whether one is on offer.
#[derive(Debug, Default)]
pub struct Detector {
    checks: u32,
    offered: bool,
}

impl Detector {
    /// `call` is the app that looks mid-call while the microphone is in use
    /// elsewhere, or None. It has to look like that twice running.
    pub fn check(&mut self, call: Option<&str>) -> Change {
        let Some(app) = call else {
            self.checks = 0;
            if std::mem::take(&mut self.offered) {
                return Change::Withdraw;
            }
            return Change::Nothing;
        };
        self.checks += 1;
        if self.checks != 2 {
            return Change::Nothing;
        }
        self.offered = true;
        Change::Offer(format!("{app} call"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_and_slack_count_only_with_a_call_window() {
        assert_eq!(app_in_call(&[Window::new("Zoom.exe", "Zoom Workplace")]), None);
        assert_eq!(app_in_call(&[Window::new("Zoom.exe", "Zoom Workplace"), Window::new("Zoom.exe", "Zoom Meeting")]), Some("Zoom"));
        assert_eq!(app_in_call(&[Window::new("zoom.exe", "Zoom Webinar")]), Some("Zoom"));
        assert_eq!(app_in_call(&[Window::new("slack.exe", "general - Acme - Slack")]), None);
        assert_eq!(app_in_call(&[Window::new("slack.exe", "Huddle: #design - Acme - Slack")]), Some("Slack"));
    }

    #[test]
    fn teams_and_webex_count_when_open() {
        assert_eq!(app_in_call(&[Window::new("ms-teams.exe", "Chat | Microsoft Teams")]), Some("Microsoft Teams"));
        assert_eq!(app_in_call(&[Window::new("CiscoCollabHost.exe", "Webex")]), Some("Webex"));
    }

    #[test]
    fn browsers_count_with_a_call_tab_in_front() {
        assert_eq!(app_in_call(&[Window::new("chrome.exe", "Inbox - Gmail - Google Chrome")]), None);
        assert_eq!(app_in_call(&[Window::new("chrome.exe", "Meet - abc-defg-hij - Google Chrome")]), Some("Google Chrome"));
        assert_eq!(
            app_in_call(&[Window::new("msedge.exe", "Weekly sync | Microsoft Teams - Work - Microsoft Edge")]),
            Some("Microsoft Edge")
        );
        assert_eq!(app_in_call(&[Window::new("firefox.exe", "Whereby — Mozilla Firefox")]), Some("Firefox"));
        // Not a browser, so a title alone means nothing.
        assert_eq!(app_in_call(&[Window::new("notepad.exe", "Meet - notes.txt")]), None);
    }

    #[test]
    fn during_an_event_a_call_app_in_front_or_with_the_mic_counts() {
        let zoom = Window::new("Zoom.exe", "Zoom Workplace");
        let notes = Window::new("notepad.exe", "notes.txt");
        // In front, even without a call window.
        assert_eq!(app_in_use(Some(&zoom), std::slice::from_ref(&zoom), false), Some("Zoom"));
        // Behind, only with the microphone in use elsewhere.
        assert_eq!(app_in_use(Some(&notes), &[notes.clone(), zoom.clone()], false), None);
        assert_eq!(app_in_use(Some(&notes), &[notes.clone(), zoom.clone()], true), Some("Zoom"));
        let meet = Window::new("chrome.exe", "Meet - abc-defg-hij - Google Chrome");
        assert_eq!(app_in_use(Some(&meet), std::slice::from_ref(&meet), false), Some("Google Chrome"));
        let gmail = Window::new("chrome.exe", "Inbox - Gmail - Google Chrome");
        assert_eq!(app_in_use(Some(&gmail), std::slice::from_ref(&gmail), true), None);
    }

    #[test]
    fn offers_after_two_checks_and_withdraws_when_the_call_ends() {
        let mut detector = Detector::default();
        assert_eq!(detector.check(Some("Zoom")), Change::Nothing);
        assert_eq!(detector.check(Some("Zoom")), Change::Offer("Zoom call".into()));
        // Offered once, not again every ten seconds.
        assert_eq!(detector.check(Some("Zoom")), Change::Nothing);
        assert_eq!(detector.check(None), Change::Withdraw);
        assert_eq!(detector.check(None), Change::Nothing);
    }

    #[test]
    fn a_single_blip_is_not_a_call() {
        let mut detector = Detector::default();
        assert_eq!(detector.check(Some("Slack")), Change::Nothing);
        assert_eq!(detector.check(None), Change::Nothing);
        assert_eq!(detector.check(Some("Slack")), Change::Nothing);
        assert_eq!(detector.check(Some("Slack")), Change::Offer("Slack call".into()));
    }
}
