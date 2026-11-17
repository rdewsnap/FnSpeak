// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Repeating events (RFC 5545 3.3.10 and 3.8.5.3). Occurrences are worked
//! out in the event's own wall-clock time, then each is placed in its zone,
//! so a 9:00 standup stays at 9:00 across daylight saving.
//!
//! Covers what calendars write: FREQ DAILY, WEEKLY, MONTHLY and YEARLY with
//! INTERVAL, COUNT, UNTIL, BYDAY (with ordinals like 2TU or -1FR), BYMONTHDAY
//! (negative too), BYMONTH, BYSETPOS and WKST. Not covered, and such a rule
//! yields only its first occurrence: SECONDLY, MINUTELY and HOURLY,
//! BYWEEKNO, BYYEARDAY, BYHOUR, BYMINUTE and BYSECOND.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Weekday};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// When a rule stops: a wall-clock time in the event's zone, or a date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    At(NaiveDateTime),
    /// The rule's UNTIL was in UTC; the caller turns each candidate into UTC
    /// to compare (see `Rule::expand`'s `to_utc`).
    Utc(NaiveDateTime),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<Until>,
    /// (ordinal, weekday): 0 means every such weekday.
    pub by_day: Vec<(i32, Weekday)>,
    pub by_month_day: Vec<i32>,
    pub by_month: Vec<u32>,
    pub by_set_pos: Vec<i32>,
    pub week_start: Weekday,
    /// It uses a part this doesn't cover: only the first occurrence is real.
    pub unsupported: bool,
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

