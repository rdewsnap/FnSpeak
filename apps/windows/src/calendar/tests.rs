// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Feeds as Google Calendar and Outlook.com publish them (trimmed, with the
//! shapes kept: Google's VTIMEZONE and Meet block, Outlook's Windows zone
//! names, Teams link in angle brackets and CDO busy status).

use super::*;
use chrono::NaiveDateTime;

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::from_naive_utc_and_offset(NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap(), Utc)
}

pub const GOOGLE: &str = "BEGIN:VCALENDAR\r
PRODID:-//Google Inc//Google Calendar 70.9054//EN\r
VERSION:2.0\r
CALSCALE:GREGORIAN\r
METHOD:PUBLISH\r
X-WR-CALNAME:sam@example.com\r
X-WR-TIMEZONE:America/Los_Angeles\r
BEGIN:VTIMEZONE\r
TZID:America/Los_Angeles\r
X-LIC-LOCATION:America/Los_Angeles\r
BEGIN:DAYLIGHT\r
TZOFFSETFROM:-0800\r
TZOFFSETTO:-0700\r
TZNAME:PDT\r
DTSTART:19700308T020000\r
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\r
END:DAYLIGHT\r
BEGIN:STANDARD\r
TZOFFSETFROM:-0700\r
TZOFFSETTO:-0800\r
TZNAME:PST\r
DTSTART:19701101T020000\r
RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\r
END:STANDARD\r
END:VTIMEZONE\r
BEGIN:VEVENT\r
DTSTART;TZID=America/Los_Angeles:20260901T093000\r
DTEND;TZID=America/Los_Angeles:20260901T094500\r
RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR\r
EXDATE;TZID=America/Los_Angeles:20261118T093000\r
DTSTAMP:20261117T120000Z\r
ORGANIZER;CN=Priya Shah:mailto:priya@example.com\r
UID:standup123@google.com\r
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=Priya Sh\r
 ah;X-NUM-GUESTS=0:mailto:priya@example.com\r
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=sam@exam\r
 ple.com;X-NUM-GUESTS=0:mailto:sam@example.com\r
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;CN=Kinj\r
 u Rao;X-NUM-GUESTS=0:mailto:corvane@example.com\r
X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r
CREATED:20260820T160000Z\r
DESCRIPTION:-::~:~::~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~:~\r
 :~:~:~:~::~:~::-\\nJoin with Google Meet: https://meet.google.com/abc-defg-hi\r
 j\\n\\nLearn more about Meet at: https://support.google.com/a/users/answer/928\r
 2720\\n\\nPlease do not edit this section.\\n-::~:~::~:~:~:~:~:~:~:~:~:~:~:~:~\r
 :~:~:~::~:~::-\r
LAST-MODIFIED:20261101T160000Z\r
LOCATION:\r
SEQUENCE:0\r
STATUS:CONFIRMED\r
SUMMARY:Daily standup\r
TRANSP:OPAQUE\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART;TZID=America/Los_Angeles:20261119T110000\r
DTEND;TZID=America/Los_Angeles:20261119T111500\r
DTSTAMP:20261117T120000Z\r
UID:standup123@google.com\r
RECURRENCE-ID;TZID=America/Los_Angeles:20261119T093000\r
SUMMARY:Daily standup (moved)\r
STATUS:CONFIRMED\r
TRANSP:OPAQUE\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART:20261117T180000Z\r
DTEND:20261117T190000Z\r
UID:review456@google.com\r
SUMMARY:Design review\r
LOCATION:https://us02web.zoom.us/j/8123456789?pwd=abc123\\, Room 4\r
ATTENDEE;PARTSTAT=ACCEPTED;CN=Alex Moreno:mailto:alex@example.com\r
TRANSP:OPAQUE\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART;TZID=America/Los_Angeles:20261117T120000\r
DTEND;TZID=America/Los_Angeles:20261117T130000\r
UID:lunch@google.com\r
SUMMARY:Lunch\r
TRANSP:TRANSPARENT\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART;TZID=America/Los_Angeles:20261117T130000\r
DTEND;TZID=America/Los_Angeles:20261117T133000\r
UID:old@google.com\r
SUMMARY:Old sync\r
STATUS:CANCELLED\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART;TZID=America/Los_Angeles:20261117T140000\r
DTEND;TZID=America/Los_Angeles:20261117T150000\r
UID:talk@google.com\r
SUMMARY:Optional talk\r
ATTENDEE;PARTSTAT=DECLINED;CN=sam@example.com:mailto:sam@example.com\r
ATTENDEE;PARTSTAT=ACCEPTED;CN=Dana Lee:mailto:dana@example.com\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART;VALUE=DATE:20261117\r
DTEND;VALUE=DATE:20261118\r
UID:out@google.com\r
SUMMARY:Ryan out\r
TRANSP:TRANSPARENT\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART:20261117T220000Z\r
DTEND:20261117T230000Z\r
UID:board@google.com\r
SUMMARY:Board call\r
END:VEVENT\r
END:VCALENDAR\r
";

