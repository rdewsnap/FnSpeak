// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The pill's Meeting button starts at once when there's a call to record,
/// and asks first when nothing looks like one, so a stray click doesn't
/// start recording the room.
final class MeetingStartGuardTests: XCTestCase {
    private typealias App = MeetingDetector.App

    private let faceTime = App(bundleId: "com.apple.FaceTime", name: "FaceTime") { [] }
    private let chromeMeet = App(bundleId: "com.google.Chrome", name: "Google Chrome") { ["Inbox", "Meet - abc-defg-hij"] }
    private let chromeMail = App(bundleId: "com.google.Chrome", name: "Google Chrome") { ["Inbox (3) - Gmail"] }
    private let zoomIdle = App(bundleId: "us.zoom.xos", name: "zoom.us") { ["Zoom Workplace"] }
    private let zoomCall = App(bundleId: "us.zoom.xos", name: "zoom.us") { ["Zoom Workplace", "Zoom Meeting"] }
    private let slackIdle = App(bundleId: "com.tinyspeck.slackmacgap", name: "Slack") { ["general - Acme - Slack"] }
    private let slackHuddle = App(bundleId: "com.tinyspeck.slackmacgap", name: "Slack") { ["Huddle with Sam - Slack"] }
    private let finder = App(bundleId: "com.apple.finder", name: "Finder") { ["Downloads"] }

    private func confirm(calendar: Bool = false, front: App? = nil, running: [App] = [], mic: Bool = false) -> Bool {
        MeetingDetector.shouldConfirmStart(calendarMeetingNow: calendar, front: front, running: running, micInUse: mic)
    }

    func testNothingGoingOnAsksFirst() {
        XCTAssertTrue(confirm(front: finder, running: [finder]))
        XCTAssertTrue(confirm())
    }

    func testMeetingOnTheCalendarNowStartsAtOnce() {
        XCTAssertFalse(confirm(calendar: true, front: finder, running: [finder]))
    }

    func testCallAppInFrontStartsAtOnce() {
        XCTAssertFalse(confirm(front: faceTime, running: [finder, faceTime]))
    }

    func testBrowserCallInFrontStartsAtOnce() {
        XCTAssertFalse(confirm(front: chromeMeet, running: [chromeMeet]))
    }

    func testOrdinaryBrowserTabAsksFirst() {
        XCTAssertTrue(confirm(front: chromeMail, running: [chromeMail], mic: true))
    }

    func testCallBehindOtherWindowsCountsWithTheMicInUse() {
        XCTAssertFalse(confirm(front: finder, running: [finder, chromeMeet], mic: true))
        XCTAssertFalse(confirm(front: finder, running: [finder, faceTime], mic: true))
        XCTAssertFalse(confirm(front: finder, running: [finder, zoomCall], mic: true))
    }

    func testCallAppBehindOtherWindowsWithTheMicIdleAsksFirst() {
        XCTAssertTrue(confirm(front: finder, running: [finder, faceTime], mic: false))
        XCTAssertTrue(confirm(front: finder, running: [finder, chromeMeet], mic: false))
    }

    func testMicInUseWithNoCallAppAsksFirst() {
        XCTAssertTrue(confirm(front: finder, running: [finder, chromeMail], mic: true))
    }

    /// Zoom and Slack stay open all day, so only a call window counts.
    func testZoomAndSlackNeedACallWindow() {
        XCTAssertTrue(confirm(front: slackIdle, running: [slackIdle, zoomIdle], mic: true))
        XCTAssertTrue(confirm(front: zoomIdle, running: [zoomIdle]))
        XCTAssertFalse(confirm(front: slackHuddle, running: [slackHuddle]))
        XCTAssertFalse(confirm(front: zoomCall, running: [zoomCall]))
    }

    func testCallNamesFollowTheDetector() {
        XCTAssertEqual(MeetingDetector.callName(of: faceTime, strict: true), "FaceTime")
        XCTAssertEqual(MeetingDetector.callName(of: chromeMeet, strict: true), "Google Meet")
        XCTAssertNil(MeetingDetector.callName(of: zoomIdle, strict: true))
        // During a calendar event Zoom or Slack in use is enough.
        XCTAssertEqual(MeetingDetector.callName(of: zoomIdle, strict: false), "zoom.us")
        XCTAssertNil(MeetingDetector.callName(of: finder, strict: false))
    }
}
