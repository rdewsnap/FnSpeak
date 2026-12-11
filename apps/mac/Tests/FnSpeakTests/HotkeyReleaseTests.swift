// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// When the key really came up: the time a finish carries, and the release
/// seen on the tap's thread while the main one is still busy.
final class HotkeyReleaseTests: XCTestCase {
    private let key: UInt16 = 96 // F5
    private func down(_ t: TimeInterval) -> HotkeyEvent { HotkeyEvent(.down, key, at: t) }
    private func up(_ t: TimeInterval) -> HotkeyEvent { HotkeyEvent(.up, key, at: t) }
    private func fn(_ down: Bool, _ t: TimeInterval) -> HotkeyEvent { HotkeyEvent(.flags, 63, down ? .function : [], at: t) }

    // MARK: - What a finish carries

    func testAHeldKeyFinishesAtItsOwnRelease() {
        let h = TriggerHarness(.fn)
        h.send(fn(true, 10), fn(false, 12.5))
        XCTAssertEqual(h.finishedAt, [12.5])
    }

    func testATogglePressFinishesAtThatPress() {
        let h = TriggerHarness(Hotkey(keyCode: key, modifiers: []), .toggle)
        h.send(down(10), up(10.1), down(15))
        XCTAssertEqual(h.finishedAt, [15])
    }

    func testAnFnReleaseMadeUpForSleepCarriesNoTime() {
        let h = TriggerHarness(.fn)
        h.send(fn(true, 10))
        h.trigger.fnLost("the Mac went to sleep")
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertEqual(h.finishedAt, [nil])
    }

    // MARK: - Seen before it's handled

    /// Presses `press` with `style`, and while the recording is starting
    /// lets the tap see `meanwhile`. Returns the ends reported.
    private func ends(_ hotkey: Hotkey, _ style: HotkeyTrigger.Style, _ press: HotkeyEvent, meanwhile: [HotkeyEvent]) -> [TimeInterval?] {
        let h = TriggerHarness(hotkey, style)
        let ahead = HotkeyLookahead()
        var ends: [TimeInterval?] = []
        ahead.onEnd = { ends.append($0) }
        h.trigger.onStart = {
            ahead.follow(h.trigger, starting: true)
            meanwhile.forEach(ahead.saw)
            return true
        }
        ahead.saw(press)
        ahead.handling()
        h.send(press)
        return ends.filter { $0 != nil }
    }

    func testAReleaseIsSeenWhileTheMainThreadIsBusy() {
        XCTAssertEqual(ends(.fn, .both, fn(true, 10), meanwhile: [fn(false, 10.4)]), [10.4])
        let f5 = Hotkey(keyCode: key, modifiers: [])
        XCTAssertEqual(ends(f5, .hold, down(10), meanwhile: [up(10.1)]), [10.1])
        XCTAssertEqual(ends(f5, .toggle, down(10), meanwhile: [up(10.1), down(10.9)]), [10.9])
    }

    func testAReleaseThatEndsNothingIsNotAnEnd() {
        let f5 = Hotkey(keyCode: key, modifiers: [])
        XCTAssertEqual(ends(f5, .toggle, down(10), meanwhile: [up(10.4)]), [])
        XCTAssertEqual(ends(f5, .both, down(10), meanwhile: [up(10.1)]), [], "a tap, maybe the first of two")
        XCTAssertEqual(ends(f5, .both, down(10), meanwhile: [up(10.1), down(10.2), up(10.3)]), [], "a double-tap")
    }

    func testACancelIsAnEndToo() {
        XCTAssertEqual(ends(.fn, .both, fn(true, 10), meanwhile: [HotkeyEvent(.down, 53, at: 10.3)]), [10.3], "Esc")
        XCTAssertEqual(ends(.fn, .both, fn(true, 10), meanwhile: [HotkeyEvent(.down, 123, .function, at: 10.1)]), [10.1], "Fn+arrow")
    }

    /// The recording is already running when the release is seen.
    func testAReleaseIsSeenDuringTheRecording() {
        let h = TriggerHarness(.fn)
        let ahead = HotkeyLookahead()
        var ends: [TimeInterval?] = []
        h.send(fn(true, 10))
        ahead.follow(h.trigger)
        ahead.onEnd = { ends.append($0) }
        ahead.saw(fn(false, 13))
        XCTAssertEqual(ends, [13])
        XCTAssertEqual(h.did, ["start"], "only looking")
        // Asked again, as after the microphone is asked for.
        ahead.report()
        XCTAssertEqual(ends, [13, 13])
    }

    /// Once the main thread has handled everything and the recording goes
    /// on, there is no end; once it's over there is nothing to say.
    func testCatchingUpClearsTheEndOnlyWhileRecording() {
        let h = TriggerHarness(.fn)
        let ahead = HotkeyLookahead()
        var ends: [TimeInterval?] = []
        h.send(fn(true, 10))
        ahead.follow(h.trigger)
        ahead.onEnd = { ends.append($0) }
        ahead.saw(fn(false, 13))
        ahead.handling()
        ahead.follow(h.trigger)
        XCTAssertEqual(ends, [13, nil])
        h.send(fn(false, 13))
        ahead.follow(h.trigger)
        XCTAssertEqual(ends, [13, nil])
        ahead.saw(fn(true, 14))
        XCTAssertEqual(ends, [13, nil])
    }
}
