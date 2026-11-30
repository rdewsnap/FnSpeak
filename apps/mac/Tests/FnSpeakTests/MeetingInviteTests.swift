// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Which calendar event a meeting is: by time (under way, or starting
/// within 15 minutes) or by the link of the call on screen.
final class MeetingInviteTests: XCTestCase {
    typealias Candidate = MeetingCalendar.Candidate
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    func at(_ minutes: Double, for length: Double = 30) -> Candidate {
        Candidate(start: now.addingTimeInterval(minutes * 60), end: now.addingTimeInterval((minutes + length) * 60))
    }

    // MARK: By time

    func testAnEventUnderWayWinsOverOneStartingSoon() {
        let events = [at(5), at(-20), at(-3)]
        XCTAssertEqual(MeetingCalendar.chooseByTime(events, now: now), .inProgress(2))
    }

    func testStartedAFewMinutesEarlyFindsTheNextEvent() {
        let events = [at(14), at(4), at(16)]
        XCTAssertEqual(MeetingCalendar.chooseByTime(events, now: now), .upcoming(1))
    }

    func testNothingPastFifteenMinutesOrAlreadyOver() {
        let events = [at(16), at(-60, for: 30), at(-30, for: 30)]
        XCTAssertEqual(MeetingCalendar.chooseByTime(events, now: now), .none(.init()))
    }

    func testSkippedEventsAreCountedByWhy() {
        var allDay = at(-600, for: 1440); allDay.isAllDay = true
        var free = at(-5); free.isFree = true
        var cancelled = at(3); cancelled.isCancelled = true; cancelled.isFree = true
        var off = at(10); off.accountInUse = false
        let choice = MeetingCalendar.chooseByTime([allDay, free, cancelled, off, at(30)], now: now)
        XCTAssertEqual(choice, .none(.init(cancelled: 1, allDay: 1, free: 1, accountOff: 1)))
        // A good one alongside them still wins.
        XCTAssertEqual(MeetingCalendar.chooseByTime([allDay, free, at(8)], now: now), .upcoming(2))
    }

    func testTheDetectorsNowKeepsItsOneMinute() {
        XCTAssertEqual(MeetingCalendar.chooseByTime([at(0.5)], now: now, lookAhead: 60), .upcoming(0))
        XCTAssertEqual(MeetingCalendar.chooseByTime([at(5)], now: now, lookAhead: 60), .none(.init()))
    }

    // MARK: By link

    let meet = MeetingLink.links(in: "https://meet.google.com/abc-defg-hij").first!

    func linked(_ minutes: Double, _ text: String = "https://meet.google.com/abc-defg-hij") -> Candidate {
        var event = at(minutes)
        event.links = MeetingLink.links(in: text)
        return event
    }

    func testTomorrowsInviteIsFoundByItsLink() {
        let events = [at(0), linked(24 * 60), linked(-10, "https://meet.google.com/zzz-zzzz-zzz")]
        XCTAssertEqual(MeetingCalendar.chooseByLink(events, open: [meet], now: now), 1)
        XCTAssertNil(MeetingCalendar.chooseByLink(events, open: [], now: now))
    }

    func testARecurringSeriesTakesTheNearestOccurrence() {
        let week = 7.0 * 24 * 60
        let events = [linked(week), linked(-week + 120), linked(2 * 24 * 60), linked(-2 * 24 * 60 + 60)]
        XCTAssertEqual(MeetingCalendar.chooseByLink(events, open: [meet], now: now), 3)
        // One under way beats any other.
        XCTAssertEqual(MeetingCalendar.chooseByLink(events + [linked(-10)], open: [meet], now: now), 4)
    }

    func testCancelledOrSwitchedOffLinkedEventsDontCount() {
        var cancelled = linked(10); cancelled.isCancelled = true
        var off = linked(20); off.accountInUse = false
        var free = linked(60 * 24); free.isFree = true
        XCTAssertNil(MeetingCalendar.chooseByLink([cancelled, off], open: [meet], now: now))
        XCTAssertEqual(MeetingCalendar.chooseByLink([cancelled, off, free], open: [meet], now: now), 2)
    }

    func testALinkMatchBeatsATimeMatch() {
        let near = [at(-5)]
        let wide = [linked(24 * 60)]
        XCTAssertEqual(MeetingCalendar.choose(byTime: near, byLink: wide, open: [meet], now: now), .byLink(0))
        XCTAssertEqual(MeetingCalendar.choose(byTime: near, byLink: wide, open: [], now: now), .inProgress(0))
        let other = MeetingLink.links(in: "https://meet.google.com/qqq-qqqq-qqq").first!
        XCTAssertEqual(MeetingCalendar.choose(byTime: near, byLink: wide, open: [other], now: now), .inProgress(0))
    }

    // MARK: Links