impl Rule {
    /// An RRULE's value. `until` turns its UNTIL (a DATE, a floating
    /// DATE-TIME or one in UTC) into a bound.
    pub fn parse(value: &str) -> Option<Rule> {
        let mut rule = Rule {
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until: None,
            by_day: vec![],
            by_month_day: vec![],
            by_month: vec![],
            by_set_pos: vec![],
            week_start: Weekday::Mon,
            unsupported: false,
        };
        let mut freq = None;
        for part in value.split(';').filter(|p| !p.is_empty()) {
            let (key, val) = part.split_once('=')?;
            let val = val.trim();
            let list = || val.split(',').map(str::trim).filter(|s| !s.is_empty());
            match key.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    freq = Some(match val.to_ascii_uppercase().as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        "SECONDLY" | "MINUTELY" | "HOURLY" => {
                            rule.unsupported = true;
                            Freq::Daily
                        }
                        _ => return None,
                    })
                }
                "INTERVAL" => rule.interval = val.parse().ok().filter(|i| *i > 0)?,
                "COUNT" => rule.count = Some(val.parse().ok()?),
                "UNTIL" => rule.until = Some(parse_until(val)?),
                "BYDAY" => {
                    for item in list() {
                        let item = item.to_ascii_uppercase();
                        let (n, code) = item.split_at(item.len().checked_sub(2)?);
                        let ordinal = if n.is_empty() { 0 } else { n.trim_start_matches('+').parse().ok()? };
                        rule.by_day.push((ordinal, weekday(code)?));
                    }
                }
                "BYMONTHDAY" => rule.by_month_day = list().map(|d| d.parse().ok()).collect::<Option<_>>()?,
                "BYMONTH" => rule.by_month = list().map(|d| d.parse().ok()).collect::<Option<_>>()?,
                "BYSETPOS" => rule.by_set_pos = list().map(|d| d.parse().ok()).collect::<Option<_>>()?,
                "WKST" => rule.week_start = weekday(&val.to_ascii_uppercase())?,
                "BYWEEKNO" | "BYYEARDAY" | "BYHOUR" | "BYMINUTE" | "BYSECOND" => rule.unsupported = true,
                _ => {}
            }
        }
        rule.freq = freq?;
        Some(rule)
    }

    /// Occurrence starts from `start` (included when the rule allows it, as
    /// RFC 5545 has DTSTART count as the first) up to `to`, oldest first.
    /// Every occurrence counts towards COUNT, even those before `from`, which
    /// aren't returned. `to_utc` places a wall-clock time in UTC, for an
    /// UNTIL given in UTC.
    pub fn expand(
        &self,
        start: NaiveDateTime,
        from: NaiveDateTime,
        to: NaiveDateTime,
        to_utc: impl Fn(NaiveDateTime) -> NaiveDateTime,
    ) -> Vec<NaiveDateTime> {
        let mut out = Vec::new();
        if self.unsupported {
            if start >= from && start <= to {
                out.push(start);
            }
            return out;
        }
        let ended = |t: NaiveDateTime| match self.until {
            Some(Until::At(u)) => t > u,
            Some(Until::Utc(u)) => to_utc(t) > u,
            None => false,
        };
        let time = start.time();
        let mut seen = 0u32;
        // Enough for a daily event over decades; a broken rule can't spin forever.
        for period in 0..200_000u32 {
            let Some(mut days) = self.period_days(start.date(), period) else { break };
            days.sort();
            days.dedup();
            let mut candidates: Vec<NaiveDateTime> = days.into_iter().map(|d| d.and_time(time)).collect();
            if !self.by_set_pos.is_empty() {
                let n = candidates.len() as i32;
                let mut picked: Vec<NaiveDateTime> = self
                    .by_set_pos
                    .iter()
                    .filter_map(|&p| {
                        let i = if p > 0 { p - 1 } else { n + p };
                        (0..n).contains(&i).then(|| candidates[i as usize])
                    })
                    .collect();
                picked.sort();
                picked.dedup();
                candidates = picked;
            }
            let first_of_period = self.period_start(start.date(), period).and_time(time);
            if first_of_period > to && candidates.iter().all(|c| *c > to) {
                break;
            }
            for t in candidates {
                if t < start {
                    continue;
                }
                if ended(t) || self.count.is_some_and(|c| seen >= c) {
                    return out;
                }
                seen += 1;
                if t > to {
                    return out;
                }
                if t >= from {
                    out.push(t);
                }
            }
            if self.count.is_some_and(|c| seen >= c) {
                break;
            }
        }
        out
    }

    /// The first day of the `n`th period after the one `start` is in.
    fn period_start(&self, start: NaiveDate, n: u32) -> NaiveDate {
        let step = (n * self.interval) as i64;
        match self.freq {
            Freq::Daily => start + Duration::days(step),
            Freq::Weekly => {
                let back = (start.weekday().num_days_from_monday() as i64 - self.week_start.num_days_from_monday() as i64).rem_euclid(7);
                start - Duration::days(back) + Duration::weeks(step)
            }
            Freq::Monthly => add_months(start.with_day(1).unwrap_or(start), step),
            Freq::Yearly => NaiveDate::from_ymd_opt(start.year() + step as i32, 1, 1).unwrap_or(start),
        }
    }

    /// The days the rule picks in the `n`th period, before BYSETPOS.
    fn period_days(&self, start: NaiveDate, n: u32) -> Option<Vec<NaiveDate>> {
        let first = self.period_start(start, n);
        if first.year() > 9000 {
            return None;
        }
        let month_ok = |d: &NaiveDate| self.by_month.is_empty() || self.by_month.contains(&d.month());
        let plain_day_ok = |d: &NaiveDate| self.by_day.is_empty() || self.by_day.iter().any(|(_, w)| *w == d.weekday());
        let month_day_ok = |d: &NaiveDate| self.by_month_day.is_empty() || self.by_month_day.iter().any(|m| month_day_matches(*d, *m));
        Some(match self.freq {
            Freq::Daily => [first].into_iter().filter(|d| month_ok(d) && month_day_ok(d) && plain_day_ok(d)).collect(),
            Freq::Weekly => {
                let week: Vec<NaiveDate> = (0..7).map(|i| first + Duration::days(i)).collect();
                if self.by_day.is_empty() {
                    week.into_iter().filter(|d| d.weekday() == start.weekday() && month_ok(d)).collect()
                } else {
                    week.into_iter().filter(|d| plain_day_ok(d) && month_ok(d)).collect()
                }
            }
            Freq::Monthly => {
                if !month_ok(&first) {
                    return Some(vec![]);
                }
                self.days_in_month(first, start)
            }
            Freq::Yearly => {
                let year = first.year();
                if self.by_month.is_empty() && self.by_month_day.is_empty() && !self.by_day.is_empty() {
                    // BYDAY alone in a yearly rule counts through the year.
                    let days: Vec<NaiveDate> = first.iter_days().take_while(|d| d.year() == year).collect();
                    return Some(pick_weekdays(&days, &self.by_day));
                }
                let months: Vec<u32> = if self.by_month.is_empty() { vec![start.month()] } else { self.by_month.clone() };
                months.into_iter().filter_map(|m| NaiveDate::from_ymd_opt(year, m, 1)).flat_map(|m| self.days_in_month(m, start)).collect()
            }
        })
    }

    /// The days picked in the month starting `first`.
    fn days_in_month(&self, first: NaiveDate, start: NaiveDate) -> Vec<NaiveDate> {
        let days: Vec<NaiveDate> = first.iter_days().take_while(|d| d.month() == first.month()).collect();
        if !self.by_month_day.is_empty() {
            return days
                .into_iter()
                .filter(|d| {
                    self.by_month_day.iter().any(|m| month_day_matches(*d, *m))
                        && (self.by_day.is_empty() || self.by_day.iter().any(|(_, w)| *w == d.weekday()))
                })
                .collect();
        }
        if !self.by_day.is_empty() {
            return pick_weekdays(&days, &self.by_day);
        }
        // The start's day of the month; months without it are skipped.
        days.into_iter().filter(|d| d.day() == start.day()).collect()
    }
}

