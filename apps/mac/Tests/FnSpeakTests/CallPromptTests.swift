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

    func testAWebServiceIsNeverShownWithItsBrowser() {
        // No Meet or Whereby logo is bundled in tests, and the browser they open in
        // must not stand in for one: the pill draws its camera instead.
        XCTAssertNil(ServiceLogo.image(forService: "Whereby"))
        XCTAssertNil(JoinLink.icon(for: URL(string: "https://whereby.com/team-room")!))
        if !ServiceLogo.bundled.contains("service-google-meet") {
            XCTAssertNil(JoinLink.icon(forService: "Google Meet"))
            XCTAssertNil(JoinLink.icon(for: URL(string: "https://meet.google.com/abc-defg-hij")!))
        }
    }

    func testOnlyACallOffTheCalendarIsNamedForItsService() {
        // A calendar event called "Zoom call" may well have a Meet link; its link decides.
        XCTAssertNil(JoinLink.serviceNamedInCall(id: "7F3A-EVENT", title: "Zoom call"))
        XCTAssertNil(JoinLink.serviceNamedInCall(id: "7F3A-EVENT", title: "Music call"))
        XCTAssertEqual(JoinLink.serviceNamedInCall(id: "call-1764300000", title: "Google Meet call"), "Google Meet")
        XCTAssertNil(JoinLink.serviceNamedInCall(id: "call-1764300000", title: "Weekly sync"))
    }

    func testAServiceIconIsNeverJustAnyRunningApp() {
        // Finder is always running, and is no call app.
        XCTAssertNil(JoinLink.icon(forService: "Finder"))
    }

    func testPromptHeadings() {
        XCTAssertEqual(Overlay.MeetingPrompt.heading(detected: true, when: ""), "Transcribe meeting")
        XCTAssertEqual(Overlay.MeetingPrompt.heading(detected: false, when: "now"), "On now")
        XCTAssertEqual(Overlay.MeetingPrompt.heading(detected: false, when: "in 5 min"), "Starts in 5 min")
    }
}
