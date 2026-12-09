// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Recording a meeting whose call is already open mustn't open it again.
final class OpenCallTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    private func meeting(_ id: String = "a", startsIn minutes: Double = -5, link: String? = "https://meet.google.com/abc-defg-hij") -> UpcomingMeeting {
        let start = now.addingTimeInterval(minutes * 60)
        return UpcomingMeeting(id: id, title: "Sync", start: start, end: start.addingTimeInterval(3600), joinURL: link.flatMap(URL.init))
    }

    private func isIn(_ meeting: UpcomingMeeting, titles: [String] = [], mic: Set<String> = [], audio: Set<String> = [],
                      others: [UpcomingMeeting] = []) -> Bool {
        let signs = OpenCall.Signs(links: Set(titles.compactMap(MeetingLink.link(inWindowTitle:))), micUsers: mic, audioUsers: mic.union(audio))
        return OpenCall.isIn(meeting, signs: signs, others: others, now: now)
    }

    func testABrowserWithTheMicDuringTheMeetingIsItsCall() {
        XCTAssertTrue(isIn(meeting(), mic: ["com.google.Chrome.helper"]))
        XCTAssertTrue(isIn(meeting(), mic: ["com.apple.WebKit.GPU"]))
    }

    func testTheCallsOwnLinkOnScreenCountsWhileItHasAudio() {
        let titles = ["Meet - abc-defg-hij"]
        XCTAssertTrue(isIn(meeting(), titles: titles, audio: ["com.google.Chrome.helper"]))
        XCTAssertTrue(isIn(meeting(startsIn: 5), titles: titles, audio: ["com.google.Chrome.helper"]), "joined early")
        XCTAssertFalse(isIn(meeting(), titles: titles), "a tab left over from last week")
    }

    func testADifferentCallOnScreenIsNotThisOne() {
        XCTAssertFalse(isIn(meeting(), titles: ["Meet - xyz-wxyz-xyz"], mic: ["com.google.Chrome.helper"]))
    }

    func testNotInACall() {
        XCTAssertFalse(isIn(meeting()))
        XCTAssertFalse(isIn(meeting(), mic: ["com.fnspeak.FnSpeak", "com.apple.CoreSpeech"]), "dictating isn't a call")
        XCTAssertFalse(isIn(meeting(), mic: ["us.zoom.xos"]), "Zoom can't be in a Google Meet")
        XCTAssertFalse(isIn(meeting(link: nil), mic: ["com.google.Chrome.helper"]))
    }

    func testAServicesOwnAppCounts() {
        XCTAssertTrue(isIn(meeting(link: "https://us02web.zoom.us/j/8123456789"), mic: ["us.zoom.xos"]))
        XCTAssertTrue(isIn(meeting(link: "https://teams.microsoft.com/meet/123456789"), mic: ["com.microsoft.teams2.helper"]))
    }

    func testTheNextMeetingStillJoinsWhileTheLastOneIsOn() {
        let next = meeting("b", startsIn: 5)
        XCTAssertFalse(isIn(next, mic: ["com.google.Chrome.helper"], others: [meeting(), next]))
        XCTAssertFalse(isIn(next, mic: ["com.google.Chrome.helper"]), "some other call, before this one starts")
        // The last one ended five minutes ago and may be running over.
        let current = meeting("b", startsIn: -5)
        XCTAssertFalse(isIn(current, mic: ["com.google.Chrome.helper"], others: [meeting("a", startsIn: -65), current]))
        XCTAssertTrue(isIn(current, mic: ["com.google.Chrome.helper"], others: [meeting("a", startsIn: -90), current]))
    }

    func testAMeetingLaterTodayIsntThisCall() {
        XCTAssertFalse(isIn(meeting(startsIn: 120), mic: ["com.google.Chrome.helper"]))
    }
}

/// Names for invitees the calendar only has an address for.
final class AttendeeNameTests: XCTestCase {
    private func names(_ people: [(String?, String)], title: String, me: [String] = [],
                       contacts: [String: String] = [:]) -> [String] {
        MeetingCalendar.attendeeNames(people.map { (name: $0.0, email: $0.1) }, me: me, title: title) { contacts[$0] }
    }

    func testTheInvitesOwnNameWins() {
        XCTAssertEqual(names([("Sam Lee", "sam@example.com")], title: "Samuel x Ana", contacts: ["sam@example.com": "Other"]), ["Sam Lee"])
    }

    func testAnAddressGivenAsTheNameIsLookedUpInContacts() {
        XCTAssertEqual(names([("samlee42@example.com", "samlee42@example.com")], title: "Sync", contacts: ["samlee42@example.com": "Sam Lee"]), ["Sam Lee"])
    }

    func testTheTitleNamesSomeoneWhoseAddressStartsWithIt() {
        for title in ["Sam x Ana", "Ana <> Sam", "Ana/Sam weekly", "1:1 with Sam", "Sam & Ana"] {
            XCTAssertEqual(names([(nil, "samlee42@example.com")], title: title), ["Sam"], title)
        }
    }

    func testTheTitleIsntStretched() {
        let address = "samlee42@example.com"
        for title in ["Sync", "Bob x Ana", "Sam", "sam x ana", "Sa x Ana"] {
            XCTAssertEqual(names([(nil, address)], title: title), [address], title)
        }
        // Two people it could be: neither.
        XCTAssertEqual(names([(nil, "samlee@example.com"), (nil, "samroe@example.com")], title: "Sam x Ana"),
                       ["samlee@example.com", "samroe@example.com"])
    }

    func testANameThatIsSomeoneElsesIsntTaken() {
        XCTAssertEqual(names([(nil, "anastasia@example.com")], title: "Nastya x Ana", me: ["Ana Lopez"]), ["anastasia@example.com"])
        XCTAssertEqual(names([("Sam", "slee@example.com"), (nil, "samroe@example.com")], title: "Sam x Ana"), ["Sam", "samroe@example.com"])
    }

    func testRepeatsAreLeftOut() {
        XCTAssertEqual(names([("Sam", "a@example.com"), ("sam", "b@example.com"), (nil, "")], title: "Sync"), ["Sam"])
    }
}