/// BYMONTHDAY: 1…31 from the start of the month, -1…-31 from the end.
fn month_day_matches(day: NaiveDate, wanted: i32) -> bool {
    if wanted > 0 {
        day.day() as i32 == wanted
    } else {
        let len = days_in_month(day.year(), day.month()) as i32;
        day.day() as i32 == len + 1 + wanted
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1) } else { NaiveDate::from_ymd_opt(year, month + 1, 1) };
    next.and_then(|n| n.pred_opt()).map(|d| d.day()).unwrap_or(30)
}

/// BYDAY over a span of days: every Tuesday, or the 2nd, or the last (-1).
fn pick_weekdays(days: &[NaiveDate], by_day: &[(i32, Weekday)]) -> Vec<NaiveDate> {
    let mut out = Vec::new();
    for &(ordinal, wd) in by_day {
        let matching: Vec<NaiveDate> = days.iter().copied().filter(|d| d.weekday() == wd).collect();
        match ordinal {
            0 => out.extend(matching),
            n if n > 0 => out.extend(matching.get(n as usize - 1)),
            n => out.extend(matching.len().checked_sub(n.unsigned_abs() as usize).and_then(|i| matching.get(i))),
        }
    }
    out
}

fn add_months(date: NaiveDate, months: i64) -> NaiveDate {
    let total = date.year() as i64 * 12 + date.month0() as i64 + months;
    NaiveDate::from_ymd_opt((total.div_euclid(12)) as i32, (total.rem_euclid(12)) as u32 + 1, 1).unwrap_or(date)
}