pub const OUTLOOK: &str = "BEGIN:VCALENDAR\r
METHOD:PUBLISH\r
PRODID:Microsoft Exchange Server 2010\r
VERSION:2.0\r
X-WR-CALNAME:Calendar\r
BEGIN:VTIMEZONE\r
TZID:Pacific Standard Time\r
BEGIN:STANDARD\r
DTSTART:16010101T020000\r
TZOFFSETFROM:-0700\r
TZOFFSETTO:-0800\r
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\r
END:STANDARD\r
BEGIN:DAYLIGHT\r
DTSTART:16010101T020000\r
TZOFFSETFROM:-0800\r
TZOFFSETTO:-0700\r
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\r
END:DAYLIGHT\r
END:VTIMEZONE\r
BEGIN:VTIMEZONE\r
TZID:W. Europe Standard Time\r
BEGIN:STANDARD\r
DTSTART:16010101T030000\r
TZOFFSETFROM:+0200\r
TZOFFSETTO:+0100\r
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\r
END:STANDARD\r
BEGIN:DAYLIGHT\r
DTSTART:16010101T020000\r
TZOFFSETFROM:+0100\r
TZOFFSETTO:+0200\r
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\r
END:DAYLIGHT\r
END:VTIMEZONE\r
BEGIN:VEVENT\r
DESCRIPTION:\\n___________________________________________________________________\r
 _____________\\nMicrosoft Teams meeting\\nJoin on your computer\\, mobile app \r
 or room device\\nClick here to join the meeting<https://teams.microsoft.com/l\r
 /meetup-join/19%3ameeting_ZmQ5%40thread.v2/0?context=%7b%22Tid%22%3a%22a1%22%\r
 7d>\\nMeeting ID: 123 456 789\\nPasscode: abc\\n\r
RRULE:FREQ=WEEKLY;UNTIL=20270302T190000Z;INTERVAL=1;BYDAY=TU;WKST=SU\r
UID:040000008200E00074C5B7101A82E00800000000A1B2C3D4E5F6\r
SUMMARY;LANGUAGE=en-US:Weekly planning\r
DTSTART;TZID=Pacific Standard Time:20261006T110000\r
DTEND;TZID=Pacific Standard Time:20261006T113000\r
CLASS:PUBLIC\r
PRIORITY:5\r
DTSTAMP:20261117T120000Z\r
TRANSP:OPAQUE\r
STATUS:CONFIRMED\r
SEQUENCE:0\r
LOCATION;LANGUAGE=en-US:Microsoft Teams Meeting\r
X-MICROSOFT-CDO-APPT-SEQUENCE:0\r
X-MICROSOFT-CDO-BUSYSTATUS:BUSY\r
X-MICROSOFT-CDO-INTENDEDSTATUS:BUSY\r
X-MICROSOFT-CDO-ALLDAYEVENT:FALSE\r
X-MICROSOFT-CDO-IMPORTANCE:1\r
X-MICROSOFT-CDO-INSTTYPE:1\r
X-MICROSOFT-DONOTFORWARDMEETING:FALSE\r
X-MICROSOFT-DISALLOW-COUNTER:FALSE\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:040000008200E00074C5B7101A82E00800000000FFFF\r
SUMMARY;LANGUAGE=en-US:Focus time\r
DTSTART;TZID=Pacific Standard Time:20261117T130000\r
DTEND;TZID=Pacific Standard Time:20261117T150000\r
X-MICROSOFT-CDO-BUSYSTATUS:FREE\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:040000008200E00074C5B7101A82E00800000000BEEF\r
SUMMARY;LANGUAGE=en-US:Berlin sync\r
DTSTART;TZID=W. Europe Standard Time:20261117T170000\r
DTEND;TZID=W. Europe Standard Time:20261117T173000\r
LOCATION;LANGUAGE=en-US:https://teams.live.com/meet/9876\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:040000008200E00074C5B7101A82E00800000000CAFE\r
SUMMARY;LANGUAGE=en-US:Team retro\r
DTSTART;TZID=Pacific Standard Time:20261030T150000\r
DTEND;TZID=Pacific Standard Time:20261030T160000\r
RRULE:FREQ=MONTHLY;BYDAY=-1FR\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:040000008200E00074C5B7101A82E00800000000D00D\r
SUMMARY;LANGUAGE=en-US:Thanksgiving\r
DTSTART;VALUE=DATE:20261126\r
DTEND;VALUE=DATE:20261127\r
X-MICROSOFT-CDO-ALLDAYEVENT:TRUE\r
X-MICROSOFT-CDO-BUSYSTATUS:FREE\r
END:VEVENT\r
END:VCALENDAR\r
";