    func testMeetLinksReduceToTheirCode() {
        let a = MeetingLink.links(in: "Join: https://meet.google.com/abc-defg-hij?authuser=1&hs=122")
        let b = MeetingLink.links(in: "meet.google.com/ABC-DEFG-HIJ")
        XCTAssertEqual(a, b)
        XCTAssertEqual(a.first?.id, "abc-defg-hij")
        XCTAssertEqual(a.first?.service, .meet)
        XCTAssertTrue(MeetingLink.links(in: "meet.google.com/abc-defg-hijk").isEmpty)
    }

    func testZoomLinksReduceToTheMeetingNumber() {
        let plain = MeetingLink.links(in: "https://us02web.zoom.us/j/81234567890?pwd=abcDEF.1")
        XCTAssertEqual(plain.first?.service, .zoom)
        XCTAssertEqual(plain.first?.id, "81234567890")
        XCTAssertEqual(MeetingLink.links(in: "https://zoom.us/w/81234567890?tk=x"), plain)
        XCTAssertEqual(MeetingLink.links(in: "zoommtg://zoom.us/join?action=join&confno=81234567890&pwd=1"), plain)
        XCTAssertEqual(MeetingLink.links(in: "https://zoom.us/wc/join/81234567890"), plain)
        XCTAssertTrue(MeetingLink.links(in: "https://zoom.us/j/1234").isEmpty)
    }

    func testTeamsLinksReduceToTheMeeting() {
        let encoded = MeetingLink.links(in: """
            Click here <https://teams.microsoft.com/l/meetup-join/19%3ameeting_NjQ4ZTk%40thread.v2/0?context=%7b%22Tid%22%7d>
            """)
        let plain = MeetingLink.links(in: "https://teams.microsoft.com/l/meetup-join/19:meeting_NjQ4ZTk@thread.v2/0")
        XCTAssertEqual(encoded, plain)
        XCTAssertEqual(encoded.first?.id, "19:meeting_NjQ4ZTk@thread.v2")
        let short = MeetingLink.links(in: "https://teams.microsoft.com/meet/2345678901?p=abcdef")
        XCTAssertEqual(short.first?.id, "2345678901")
        XCTAssertEqual(short.first?.service, .teams)
    }

    func testOneEventCanHoldSeveralLinksAndOrdinaryTextHasNone() {
        let notes = "Dial in or https://meet.google.com/abc-defg-hij, backup https://zoom.us/j/912345678"
        XCTAssertEqual(MeetingLink.links(in: notes).count, 2)
        XCTAssertTrue(MeetingLink.links(in: "Lunch at the abc-defg-hij cafe, room 123456789").isEmpty)
    }

    func testWindowTitlesGiveTheCallOnScreen() {
        XCTAssertEqual(MeetingLink.link(inWindowTitle: "Meet - abc-defg-hij - Google Chrome"), meet)
        XCTAssertEqual(MeetingLink.link(inWindowTitle: "Meet – abc-defg-hij"), meet)
        XCTAssertEqual(MeetingLink.link(inWindowTitle: "Zoom Meeting ID: 812 3456 7890")?.id, "81234567890")
        XCTAssertNil(MeetingLink.link(inWindowTitle: "Meet - Weekly sync"))
        XCTAssertNil(MeetingLink.link(inWindowTitle: "abc-defg-hij - Notes"))
        XCTAssertNil(MeetingLink.link(inWindowTitle: "Zoom Meeting"))
    }

    // MARK: The log line

    func testTheLogLineSaysWhatHappenedAndNothingPrivate() {
        XCTAssertEqual(MeetingCalendar.describe(.attached(.inProgress(0), attendees: 1)),
                       "calendar event attached in progress, 1 attendee")
        XCTAssertEqual(MeetingCalendar.describe(.attached(.upcoming(0), attendees: 3)),
                       "calendar event attached starting within 15 minutes, 3 attendees")
        XCTAssertEqual(MeetingCalendar.describe(.attached(.byLink(0), attendees: 2)),
                       "calendar event attached by meeting link, 2 attendees")
        XCTAssertEqual(MeetingCalendar.describe(.noAccess("denied")),
                       "no calendar event: calendar access not granted (denied)")
        XCTAssertEqual(MeetingCalendar.describe(.none(.init(), linkSearched: false)),
                       "no calendar event now or in the next 15 minutes; no call link on screen to match")
        XCTAssertEqual(MeetingCalendar.describe(.none(.init(allDay: 2, free: 1), linkSearched: true)),
                       "no calendar event now or in the next 15 minutes; skipped 3: 2 all-day, 1 marked free; no event with the open call's link")
    }

    // MARK: The title rule

    func testOnlyAMadeUpTitleIsReplaced() {
        let made = MeetingController.defaultTitle(now)
        XCTAssertEqual(MeetingController.placeholderTitle(typed: "", madeUp: made), made)
        XCTAssertEqual(MeetingController.placeholderTitle(typed: made, madeUp: made), made)
        XCTAssertNil(MeetingController.placeholderTitle(typed: "Hiring chat", madeUp: made))
        XCTAssertNil(MeetingController.placeholderTitle(typed: "Weekly sync", madeUp: nil))
    }
}