fn parse_until(value: &str) -> Option<Until> {
    let value = value.trim();
    if value.len() == 8 {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
        return Some(Until::At(date.and_hms_opt(23, 59, 59)?));
    }
    let utc = value.ends_with('Z');
    let t = NaiveDateTime::parse_from_str(value.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
    Some(if utc { Until::Utc(t) } else { Until::At(t) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    fn run(rule: &str, start: &str, from: &str, to: &str) -> Vec<String> {
        Rule::parse(rule)
            .unwrap()
            .expand(t(start), t(from), t(to), |x| x)
            .iter()
            .map(|d| d.format("%Y-%m-%d %a %H:%M").to_string())
            .collect()
    }

    #[test]
    fn daily_with_count_and_interval() {
        assert_eq!(
            run("FREQ=DAILY;COUNT=3", "2026-11-16 09:00", "2026-01-01 00:00", "2027-01-01 00:00"),
            ["2026-11-16 Mon 09:00", "2026-11-17 Tue 09:00", "2026-11-18 Wed 09:00"]
        );
        assert_eq!(
            run("FREQ=DAILY;INTERVAL=2", "2026-11-16 09:00", "2026-11-17 00:00", "2026-11-21 00:00"),
            ["2026-11-18 Wed 09:00", "2026-11-20 Fri 09:00"]
        );
    }

    #[test]
    fn weekly_on_weekdays_until_a_date() {
        let got = run("FREQ=WEEKLY;BYDAY=MO,WE,FR;UNTIL=20261127T235959Z", "2026-11-16 10:30", "2026-11-01 00:00", "2027-01-01 00:00");
        assert_eq!(
            got,
            [
                "2026-11-16 Mon 10:30",
                "2026-11-18 Wed 10:30",
                "2026-11-20 Fri 10:30",
                "2026-11-23 Mon 10:30",
                "2026-11-25 Wed 10:30",
                "2026-11-27 Fri 10:30"
            ]
        );
    }

    #[test]
    fn every_other_week_respects_the_week_start() {
        // RFC 5545's own example: WKST changes which weeks count.
        let mo = run("FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO", "1997-08-05 09:00", "1997-01-01 00:00", "1998-01-01 00:00");
        assert_eq!(mo, ["1997-08-05 Tue 09:00", "1997-08-10 Sun 09:00", "1997-08-19 Tue 09:00", "1997-08-24 Sun 09:00"]);
        let su = run("FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU", "1997-08-05 09:00", "1997-01-01 00:00", "1998-01-01 00:00");
        assert_eq!(su, ["1997-08-05 Tue 09:00", "1997-08-17 Sun 09:00", "1997-08-19 Tue 09:00", "1997-08-31 Sun 09:00"]);
    }

    #[test]
    fn monthly_by_ordinal_weekday_and_last_day() {
        assert_eq!(
            run("FREQ=MONTHLY;BYDAY=2TU;COUNT=3", "2026-11-10 15:00", "2026-01-01 00:00", "2028-01-01 00:00"),
            ["2026-11-10 Tue 15:00", "2026-12-08 Tue 15:00", "2027-01-12 Tue 15:00"]
        );
        assert_eq!(
            run("FREQ=MONTHLY;BYDAY=-1FR;COUNT=2", "2026-11-27 16:00", "2026-01-01 00:00", "2028-01-01 00:00"),
            ["2026-11-27 Fri 16:00", "2026-12-25 Fri 16:00"]
        );
        assert_eq!(
            run("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3", "2026-11-30 08:00", "2026-01-01 00:00", "2028-01-01 00:00"),
            ["2026-11-30 Mon 08:00", "2026-12-31 Thu 08:00", "2027-01-31 Sun 08:00"]
        );
        // The 31st skips months without one.
        assert_eq!(
            run("FREQ=MONTHLY;COUNT=3", "2026-10-31 08:00", "2026-01-01 00:00", "2028-01-01 00:00"),
            ["2026-10-31 Sat 08:00", "2026-12-31 Thu 08:00", "2027-01-31 Sun 08:00"]
        );
    }

    #[test]
    fn last_weekday_of_the_month_with_bysetpos() {
        // Outlook's "last weekday of every month".
        assert_eq!(
            run("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=3", "2026-11-30 17:00", "2026-01-01 00:00", "2028-01-01 00:00"),
            ["2026-11-30 Mon 17:00", "2026-12-31 Thu 17:00", "2027-01-29 Fri 17:00"]
        );
    }

    #[test]
    fn yearly_by_month_and_day() {
        assert_eq!(
            run("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH;COUNT=2", "2026-11-26 12:00", "2026-01-01 00:00", "2030-01-01 00:00"),
            ["2026-11-26 Thu 12:00", "2027-11-25 Thu 12:00"]
        );
        assert_eq!(
            run("FREQ=YEARLY", "2024-02-29 09:00", "2024-01-01 00:00", "2029-01-01 00:00"),
            ["2024-02-29 Thu 09:00", "2028-02-29 Tue 09:00"]
        );
    }

    #[test]
    fn count_includes_occurrences_before_the_window() {
        assert_eq!(
            run("FREQ=DAILY;COUNT=5", "2026-11-10 09:00", "2026-11-13 00:00", "2026-12-01 00:00"),
            ["2026-11-13 Fri 09:00", "2026-11-14 Sat 09:00"]
        );
        assert!(run("FREQ=DAILY;COUNT=2", "2026-11-10 09:00", "2026-11-13 00:00", "2026-12-01 00:00").is_empty());
    }

    #[test]
    fn a_long_running_daily_rule_reaches_today() {
        let got = run("FREQ=DAILY", "2015-01-01 09:00", "2026-11-17 00:00", "2026-11-18 00:00");
        assert_eq!(got, ["2026-11-17 Tue 09:00"]);
    }

    #[test]
    fn unsupported_parts_keep_only_the_first() {
        let rule = Rule::parse("FREQ=HOURLY;COUNT=5").unwrap();
        assert!(rule.unsupported);
        assert_eq!(rule.expand(t("2026-11-17 09:00"), t("2026-11-01 00:00"), t("2026-12-01 00:00"), |x| x), [t("2026-11-17 09:00")]);
        assert_eq!(Rule::parse("COUNT=5"), None);
        assert_eq!(Rule::parse("FREQ=FORTNIGHTLY"), None);
    }

    #[test]
    fn until_as_a_date_includes_that_day() {
        assert_eq!(
            run("FREQ=WEEKLY;UNTIL=20261124", "2026-11-10 09:00", "2026-01-01 00:00", "2027-01-01 00:00"),
            ["2026-11-10 Tue 09:00", "2026-11-17 Tue 09:00", "2026-11-24 Tue 09:00"]
        );
    }
}
