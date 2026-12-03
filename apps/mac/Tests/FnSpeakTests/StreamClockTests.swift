// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A meeting's streams are kept on one clock, so the far side heard by the
/// microphone lines up with what the Mac played and the echo check can
/// take it out.
final class StreamClockTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_000)

    func testAMicrophoneThatStartsLateIsLinedUp() {
        // First buffer 125 ms after the meeting started, 2048 frames at
        // 48 kHz (683 samples at 16 kHz). Without lining it up the whole
        // mic stream ran early by the gap.
        var clock = StreamClock(start: start)
        let gap = clock.feed(683, now: start.addingTimeInterval(0.125))
        XCTAssertEqual(gap, 2_000 - 683)
        XCTAssertEqual(clock.fed, 2_000)
        XCTAssertEqual(clock.firstGap, 2_000 - 683)
    }

    func testJitterAfterTheFirstChunkIsLeftAlone() {
        var clock = StreamClock(start: start)
        _ = clock.feed(683, now: start.addingTimeInterval(0.125))
        // 100 ms late: jitter, not a pause.
        XCTAssertEqual(clock.feed(683, now: start.addingTimeInterval(0.25)), 0)
    }

    func testAPauseOverHalfASecondIsFilled() {
        var clock = StreamClock(start: start)
        _ = clock.feed(1_600, now: start.addingTimeInterval(0.1))
        let gap = clock.feed(1_600, now: start.addingTimeInterval(1.0))
        XCTAssertEqual(gap, 16_000 - 1_600 - 1_600)
    }

    func testAStreamAheadOfTheClockGetsNothing() {
        var clock = StreamClock(start: start)
        XCTAssertEqual(clock.feed(4_000, now: start.addingTimeInterval(0.1)), 0)
    }

    func testARestartedMicrophoneIsLinedUpAgain() {
        var clock = StreamClock(start: start)
        _ = clock.feed(1_600, now: start.addingTimeInterval(0.1))
        clock.started = false
        // Back a little later after the output changed.
        let gap = clock.feed(683, now: start.addingTimeInterval(0.375))
        XCTAssertEqual(gap, 6_000 - 1_600 - 683)
    }
}
