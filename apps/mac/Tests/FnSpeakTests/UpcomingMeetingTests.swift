// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The meeting after today: which one it is, how its day reads, and how often
/// the calendar is asked for it.
final class UpcomingMeetingTests: XCTestCase {
    private var calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "America/New_York")!
        calendar.locale = Locale(identifier: "en_US_POSIX")
        return calendar
    }()
    private let locale = Locale(identifier: "en_US_POSIX")

    /// Saturday 28 November 2026, at the given time.
    private func date(day: Int = 28, month: Int = 11, hour: Int, minute: Int = 0) -> Date {
        calendar.date(from: DateComponents(year: 2026, month: month, day: day, hour: hour, minute: minute))!
    }

    private func meeting(_ id: String, start: Date, minutes: Double = 30) -> UpcomingMeeting {
        UpcomingMeeting(id: id, title: id, start: start, end: start.addingTimeInterval(minutes * 60), joinURL: nil)
    }

    private var now: Date { date(hour: 10) }

    // MARK: - Day labels

    func testTodayHasNoDayLabel() {
        XCTAssertNil(UpcomingMeeting.dayLabel(for: date(hour: 15), now: now, calendar: calendar, locale: locale))
    }

    func testTomorrow() {
        XCTAssertEqual(UpcomingMeeting.dayLabel(for: date(day: 29, hour: 9), now: now, calendar: calendar, locale: locale), "Tomorrow")
    }

    func testLaterThisWeekIsTheWeekday() {
        // Tuesday 1 December.
        XCTAssertEqual(UpcomingMeeting.dayLabel(for: date(day: 1, month: 12, hour: 14), now: now, calendar: calendar, locale: locale), "Tuesday")
        // Friday 4 December, six days on.
        XCTAssertEqual(UpcomingMeeting.dayLabel(for: date(day: 4, month: 12, hour: 14), now: now, calendar: calendar, locale: locale), "Friday")
    }

    func testAWeekOrMoreAwayHasTheDate() {
        // Saturday 5 December would read the same as today's weekday, so it gets the date.
        XCTAssertEqual(UpcomingMeeting.dayLabel(for: date(day: 5, month: 12, hour: 9), now: now, calendar: calendar, locale: locale), "Sat, Dec 5")
        XCTAssertEqual(UpcomingMeeting.dayLabel(for: date(day: 9, month: 12, hour: 9), now: now, calendar: calendar, locale: locale), "Wed, Dec 9")
    }

    func testJustAfterMidnightIsTomorrow() {
        let late = date(hour: 23, minute: 50)
        XCTAssertEqual(UpcomingMeeting.dayLabel(for: date(day: 29, hour: 0, minute: 15), now: late, calendar: calendar, locale: locale), "Tomorrow")
    }

    // MARK: - When

    func testWhenTodayIsUnchanged() {
        XCTAssertEqual(meeting("a", start: now).when(at: now, calendar: calendar, locale: locale).plain, "now")
        XCTAssertEqual(meeting("a", start: date(hour: 10, minute: 12)).when(at: now, calendar: calendar, locale: locale).plain, "in 12 min")
        XCTAssertEqual(meeting("a", start: date(hour: 14, minute: 30)).when(at: now, calendar: calendar, locale: locale).plain, "2:30 PM")
    }

    func testWhenAnotherDayHasTheDay() {
        XCTAssertEqual(meeting("a", start: date(day: 29, hour: 9)).when(at: now, calendar: calendar, locale: locale).plain, "Tomorrow 9:00 AM")
        XCTAssertEqual(meeting("a", start: date(day: 1, month: 12, hour: 14, minute: 30)).when(at: now, calendar: calendar, locale: locale).plain, "Tue 2:30 PM")
        XCTAssertEqual(meeting("a", start: date(day: 9, month: 12, hour: 11)).when(at: now, calendar: calendar, locale: locale).plain, "Dec 9 11:00 AM")
    }

    func testWhenSoonAfterMidnightCountsDown() {
        // Within the hour counts down even past midnight: "Starts in 7 min", not "Starts Tomorrow 12:05 AM".
        let late = date(hour: 23, minute: 58)
        XCTAssertEqual(meeting("a", start: date(day: 29, hour: 0, minute: 5)).when(at: late, calendar: calendar, locale: locale).plain, "in 7 min")
        // More than an hour out it says the day again.
        XCTAssertEqual(meeting("a", start: date(day: 29, hour: 1, minute: 15)).when(at: late, calendar: calendar, locale: locale).plain, "Tomorrow 1:15 AM")
    }

    func testAMeetingThatEndedNeverCountsDown() {
        // A list from before the minute tick can still hold one that's over.
        let over = meeting("a", start: date(hour: 9, minute: 20), minutes: 30)
        XCTAssertEqual(over.when(at: now, calendar: calendar, locale: locale).plain, "9:20 AM")
    }

    func testTimeOnly() {
        XCTAssertEqual(meeting("a", start: date(day: 1, month: 12, hour: 9, minute: 5)).time(calendar: calendar, locale: locale).plain, "9:05 AM")
    }

    // MARK: - The next meeting after today

    func testPicksTheFirstMeetingAfterMidnight() {
        let list = [
            meeting("tue", start: date(day: 1, month: 12, hour: 9)),
            meeting("today", start: date(hour: 15)),
            meeting("sun", start: date(day: 29, hour: 11)),
            meeting("sun-early", start: date(day: 29, hour: 8)),
        ]
        XCTAssertEqual(UpcomingMeetings.nextAfterToday(list, now: now, calendar: calendar)?.id, "sun-early")
    }

    func testIgnoresAMeetingRunningOverMidnight() {
        let list = [
            meeting("late-today", start: date(hour: 23), minutes: 120),
            meeting("wed", start: date(day: 2, month: 12, hour: 10)),
        ]
        XCTAssertEqual(UpcomingMeetings.nextAfterToday(list, now: now, calendar: calendar)?.id, "wed")
    }

    func testNothingAfterToday() {
        XCTAssertNil(UpcomingMeetings.nextAfterToday([meeting("today", start: date(hour: 15))], now: now, calendar: calendar))
        XCTAssertNil(UpcomingMeetings.nextAfterToday([], now: now, calendar: calendar))
    }

    func testTheLaterRowCarriesItsDay() {
        let later = meeting("sun", start: date(day: 29, hour: 9))
        let row = UpcomingMeetings.laterRow(later, now: date(hour: 23), calendar: calendar, locale: locale)
        XCTAssertEqual(row?.meeting.id, "sun")
        XCTAssertEqual(row?.day, "Tomorrow")
    }

    func testTheLaterRowGoesAtMidnight() {
        // Just past midnight, before the next read moves it into today's list,
        // it isn't shown as a later meeting with no day.
        let later = meeting("sun", start: date(day: 29, hour: 9))
        XCTAssertNil(UpcomingMeetings.laterRow(later, now: date(day: 29, hour: 0, minute: 1), calendar: calendar, locale: locale))
        XCTAssertNil(UpcomingMeetings.laterRow(nil, now: now, calendar: calendar, locale: locale))
    }

    func testLookAheadStartsAtMidnightAndRunsFourteenDays() {
        let window = UpcomingMeetings.laterWindow(now: now, calendar: calendar)
        XCTAssertEqual(window.start, date(day: 29, hour: 0))
        XCTAssertEqual(window.end, date(day: 13, month: 12, hour: 0))
    }

    // MARK: - How often the far calendar is read

    func testReadsTheFarCalendarTheFirstTime() {
        XCTAssertTrue(UpcomingMeetings.shouldReadLater(lastRead: nil, stale: false, now: now, calendar: calendar))
    }

    func testSkipsTheFarCalendarBetweenReads() {
        let lastRead = now.addingTimeInterval(-5 * 60)
        XCTAssertFalse(UpcomingMeetings.shouldReadLater(lastRead: lastRead, stale: false, now: now, calendar: calendar))
    }

    func testReadsAgainAfterFifteenMinutes() {
        let lastRead = now.addingTimeInterval(-15 * 60)
        XCTAssertTrue(UpcomingMeetings.shouldReadLater(lastRead: lastRead, stale: false, now: now, calendar: calendar))
    }

    func testReadsAgainWhenTheCalendarChanged() {
        let lastRead = now.addingTimeInterval(-60)
        XCTAssertTrue(UpcomingMeetings.shouldReadLater(lastRead: lastRead, stale: true, now: now, calendar: calendar))
    }

    func testAFarReadLeavesItFresh() {
        var state = UpcomingMeetings.LaterFreshness()
        XCTAssertTrue(state.stale, "never read yet")
        state.farReadFinished()
        XCTAssertFalse(state.stale)
    }

    func testOnlyACalendarChangeMidReadKeepsItStale() {
        var state = UpcomingMeetings.LaterFreshness()
        state.farReadFinished()
        // The minute timer asking for a read mid-read touches nothing, so the
        // far read that finishes leaves it fresh. A calendar change doesn't.
        state.calendarChanged(whileReading: true)
        state.farReadFinished()
        XCTAssertTrue(state.stale)
        state.farReadFinished()
        XCTAssertFalse(state.stale)
    }

    func testAChangeBetweenReadsMakesItStale() {
        var state = UpcomingMeetings.LaterFreshness()
        state.farReadFinished()
        state.calendarChanged(whileReading: false)
        XCTAssertTrue(state.stale)
    }

    func testReadsAgainOnANewDay() {
        let lastRead = date(hour: 23, minute: 59)
        let justAfter = date(day: 29, hour: 0, minute: 1)
        XCTAssertTrue(UpcomingMeetings.shouldReadLater(lastRead: lastRead, stale: false, now: justAfter, calendar: calendar))
    }
}

private extension String {
    /// Newer ICU puts a narrow no-break space before AM/PM.
    var plain: String { replacingOccurrences(of: "\u{202F}", with: " ") }
}