fn google() -> Source {
    let feed = ics::parse(GOOGLE, utc("2026-10-15 00:00"), utc("2026-12-20 00:00"));
    let owners = owners("https://calendar.google.com/calendar/ical/sam%40example.com/private-0123abcd/basic.ics", &feed.name);
    Source { events: feed.events, owners }
}

fn outlook() -> Source {
    let feed = ics::parse(OUTLOOK, utc("2026-10-01 00:00"), utc("2026-12-31 00:00"));
    Source { events: feed.events, owners: owners("https://outlook.office365.com/owa/calendar/abc/def/calendar.ics", &feed.name) }
}

fn on(source: &Source, day: &str) -> Vec<String> {
    let mut list: Vec<String> = source
        .events
        .iter()
        .filter(|e| !e.all_day && e.start.format("%Y-%m-%d").to_string() == day)
        .map(|e| format!("{} {}", e.start.format("%H:%M"), e.title))
        .collect();
    list.sort();
    list
}

#[test]
fn google_feed_events_land_at_the_right_times() {
    let g = google();
    assert_eq!(g.owners, ["sam@example.com"]);
    // 9:30 Pacific is 17:30 UTC in November (and 16:30 before the change).
    assert_eq!(
        on(&g, "2026-11-17"),
        ["17:30 Daily standup", "18:00 Design review", "20:00 Lunch", "21:00 Old sync", "22:00 Board call", "22:00 Optional talk"]
    );
    assert_eq!(on(&g, "2026-10-30"), ["16:30 Daily standup"]);
    // EXDATE takes out the 18th; the 19th moved to 11:00.
    assert_eq!(on(&g, "2026-11-18"), Vec::<String>::new());
    assert_eq!(on(&g, "2026-11-19"), ["19:00 Daily standup (moved)"]);
    // Weekends are left out.
    assert_eq!(on(&g, "2026-11-21"), Vec::<String>::new());
    // A day off is the whole day on this PC, whatever its zone.
    let out = g.events.iter().find(|e| e.title == "Ryan out").unwrap();
    assert!(out.all_day && out.free);
    assert_eq!(out.start.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(), "2026-11-17 00:00");
    assert_eq!(out.end - out.start, chrono::Duration::days(1));
    assert!(g.events.iter().find(|e| e.title == "Old sync").unwrap().cancelled);
    // The folded attendee name comes back whole.
    let standup = g.events.iter().find(|e| e.title == "Daily standup").unwrap();
    assert_eq!(standup.attendees[0].name, "Priya Shah");
}

#[test]
fn outlook_feed_with_windows_zone_names() {
    let o = outlook();
    // Tuesdays at 11:00 Pacific: 18:00 UTC in October, 19:00 after the change.
    assert_eq!(on(&o, "2026-10-06"), ["18:00 Weekly planning"]);
    assert_eq!(on(&o, "2026-11-17"), ["16:00 Berlin sync", "19:00 Weekly planning", "21:00 Focus time"]);
    // The last Friday of the month.
    assert_eq!(on(&o, "2026-11-27"), ["23:00 Team retro"]);
    assert_eq!(on(&o, "2026-12-25"), ["23:00 Team retro"]);
    assert!(o.events.iter().find(|e| e.title == "Focus time").unwrap().free);
    let thanksgiving = o.events.iter().find(|e| e.title == "Thanksgiving").unwrap();
    assert!(thanksgiving.all_day);
    // The language parameter on SUMMARY doesn't get in the way.
    assert!(o.owners.is_empty());
}

