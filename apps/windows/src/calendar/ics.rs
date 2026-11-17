// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reading an iCalendar feed (RFC 5545), the "secret address in iCal
//! format" Google, Outlook and iCloud give out, into the events that happen
//! in a window of time: repeats expanded, exceptions applied, times in UTC.

use super::rrule::{Rule, Until};
use super::zones;
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Utc};
use std::collections::HashMap;

/// One occurrence of an event, as the app uses it.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// The event's UID: the same for every occurrence of a repeating one.
    pub uid: String,
    pub title: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub cancelled: bool,
    /// Shown as free (TRANSP:TRANSPARENT, or Outlook's busy status FREE).
    pub free: bool,
    pub attendees: Vec<Attendee>,
    pub location: String,
    pub description: String,
    /// The URL property, and the call links Google and Teams put in their own properties.
    pub links: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attendee {
    pub name: String,
    pub email: String,
    pub declined: bool,
}

/// A feed's calendar name (X-WR-CALNAME) and its events in a window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub name: String,
    pub events: Vec<Event>,
}

/// A content line: its name, parameters and value, unescaped later.
#[derive(Clone, Debug)]
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Lines folded onto the next with a leading space or tab are joined (RFC 5545 3.1).
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        if !raw.is_empty() {
            lines.push(raw.to_string());
        }
    }
    lines
}

