// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// What a meeting on the calendar offers, in the pill's agenda and the
/// Meetings page's "Coming up".
final class MeetingRowActionsTests: XCTestCase {
    func testTodaysMeetingWithALinkCanBeJoinedOrJoinedAndTranscribed() {
        let actions = MeetingRowActions(hasLink: true, today: true, recording: false)
        XCTAssertTrue(actions.join)
        XCTAssertTrue(actions.transcribe)
        XCTAssertTrue(actions.canTranscribe)
        XCTAssertEqual(actions.transcribeLabel, "Join + transcribe")
        XCTAssertEqual(actions.click, .joinAndTranscribe)
    }

    func testAlreadyInTheCallItIsOnlyTranscribed() {
        let actions = MeetingRowActions(hasLink: true, today: true, recording: false, inCall: true)
        XCTAssertTrue(actions.canTranscribe)
        XCTAssertEqual(actions.transcribeLabel, "Transcribe")
        XCTAssertEqual(actions.click, .transcribe)
    }

    func testTodaysMeetingWithoutALinkIsTranscribed() {
        let actions = MeetingRowActions(hasLink: false, today: true, recording: false)
        XCTAssertFalse(actions.join)
        XCTAssertTrue(actions.transcribe)
        XCTAssertTrue(actions.canTranscribe)
        XCTAssertEqual(actions.transcribeLabel, "Transcribe")
        XCTAssertEqual(actions.click, .transcribe)
    }

    func testALaterMeetingWithALinkCanOnlyBeJoined() {
        let actions = MeetingRowActions(hasLink: true, today: false, recording: false)
        XCTAssertTrue(actions.join)
        XCTAssertFalse(actions.transcribe)
        XCTAssertFalse(actions.canTranscribe)
        // Clicking the row itself shows what's coming up rather than joining a call days off.
        XCTAssertEqual(actions.click, .showUpcoming)
    }

    func testALaterMeetingWithoutALinkShowsWhatsComingUp() {
        let actions = MeetingRowActions(hasLink: false, today: false, recording: false)
        XCTAssertFalse(actions.join)
        XCTAssertFalse(actions.transcribe)
        XCTAssertEqual(actions.click, .showUpcoming)
    }

    func testWhileRecordingTranscribeIsShownButOff() {
        let actions = MeetingRowActions(hasLink: true, today: true, recording: true)
        XCTAssertTrue(actions.join)
        XCTAssertTrue(actions.transcribe)
        XCTAssertFalse(actions.canTranscribe)
        // The call can still be joined.
        XCTAssertEqual(actions.click, .join)
    }

    func testWhileRecordingAMeetingWithoutALinkShowsWhatsComingUp() {
        let actions = MeetingRowActions(hasLink: false, today: true, recording: true)
        XCTAssertFalse(actions.canTranscribe)
        XCTAssertEqual(actions.click, .showUpcoming)
    }
}
