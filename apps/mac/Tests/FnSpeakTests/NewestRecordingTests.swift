// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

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
}