/// `NAME;PARAM=a,"b:c";X=y:value`, with quoted parameter values that can
/// hold `:` and `;`.
fn parse_line(line: &str) -> Option<Line> {
    let mut name_end = None;
    let mut colon = None;
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted && name_end.is_none() => name_end = Some(i),
            ':' if !quoted => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let name_end = name_end.unwrap_or(colon).min(colon);
    let name = line[..name_end].trim().to_ascii_uppercase();
    let mut params = Vec::new();
    if name_end < colon {
        let mut rest = &line[name_end + 1..colon];
        while !rest.is_empty() {
            let mut end = rest.len();
            let mut q = false;
            for (i, c) in rest.char_indices() {
                match c {
                    '"' => q = !q,
                    ';' if !q => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            let part = &rest[..end];
            if let Some((k, v)) = part.split_once('=') {
                params.push((k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_string()));
            }
            rest = if end < rest.len() { &rest[end + 1..] } else { "" };
        }
    }
    Some(Line { name, params, value: line[colon + 1..].to_string() })
}

/// TEXT values: `\n` is a line break, `\,` `\;` `\\` are themselves.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// A DATE or DATE-TIME as written: a day, a UTC time, a time in a named
/// zone, or a floating time (this PC's zone).
#[derive(Clone, Debug, PartialEq, Eq)]
enum When {
    Date(NaiveDate),
    Utc(NaiveDateTime),
    Zoned(NaiveDateTime, String),
    Floating(NaiveDateTime),
}

impl When {
    fn parse(value: &str, tzid: Option<&str>) -> Option<When> {
        let value = value.trim();
        if value.len() == 8 {
            return NaiveDate::parse_from_str(value, "%Y%m%d").ok().map(When::Date);
        }
        let utc = value.ends_with('Z') || value.ends_with('z');
        let t = NaiveDateTime::parse_from_str(&value[..value.len() - utc as usize], "%Y%m%dT%H%M%S").ok()?;
        Some(match (utc, tzid) {
            (true, _) => When::Utc(t),
            (false, Some(z)) if !z.trim().is_empty() => When::Zoned(t, z.trim().to_string()),
            _ => When::Floating(t),
        })
    }

    fn from_line(line: &Line) -> Vec<When> {
        line.value.split(',').filter_map(|v| When::parse(v, line.param("TZID"))).collect()
    }

    /// Its wall-clock time (midnight for a day).
    fn naive(&self) -> NaiveDateTime {
        match self {
            When::Date(d) => d.and_hms_opt(0, 0, 0).expect("midnight"),
            When::Utc(t) | When::Zoned(t, _) | When::Floating(t) => *t,
        }
    }

    /// The same kind of time at another wall-clock moment.
    fn with(&self, t: NaiveDateTime) -> When {
        match self {
            When::Date(_) => When::Date(t.date()),
            When::Utc(_) => When::Utc(t),
            When::Zoned(_, z) => When::Zoned(t, z.clone()),
            When::Floating(_) => When::Floating(t),
        }
    }
}

/// A VTIMEZONE written in the file: its STANDARD and DAYLIGHT observances.
#[derive(Clone, Debug, Default)]
struct VTimezone {
    observances: Vec<Observance>,
}

#[derive(Clone, Debug)]
struct Observance {
    start: NaiveDateTime,
    offset_from: i32,
    offset_to: i32,
    rule: Option<Rule>,
    dates: Vec<NaiveDateTime>,
}

fn parse_offset(value: &str) -> Option<i32> {
    let v = value.trim();
    let (sign, rest) = match v.as_bytes().first()? {
        b'-' => (-1, &v[1..]),
        b'+' => (1, &v[1..]),
        _ => (1, v),
    };
    if rest.len() < 4 {
        return None;
    }
    let h: i32 = rest[0..2].parse().ok()?;
    let m: i32 = rest[2..4].parse().ok()?;
    let s: i32 = if rest.len() >= 6 { rest[4..6].parse().ok()? } else { 0 };
    Some(sign * (h * 3600 + m * 60 + s))
}

impl VTimezone {
    /// UTC for a wall-clock time here: the offset of the observance that
    /// most recently began on or before it.
    fn to_utc(&self, local: NaiveDateTime) -> Option<NaiveDateTime> {
        let from = local - Duration::days(400);
        let mut best: Option<(NaiveDateTime, i32)> = None;
        for o in &self.observances {
            let mut onsets: Vec<NaiveDateTime> = match &o.rule {
                Some(rule) => rule.expand(o.start, from, local, |t| t - Duration::seconds(o.offset_from as i64)),
                None => vec![o.start],
            };
            onsets.extend(o.dates.iter().copied());
            // Onsets are written in the time in force before them.
            for onset in onsets.into_iter().filter(|t| *t <= local) {
                if best.is_none_or(|(b, _)| onset > b) {
                    best = Some((onset, o.offset_to));
                }
            }
        }
        // Before every observance: the earliest one's starting offset.
        let offset = best.map(|(_, off)| off).or_else(|| self.observances.iter().min_by_key(|o| o.start).map(|o| o.offset_from))?;
        Some(local - Duration::seconds(offset as i64))
    }
}

/// Everything needed to place times written in this file.
struct Zones {
    defined: HashMap<String, VTimezone>,
}

impl Zones {
    fn utc(&self, when: &When) -> DateTime<Utc> {
        match when {
            When::Utc(t) => DateTime::from_naive_utc_and_offset(*t, Utc),
            When::Floating(t) => zones::local(*t),
            When::Date(d) => zones::local(d.and_hms_opt(0, 0, 0).expect("midnight")),
            When::Zoned(t, tzid) => {
                if let Some(tz) = zones::iana(tzid) {
                    return zones::in_zone(&tz, *t);
                }
                if let Some(utc) = self.defined.get(tzid).and_then(|z| z.to_utc(*t)) {
                    return DateTime::from_naive_utc_and_offset(utc, Utc);
                }
                match zones::windows(tzid) {
                    Some(tz) => zones::in_zone(&tz, *t),
                    // A zone nobody can place: take it as this PC's.
                    None => zones::local(*t),
                }
            }
        }
    }
}

/// A VEVENT's properties, before repeats are worked out.
#[derive(Clone, Debug, Default)]
struct VEvent {
    uid: String,
    summary: String,
    description: String,
    location: String,
    links: Vec<String>,
    start: Option<When>,
    end: Option<When>,
    duration: Option<Duration>,
    rule: Option<Rule>,
    rdates: Vec<When>,
    exdates: Vec<When>,
    recurrence_id: Option<When>,
    cancelled: bool,
    free: bool,
    attendees: Vec<Attendee>,
}

/// RFC 5545 3.3.6: P1W, PT1H30M, P1DT2H, -PT15M.
fn parse_duration(value: &str) -> Option<Duration> {
    let v = value.trim();
    let (sign, v) = if let Some(rest) = v.strip_prefix('-') { (-1, rest) } else { (1, v.trim_start_matches('+')) };
    let v = v.strip_prefix('P')?;
    let mut total = 0i64;
    let mut number = String::new();
    let mut in_time = false;
    for c in v.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => number.push(c),
            unit => {
                let n: i64 = number.parse().ok()?;
                number.clear();
                total += n * match (unit, in_time) {
                    ('W', _) => 7 * 86_400,
                    ('D', _) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    Some(Duration::seconds(sign * total))
}

fn attendee(line: &Line) -> Attendee {
    let address = line.value.trim();
    let email = address.strip_prefix("mailto:").or_else(|| address.strip_prefix("MAILTO:")).unwrap_or(address).trim().to_string();
    Attendee {
        name: line.param("CN").map(unescape).unwrap_or_default().trim().to_string(),
        email,
        declined: line.param("PARTSTAT").is_some_and(|s| s.eq_ignore_ascii_case("DECLINED")),
    }
}

/// Parse a feed and work out its events that overlap `from`…`to`.
pub fn parse(text: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Feed {
    let mut name = String::new();
    let mut events: Vec<VEvent> = Vec::new();
    let mut defined: HashMap<String, VTimezone> = HashMap::new();
    // Where we are: the components open around the current line.
    let mut stack: Vec<String> = Vec::new();
    let mut event = VEvent::default();
    let mut tz_id = String::new();
    let mut tz = VTimezone::default();
    let mut observance: Option<Observance> = None;
    for raw in unfold(text) {
        let Some(line) = parse_line(&raw) else { continue };
        let value_upper = || line.value.trim().to_ascii_uppercase();
        match line.name.as_str() {
            "BEGIN" => {
                let what = value_upper();
                match what.as_str() {
                    "VEVENT" => event = VEvent::default(),
                    "VTIMEZONE" => {
                        tz_id.clear();
                        tz = VTimezone::default();
                    }
                    "STANDARD" | "DAYLIGHT" if stack.last().is_some_and(|s| s == "VTIMEZONE") => {
                        observance =
                            Some(Observance { start: NaiveDateTime::default(), offset_from: 0, offset_to: 0, rule: None, dates: vec![] })
                    }
                    _ => {}
                }
                stack.push(what);
                continue;
            }
            "END" => {
                let what = value_upper();
                // Tolerate a missing END by closing up to the matching BEGIN.
                if let Some(at) = stack.iter().rposition(|s| *s == what) {
                    stack.truncate(at);
                }
                match what.as_str() {
                    "VEVENT" => events.push(std::mem::take(&mut event)),
                    "VTIMEZONE" if !tz_id.is_empty() => {
                        defined.insert(tz_id.clone(), std::mem::take(&mut tz));
                    }
                    "STANDARD" | "DAYLIGHT" => {
                        if let Some(o) = observance.take() {
                            tz.observances.push(o);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            _ => {}
        }
        match stack.last().map(String::as_str) {
            Some("VCALENDAR") if line.name == "X-WR-CALNAME" => name = unescape(&line.value).trim().to_string(),
            Some("VTIMEZONE") if line.name == "TZID" => tz_id = line.value.trim().to_string(),
            Some("STANDARD") | Some("DAYLIGHT") => {
                let Some(o) = observance.as_mut() else { continue };
                match line.name.as_str() {
                    "DTSTART" => o.start = When::parse(&line.value, None).map(|w| w.naive()).unwrap_or_default(),
                    "TZOFFSETFROM" => o.offset_from = parse_offset(&line.value).unwrap_or(0),
                    "TZOFFSETTO" => o.offset_to = parse_offset(&line.value).unwrap_or(0),
                    "RRULE" => o.rule = Rule::parse(&line.value),
                    "RDATE" => o.dates.extend(When::from_line(&line).iter().map(When::naive)),
                    _ => {}
                }
            }
            Some("VEVENT") => match line.name.as_str() {
                "UID" => event.uid = line.value.trim().to_string(),
                "SUMMARY" => event.summary = unescape(&line.value).trim().to_string(),
                "DESCRIPTION" => event.description = unescape(&line.value),
                "LOCATION" => event.location = unescape(&line.value),
                "URL" | "X-GOOGLE-CONFERENCE" | "X-MICROSOFT-SKYPETEAMSMEETINGURL" | "X-MICROSOFT-ONLINEMEETINGCONFLINK" => {
                    event.links.push(unescape(&line.value).trim().to_string())
                }
                "DTSTART" => event.start = When::from_line(&line).into_iter().next(),
                "DTEND" => event.end = When::from_line(&line).into_iter().next(),
                "DURATION" => event.duration = parse_duration(&line.value),
                "RRULE" => event.rule = Rule::parse(&line.value),
                "RDATE" => event.rdates.extend(When::from_line(&line)),
                "EXDATE" => event.exdates.extend(When::from_line(&line)),
                "RECURRENCE-ID" => event.recurrence_id = When::from_line(&line).into_iter().next(),
                "STATUS" => event.cancelled = value_upper() == "CANCELLED",
                "TRANSP" => event.free |= value_upper() == "TRANSPARENT",
                "X-MICROSOFT-CDO-BUSYSTATUS" | "X-MICROSOFT-BUSYSTATUS" => event.free |= value_upper() == "FREE",
                "ATTENDEE" => event.attendees.push(attendee(&line)),
                _ => {}
            },
            _ => {}
        }
    }
    let zones = Zones { defined };
    Feed { name, events: occurrences(&events, &zones, from, to) }
}

/// A moved or changed occurrence: the start it replaces, whether that was
/// a whole day, and the replacement.
type Exception<'a> = (DateTime<Utc>, bool, &'a VEvent);

/// Every event's occurrences overlapping `from`…`to`, with each repeating
/// event's moved or cancelled occurrences (RECURRENCE-ID) put in place.
fn occurrences(events: &[VEvent], zones: &Zones, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Event> {
    // Exceptions by UID, keyed by the start they replace.
    let mut overrides: HashMap<&str, Vec<Exception>> = HashMap::new();
    for e in events.iter().filter(|e| e.recurrence_id.is_some()) {
        let id = e.recurrence_id.as_ref().expect("filtered");
        overrides.entry(e.uid.as_str()).or_default().push((zones.utc(id), matches!(id, When::Date(_)), e));
    }
    let mut out = Vec::new();
    for e in events.iter().filter(|e| e.recurrence_id.is_none()) {
        let Some(start) = &e.start else { continue };
        let all_day = matches!(start, When::Date(_));
        // How long each occurrence lasts, on the wall clock.
        let length = match (&e.end, e.duration) {
            (Some(end), _) => end.naive() - start.naive(),
            (None, Some(d)) => d,
            (None, None) if all_day => Duration::days(1),
            (None, None) => Duration::zero(),
        };
        let mut starts: Vec<When> = match &e.rule {
            Some(rule) => {
                // In the event's own wall-clock time, with a margin for zones.
                let margin = Duration::days(2) + length.max(Duration::zero());
                let wall_from = (from - margin).naive_utc();
                let wall_to = (to + Duration::days(2)).naive_utc();
                let to_utc = |t: NaiveDateTime| zones.utc(&start.with(t)).naive_utc();
                let rule = match rule.until {
                    // UNTIL is a UTC instant; a date-only start compares days.
                    Some(Until::Utc(u)) if all_day => Rule { until: Some(Until::At(u)), ..rule.clone() },
                    _ => rule.clone(),
                };
                rule.expand(start.naive(), wall_from, wall_to, to_utc).into_iter().map(|t| start.with(t)).collect()
            }
            None => vec![start.clone()],
        };
        starts.extend(e.rdates.iter().cloned());
        let excluded: Vec<DateTime<Utc>> = e.exdates.iter().map(|x| zones.utc(x)).collect();
        let excluded_days: Vec<NaiveDate> = e.exdates.iter().filter_map(|x| if let When::Date(d) = x { Some(*d) } else { None }).collect();
        let mine = overrides.get(e.uid.as_str());
        let mut used = vec![false; mine.map(Vec::len).unwrap_or(0)];
        for when in starts {
            let utc_start = zones.utc(&when);
            if excluded.contains(&utc_start) || (all_day && excluded_days.contains(&when.naive().date())) {
                continue;
            }
            // A moved or changed occurrence replaces this one.
            let replaced = mine.and_then(|list| {
                list.iter().position(|(at, day, _)| *at == utc_start || (*day && at.date_naive() == utc_start.date_naive()))
            });
            if let (Some(i), Some(list)) = (replaced, mine) {
                used[i] = true;
                out.extend(single(list[i].2, zones, e, from, to));
                continue;
            }
            let end = zones.utc(&when.with(when.naive() + length));
            if end > from && utc_start < to || (utc_start == end && utc_start >= from && utc_start < to) {
                out.push(make(e, utc_start, end, all_day));
            }
        }
        // An occurrence moved into the window from outside it, where the
        // rule's own occurrence wasn't worked out.
        if let Some(list) = mine {
            for (i, (_, _, replacement)) in list.iter().enumerate() {
                if !used[i] {
                    out.extend(single(replacement, zones, e, from, to));
                }
            }
        }
    }
    // Exceptions whose master isn't in the file (a feed can carry just one).
    for (uid, list) in &overrides {
        if events.iter().any(|e| e.recurrence_id.is_none() && e.uid == *uid) {
            continue;
        }
        for (_, _, replacement) in list {
            out.extend(single(replacement, zones, replacement, from, to));
        }
    }
    out.sort_by_key(|e| e.start);
    out
}

/// One non-repeating event (or a replaced occurrence), if it overlaps the window.
fn single(e: &VEvent, zones: &Zones, master: &VEvent, from: DateTime<Utc>, to: DateTime<Utc>) -> Option<Event> {
    let start = e.start.as_ref()?;
    let all_day = matches!(start, When::Date(_));
    let end = match (&e.end, e.duration) {
        (Some(end), _) => zones.utc(end),
        (None, Some(d)) => zones.utc(start) + d,
        (None, None) if all_day => zones.utc(&start.with(start.naive() + Duration::days(1))),
        (None, None) => zones.utc(start),
    };
    let utc_start = zones.utc(start);
    if !(end > from && utc_start < to) {
        return None;
    }
    // A replacement that leaves out a field keeps the series'.
    let mut merged = e.clone();
    if merged.summary.is_empty() {
        merged.summary = master.summary.clone();
    }
    if merged.attendees.is_empty() {
        merged.attendees = master.attendees.clone();
    }
    if merged.links.is_empty() && merged.location.is_empty() && merged.description.is_empty() {
        merged.links = master.links.clone();
        merged.location = master.location.clone();
        merged.description = master.description.clone();
    }
    Some(make(&merged, utc_start, end, all_day))
}

fn make(e: &VEvent, start: DateTime<Utc>, end: DateTime<Utc>, all_day: bool) -> Event {
    Event {
        uid: e.uid.clone(),
        title: e.summary.clone(),
        start,
        end,
        all_day,
        cancelled: e.cancelled,
        free: e.free,
        attendees: e.attendees.clone(),
        location: e.location.clone(),
        description: e.description.clone(),
        links: e.links.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::from_naive_utc_and_offset(NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap(), Utc)
    }

    fn times(feed: &Feed) -> Vec<String> {
        feed.events.iter().map(|e| format!("{} {}", e.start.format("%Y-%m-%d %H:%M"), e.title)).collect()
    }

    #[test]
    fn unfolds_and_reads_parameters() {
        let lines = unfold("SUMMARY:Long\r\n  title\r\nATTENDEE;CN=\"Doe, Jane\";PARTSTAT=DECLINED:mailto:j@x.com\r\n");
        assert_eq!(lines[0], "SUMMARY:Long title");
        let line = parse_line(&lines[1]).unwrap();
        assert_eq!(line.name, "ATTENDEE");
        assert_eq!(line.param("cn"), Some("Doe, Jane"));
        assert_eq!(line.value, "mailto:j@x.com");
        assert_eq!(attendee(&line), Attendee { name: "Doe, Jane".into(), email: "j@x.com".into(), declined: true });
        assert_eq!(unescape(r"Line one\nLine\, two\; three \\ end"), "Line one\nLine, two; three \\ end");
        // A colon inside a quoted parameter isn't the value's start.
        let line = parse_line(r#"X-ALT-DESC;FMTTYPE="text/html;x=a:b":<p>hi</p>"#).unwrap();
        assert_eq!(line.value, "<p>hi</p>");
    }

    #[test]
    fn reads_durations_and_offsets() {
        assert_eq!(parse_duration("PT1H30M"), Some(Duration::minutes(90)));
        assert_eq!(parse_duration("P1W"), Some(Duration::weeks(1)));
        assert_eq!(parse_duration("P1DT2H"), Some(Duration::hours(26)));
        assert_eq!(parse_duration("-PT15M"), Some(Duration::minutes(-15)));
        assert_eq!(parse_offset("-0500"), Some(-5 * 3600));
        assert_eq!(parse_offset("+0530"), Some(5 * 3600 + 1800));
    }

    #[test]
    fn a_custom_vtimezone_places_times_across_the_change() {
        let feed = parse(
            "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nTZID:Customized Time Zone\nBEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\n\
             BEGIN:VEVENT\nUID:a\nSUMMARY:Before\nDTSTART;TZID=Customized Time Zone:20261030T090000\nDTEND;TZID=Customized Time Zone:20261030T100000\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:b\nSUMMARY:After\nDTSTART;TZID=Customized Time Zone:20261110T090000\nDTEND;TZID=Customized Time Zone:20261110T100000\nEND:VEVENT\nEND:VCALENDAR\n",
            utc("2026-10-01 00:00"),
            utc("2026-12-01 00:00"),
        );
        assert_eq!(times(&feed), ["2026-10-30 13:00 Before", "2026-11-10 14:00 After"]);
    }
}