#[test]
fn the_event_on_now_names_the_meeting_without_its_owner() {
    let sources = [google(), outlook()];
    let now = utc("2026-11-17 17:35");
    let current = current(&sources, now).unwrap();
    assert_eq!(current.title, "Daily standup");
    assert_eq!(current.id, "standup123@google.com");
    assert_eq!(current.attendees, ["Priya Shah", "Corvane Rao"]);
    // A minute early counts, as on the Mac; free time doesn't.
    assert_eq!(super::current(&sources, utc("2026-11-17 17:59")).unwrap().title, "Design review");
    assert_eq!(super::current(&sources, utc("2026-11-17 21:10")), None);
    // When two overlap, the one that started last.
    assert_eq!(super::current(&sources, utc("2026-11-17 18:10")).unwrap().title, "Design review");
}

#[test]
fn upcoming_leaves_out_free_cancelled_declined_and_all_day() {
    let sources = [google(), outlook()];
    let now = utc("2026-11-17 17:35");
    let list = upcoming(&sources, now, 8.0, 10);
    let titles: Vec<&str> = list.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(titles, ["Daily standup", "Design review", "Weekly planning", "Board call"]);
    assert_eq!(list[0].join_url.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
    assert_eq!(list[1].join_url.as_deref(), Some("https://us02web.zoom.us/j/8123456789?pwd=abc123"));
    assert_eq!(
        list[2].join_url.as_deref(),
        Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting_ZmQ5%40thread.v2/0?context=%7b%22Tid%22%3a%22a1%22%7d")
    );
    assert_eq!(list[2].service(), Some("Teams"));
    assert_eq!(list[1].id, format!("review456@google.com@{}", utc("2026-11-17 18:00").timestamp()));
    // Three at most by default.
    assert_eq!(upcoming(&sources, now, 8.0, 3).len(), 3);
    let now_ts = now.timestamp();
    assert_eq!(next(&list, now_ts).unwrap().title, "Daily standup");
    assert_eq!(list[0].when(now_ts), "now");
    assert_eq!(list[1].when(now_ts), "in 25 min");
}

#[test]
fn the_next_meeting_is_within_the_hour() {
    let later = [Upcoming { id: "a".into(), title: "Later".into(), start: 10_000, end: 11_000, join_url: None }];
    assert!(next(&later, 10_000 - 3601).is_none());
    assert_eq!(next(&later, 10_000 - 3600).unwrap().title, "Later");
    assert_eq!(later[0].when(10_000 - 61), "in 2 min");
    assert_eq!(later[0].when(10_000 - 60), "now");
}

#[test]
fn finds_join_links_like_the_mac() {
    assert_eq!(find_join_link(["See https://zoom.us/pricing for plans"]), None);
    assert_eq!(find_join_link(["Dial in: https://acme.zoom.us/j/123456789."]).as_deref(), Some("https://acme.zoom.us/j/123456789"));
    assert_eq!(find_join_link(["", "<https://meet.google.com/xyz-abcd-efg>"]).as_deref(), Some("https://meet.google.com/xyz-abcd-efg"));
    assert_eq!(
        find_join_link(["https://example.com/agenda", "https://acme.webex.com/meet/sam"]).as_deref(),
        Some("https://acme.webex.com/meet/sam")
    );
    assert_eq!(join_service("https://teams.live.com/meet/1"), Some("Teams"));
    assert_eq!(join_service("https://example.com"), None);
}

#[test]
fn names_for_the_vocabulary() {
    let names = names(&[google()], utc("2026-11-17 17:35"));
    assert!(names.contains(&"Corvane Rao".to_string()));
    assert!(names.contains(&"Daily standup".to_string()));
    // Addresses aren't names.
    assert!(!names.iter().any(|n| n.contains('@')));
}

#[test]
fn owners_come_from_the_calendar_name_or_googles_address() {
    assert_eq!(owners("https://calendar.google.com/calendar/ical/sam%40example.com/private-x/basic.ics", "Work"), ["sam@example.com"]);
    assert_eq!(owners("https://p01-caldav.icloud.com/published/2/abc", "Home"), Vec::<String>::new());
    assert_eq!(owners("https://x/y.ics", "Sam@Example.com"), ["sam@example.com"]);
}

#[test]
fn junk_and_half_files_dont_panic() {
    for text in [
        "",
        "not a calendar",
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:2026\nEND:VEVENT",
        "BEGIN:VEVENT\nDTSTART:20261117T100000Z\nRRULE:FREQ=DAILY;COUNT=x\nSUMMARY:x",
    ] {
        let feed = ics::parse(text, utc("2026-11-01 00:00"), utc("2026-12-01 00:00"));
        assert!(feed.events.len() <= 1, "{text}");
    }
}
