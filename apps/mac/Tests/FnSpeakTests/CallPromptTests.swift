// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The "Transcribe meeting" pill shows the icon of whatever the call is in. A call
/// off the calendar is named "<service> call", so the service comes from that.
final class CallPromptTests: XCTestCase {
    func testServiceFromACallName() {
        XCTAssertEqual(JoinLink.service(fromCallTitle: "Google Meet call"), "Google Meet")
        XCTAssertEqual(JoinLink.service(fromCallTitle: "zoom.us call"), "zoom.us")
        XCTAssertEqual(JoinLink.service(fromCallTitle: "FaceTime call"), "FaceTime")
    }

    func testACalendarTitleIsNoService() {
        XCTAssertNil(JoinLink.service(fromCallTitle: "Weekly sync"))
        XCTAssertNil(JoinLink.service(fromCallTitle: " call"))
        XCTAssertNil(JoinLink.service(fromCallTitle: "Sales call with Acme"))
    }

    func testWebServicesHaveAnAddressToFindTheirBrowser() {
        XCTAssertEqual(JoinLink.webAddress(forService: "Google Meet")?.host, "meet.google.com")
        XCTAssertEqual(JoinLink.webAddress(forService: "Whereby")?.host, "whereby.com")
        XCTAssertNil(JoinLink.webAddress(forService: "zoom.us"))
    }

    func testPromptHeadings() {
        XCTAssertEqual(Overlay.MeetingPrompt.heading(detected: true, when: ""), "Transcribe meeting")
        XCTAssertEqual(Overlay.MeetingPrompt.heading(detected: false, when: "now"), "On now")
        XCTAssertEqual(Overlay.MeetingPrompt.heading(detected: false, when: "in 5 min"), "Starts in 5 min")
    }
}
