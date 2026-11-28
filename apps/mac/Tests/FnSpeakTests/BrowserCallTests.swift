// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A call in a browser tab is named after the service in the tab, not the
/// browser, so a Meet call off the calendar reads "Google Meet call".
final class BrowserCallTests: XCTestCase {
    func testMeetTabIsGoogleMeet() {
        XCTAssertEqual(MeetingDetector.browserCallService(title: "Meet - abc-defg-hij - Google Chrome"), "Google Meet")
        XCTAssertEqual(MeetingDetector.browserCallService(title: "Meet – Weekly sync"), "Google Meet")
        XCTAssertEqual(MeetingDetector.browserCallService(title: "meet.google.com is sharing your screen"), "Google Meet")
    }

    func testOtherServices() {
        XCTAssertEqual(MeetingDetector.browserCallService(title: "Call | Microsoft Teams"), "Teams")
        XCTAssertEqual(MeetingDetector.browserCallService(title: "Zoom Meeting"), "Zoom")
        XCTAssertEqual(MeetingDetector.browserCallService(title: "Whereby - Room"), "Whereby")
    }

    func testOrdinaryTabIsNoCall() {
        XCTAssertNil(MeetingDetector.browserCallService(title: "Inbox (3) - Gmail"))
    }
}
