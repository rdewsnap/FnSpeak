// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// What each meeting stream heard, for the log: enough to tell a silent or
/// too-quiet microphone from one nobody spoke into.
final class LevelTallyTests: XCTestCase {
    func testNothingHeard() {
        XCTAssertEqual(LevelTally().summary, "nothing")
    }

    func testCountsSecondsLoudestAndSpeechShare() {
        var tally = LevelTally()
        tally.add([Float](repeating: 0.1, count: 16_000))
        tally.add([Float](repeating: 0.001, count: 16_000))
        XCTAssertEqual(tally.summary, "2 s, loudest 0.100, 50% above the speech floor")
    }

    func testQuietSpeechStaysUnderTheFloor() {
        var tally = LevelTally()
        tally.add([Float](repeating: 0.004, count: 32_000))
        XCTAssertEqual(tally.summary, "2 s, loudest 0.004, 0% above the speech floor")
    }
}
