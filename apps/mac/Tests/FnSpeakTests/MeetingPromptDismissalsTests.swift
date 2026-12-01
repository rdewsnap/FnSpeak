// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Closing the meeting prompt with its X keeps it closed for that call or
/// that calendar occurrence, however often the detector looks again, and
/// never hides a different meeting.
final class MeetingPromptDismissalsTests: XCTestCase {
    typealias Subject = MeetingPromptDismissals.Subject
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    func minutes(_ m: Double) -> Date { now.addingTimeInterval(m * 60) }

    func event(_ id: String, title: String = "Weekly sync", start: Date) -> MeetingCalendar.Event {
        MeetingCalendar.Event(id: id, title: title, attendees: [], start: start, end: start.addingTimeInterval(1800))
    }

    /// What the detector sends for a call with nothing on the calendar: a fresh id every time it notices one.
    func unscheduled(_ title: String = "zoom.us call", at date: Date) -> MeetingCalendar.Event {
        MeetingCalendar.Event(id: "call-\(Int(date.timeIntervalSince1970))", title: title, attendees: [],
                              start: date, end: date.addingTimeInterval(4 * 3600))
    }

    func upcoming(_ id: String, start: Date) -> UpcomingMeeting {
        UpcomingMeeting(id: "\(id)@\(Int(start.timeIntervalSince1970))", title: "Weekly sync", start: start,
                        end: start.addingTimeInterval(1800), joinURL: nil)
    }

    func testNothingClosedShowsEverything() {
        let dismissals = MeetingPromptDismissals()
        XCTAssertTrue(dismissals.shouldShow(.of(event("E1", start: now)), at: now))
        XCTAssertTrue(dismissals.shouldShow(.of(unscheduled(at: now)), at: now))
        XCTAssertTrue(dismissals.shouldShow(.of(upcoming("E1", start: now)), at: now))
    }

    // MARK: Calendar meetings

    func testClosingTheCallPromptAlsoClosesThatMeetingsCalendarPrompt() {
        // The detected call carries the bare event id; the calendar prompt the
        // event id and its start. Both are the same occurrence.
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(event("E1", start: now)), at: now)
        XCTAssertFalse(dismissals.shouldShow(.of(upcoming("E1", start: now)), at: minutes(1)))
        XCTAssertFalse(dismissals.shouldShow(.of(event("E1", start: now)), at: minutes(25)))
    }

    func testClosingTheCalendarPromptAlsoClosesTheCallPromptWhenItStarts() {
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(upcoming("E1", start: minutes(8))), at: now)
        XCTAssertFalse(dismissals.shouldShow(.of(event("E1", start: minutes(8))), at: minutes(9)))
    }

    func testTheNextOccurrenceOfARepeatingMeetingStillShows() {
        // Every occurrence of a repeating event has the same calendar id.
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(event("DAILY", start: now)), at: now)
        let tomorrow = now.addingTimeInterval(24 * 3600)
        XCTAssertTrue(dismissals.shouldShow(.of(event("DAILY", start: tomorrow)), at: tomorrow))
        XCTAssertTrue(dismissals.shouldShow(.of(upcoming("DAILY", start: tomorrow)), at: tomorrow))
    }

    func testAnotherMeetingStillShows() {
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(event("E1", start: now)), at: now)
        XCTAssertTrue(dismissals.shouldShow(.of(event("E2", start: minutes(30))), at: minutes(30)))
        XCTAssertTrue(dismissals.shouldShow(.of(unscheduled(at: minutes(1))), at: minutes(1)))
    }

    // MARK: Calls off the calendar

    func testAClosedCallStaysClosedWhenTheDetectorNoticesItAgain() {
        // The mic goes quiet for a check, the detector calls the call over, then
        // notices it again with a new id. It's the same call.
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(unscheduled(at: now)), at: now)
        for minute in stride(from: 0.5, through: 6, by: 0.5) {
            XCTAssertFalse(dismissals.shouldShow(.of(unscheduled(at: minutes(minute))), at: minutes(minute)), "at \(minute) min")
        }
    }

    func testAClosedCallStaysClosedForAsLongAsItRuns() {
        var dismissals = MeetingPromptDismissals()
        let call = unscheduled(at: now)
        dismissals.dismiss(.of(call), at: now)
        // The prompt is re-checked every 30 seconds while the call is still detected.
        for tick in 1...240 {
            let time = now.addingTimeInterval(Double(tick) * 30)
            dismissals.seen(.of(call), at: time)
            XCTAssertFalse(dismissals.shouldShow(.of(call), at: time))
        }
        // It drops out for a check and comes back two hours in.
        let back = now.addingTimeInterval(240 * 30 + 20)
        XCTAssertFalse(dismissals.shouldShow(.of(unscheduled(at: back)), at: back))
    }

    func testALaterCallInTheSameAppShowsAgain() {
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(unscheduled(at: now)), at: now)
        let later = minutes(90)
        XCTAssertTrue(dismissals.shouldShow(.of(unscheduled(at: later)), at: later))
    }

    func testACallInAnotherAppShows() {
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(unscheduled("zoom.us call", at: now)), at: now)
        XCTAssertTrue(dismissals.shouldShow(.of(unscheduled("FaceTime call", at: minutes(1))), at: minutes(1)))
    }

    func testSeeingACallThatWasNeverClosedChangesNothing() {
        var dismissals = MeetingPromptDismissals()
        dismissals.seen(.of(unscheduled(at: now)), at: now)
        XCTAssertTrue(dismissals.shouldShow(.of(unscheduled(at: minutes(1))), at: minutes(1)))
    }

    func testSeeingACallLongAfterItEndedDoesNotCloseItAgain() {
        // A new call in the same app, an hour on: seeing it must not keep the old dismissal alive.
        var dismissals = MeetingPromptDismissals()
        dismissals.dismiss(.of(unscheduled(at: now)), at: now)
        let later = minutes(60)
        dismissals.seen(.of(unscheduled(at: later)), at: later)
        XCTAssertTrue(dismissals.shouldShow(.of(unscheduled(at: later)), at: later))
    }

    func testTheDetectorKnowsAReturningCallFromANewOne() {
        // A returning call gets no second notification.
        let last = (name: "zoom.us call", seen: now)
        XCTAssertTrue(MeetingDetector.isReturningCall("zoom.us call", last: last, at: minutes(1)))
        XCTAssertFalse(MeetingDetector.isReturningCall("FaceTime call", last: last, at: minutes(1)))
        XCTAssertFalse(MeetingDetector.isReturningCall("zoom.us call", last: last, at: minutes(45)))
        XCTAssertFalse(MeetingDetector.isReturningCall("zoom.us call", last: nil, at: now))
    }

    func testOccurrenceKeyMatchesTheUpcomingMeetingId() {
        XCTAssertEqual(MeetingPromptDismissals.occurrenceKey(eventId: "E1", start: now), "E1@1800000000")
        XCTAssertEqual(Subject.of(event("E1", start: now)), Subject.of(upcoming("E1", start: now)))
    }
}
