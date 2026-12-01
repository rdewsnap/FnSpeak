// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The start sound waits for the microphone to deliver audio, so it isn't
/// lost while a headset switches mode, and never plays after the stop.
final class StartCueTests: XCTestCase {
    func testPlaysOnceWhenTheMicrophoneIsLive() {
        var cue = Sounds.StartCue()
        cue.arm()
        XCTAssertTrue(cue.microphoneLive())
        XCTAssertFalse(cue.microphoneLive())
    }

    func testNothingWhenNotArmed() {
        var cue = Sounds.StartCue()
        XCTAssertFalse(cue.microphoneLive())
    }

    func testAStopBeforeTheMicrophoneOpensDropsIt() {
        var cue = Sounds.StartCue()
        cue.arm()
        cue.disarm()
        XCTAssertFalse(cue.microphoneLive())
    }
}
