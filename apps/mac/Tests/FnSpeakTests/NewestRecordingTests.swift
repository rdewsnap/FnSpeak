// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ApplicationServices
import XCTest
@testable import FnSpeak

/// A dictation that finishes while the next is recording leaves the pill to it.
final class NewestRecordingTests: XCTestCase {
    func testAnOlderDictationKnowsANewerOneStarted() {
        var turns = NewestRecording()
        turns.began()
        let first = turns.current
        XCTAssertTrue(turns.isNewest(first), "alone, it owns the pill")
        turns.began()
        XCTAssertFalse(turns.isNewest(first), "the new recording owns it now")
        XCTAssertTrue(turns.isNewest(turns.current))
    }

    func testAnOlderDictationOnlyGoesToTheFieldItWasSaidIn() {
        let app = AXUIElementCreateApplication(4242)
        let other = AXUIElementCreateApplication(4343)
        XCTAssertTrue(NewestRecording.sameField(startPid: 1, nowPid: 1, startElement: app, nowElement: app))
        XCTAssertFalse(NewestRecording.sameField(startPid: 1, nowPid: 1, startElement: app, nowElement: other), "another field")
        XCTAssertFalse(NewestRecording.sameField(startPid: 1, nowPid: 2, startElement: app, nowElement: app), "another app")
        XCTAssertFalse(NewestRecording.sameField(startPid: nil, nowPid: 1, startElement: nil, nowElement: nil), "no app known")
        // A field that can't be told isn't taken for the same one.
        XCTAssertFalse(NewestRecording.sameField(startPid: 1, nowPid: 1, startElement: nil, nowElement: other))
        XCTAssertFalse(NewestRecording.sameField(startPid: 1, nowPid: 1, startElement: app, nowElement: nil))
    }

    func testOnlyTheNewestWaitingCardIsShown() {
        var cards = NewestCard()
        cards.wait("older")
        cards.wait("newer")
        XCTAssertEqual(cards.take(), "newer")
        // The second queued show finds nothing.
        XCTAssertNil(cards.take())
        cards.wait("older")
        cards.shownNewer()
        XCTAssertNil(cards.take())
    }
}
