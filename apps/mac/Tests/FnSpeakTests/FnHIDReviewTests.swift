// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import IOKit
import XCTest
@testable import FnSpeak

/// Lost Fn releases, what the tester's raw log may write, opening keyboards
/// that refuse, stale releases, Fn used as a modifier, and picking up
/// Input Monitoring granted later.
final class FnHIDReviewTests: XCTestCase {
    private func hid(_ h: TriggerHarness, _ down: Bool, _ t: TimeInterval) {
        h.trigger.handleHIDFn(down: down, at: t, page: 0xFF, usage: 0x03, vendor: 8738, product: 514)
    }

    // MARK: 1. A lost release

    func testChangingTheHotkeyMidPressEndsTheRecording() {
        let h = TriggerHarness(.fn, .hold)
        hid(h, true, 10)
        h.trigger.hotkey = .rightOption
        hid(h, false, 12)
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertFalse(h.trigger.triggerDown)
    }

    func testAKeyboardGoingAwayMidPressFinishesAndTheNextPressWorks() {
        let h = TriggerHarness(.fn, .both)
        hid(h, true, 10)
        h.trigger.fnLost("the keyboard went away")
        XCTAssertEqual(h.did, ["start", "finish"], "finished like a release, not left running")
        XCTAssertTrue(h.lines.contains { $0.contains("the keyboard went away") })
        hid(h, true, 20)
        XCTAssertEqual(h.did, ["start", "finish", "start"], "the next press isn't swallowed")
    }

    func testALostPressThatWasHandsFreeCarriesOn() {
        let h = TriggerHarness(.fn, .both)
        hid(h, true, 10); hid(h, false, 10.1); hid(h, true, 10.3)
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.trigger.fnLost("the keyboard went away")
        XCTAssertEqual(h.did, ["start", "handsFree"], "hands-free never needed the key held")
    }

    func testALostReleaseWithNothingDownDoesNothing() {
        let h = TriggerHarness(.fn)
        h.trigger.fnLost("the keyboard went away")
        XCTAssertEqual(h.did, [])
        XCTAssertTrue(h.lines.isEmpty)
    }

    func testAReleaseStillCountsWhileTheRecorderIsOpen() {
        let h = TriggerHarness(.fn, .hold)
        hid(h, true, 10)
        HotkeyMonitor.isSuspended = true
        defer { HotkeyMonitor.isSuspended = false }
        hid(h, false, 12)
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testTheListenerReportsAKeyboardThatGoesAwayWithFnDown() {
        let listener = FnHIDListener(notifications: NotificationCenter())
        var lost: [String] = []
        listener.onLost = { lost.append($0) }
        listener.track(fnDown: true, device: 7)
        listener.track(fnDown: true, device: 8)
        listener.track(fnDown: false, device: 8)
        listener.deviceRemoved(8)
        XCTAssertEqual(lost, [], "Fn was already up on that one")
        listener.deviceRemoved(7)
        XCTAssertEqual(lost, ["the keyboard holding Fn went away"])
        listener.deviceRemoved(7)
        XCTAssertEqual(lost.count, 1)
    }

    func testStoppingTheListenerWithFnDownReleasesIt() {
        let listener = FnHIDListener(notifications: NotificationCenter())
        var lost: [String] = []
        listener.onLost = { lost.append($0) }
        listener.track(fnDown: true, device: 7)
        listener.forgetHeldKeys(because: "the Fn listener stopped")
        XCTAssertEqual(lost, ["the Fn listener stopped"])
        listener.forgetHeldKeys(because: "again")
        XCTAssertEqual(lost.count, 1)
    }

    // MARK: 2. The raw log never writes typing

    func testOnTheKeyboardPageOnlyModifiersCanBeLogged() {
        for usage: UInt32 in 0x00...0xFF {
            XCTAssertEqual(FnHIDUsage.isLoggableRaw(page: 0x07, usage: usage), (0xE0...0xE7).contains(usage),
                           "keyboard usage 0x\(String(usage, radix: 16))")
        }
        XCTAssertFalse(FnHIDUsage.isLoggableRaw(page: 0x07, usage: 0xFFFF_FFFF))
        XCTAssertFalse(FnHIDUsage.logsRawValue(page: 0x07), "a modifier's usage says it all")
    }

    func testOnlyTheFnPagesLogValues() {
        XCTAssertTrue(FnHIDUsage.logsRawValue(page: 0xFF))
        XCTAssertTrue(FnHIDUsage.logsRawValue(page: 0xFF01))
        XCTAssertTrue(FnHIDUsage.logsRawValue(page: 0x0C))
        for page: UInt32 in [0xFF00, 0xFF02, 0xFFFF, 0x01, 0x08, 0x09, 0xFF0C] {
            // Mouse buttons (page 9) are left out of the raw log altogether.
            if page != 0x09 { XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: page, usage: 0x20)) }
            XCTAssertFalse(FnHIDUsage.logsRawValue(page: page), "page 0x\(String(page, radix: 16))")
        }
    }

    // MARK: 3. Keyboards that won't open

    func testOneKeyboardHeldByAnotherToolKeepsTheRest() {
        XCTAssertTrue(FnHIDListener.keepsListening(after: kIOReturnSuccess))
        XCTAssertTrue(FnHIDListener.keepsListening(after: FnHIDListener.ioReturnExclusiveAccess))
        XCTAssertTrue(FnHIDListener.keepsListening(after: FnHIDListener.ioReturnError))
        XCTAssertFalse(FnHIDListener.keepsListening(after: FnHIDListener.ioReturnNotPermitted))
    }

    func testRetriesBackOffThenWaitForAChange() {
        XCTAssertEqual(FnHIDListener.retryDelay(afterFailures: 1), 1)
        XCTAssertEqual(FnHIDListener.retryDelay(afterFailures: 2), 5)
        XCTAssertEqual(FnHIDListener.retryDelay(afterFailures: 3), 30)
        XCTAssertNil(FnHIDListener.retryDelay(afterFailures: 4))
    }

    // MARK: 4. A stale release

    func testATapUpQueuedBehindTheNextPressDoesntEndIt() {
        var paths = FnPaths()
        XCTAssertEqual(paths.report(.flag, down: true, at: 10), .press)
        XCTAssertEqual(paths.report(.hid, down: false, at: 10.1), .release)
        XCTAssertEqual(paths.report(.hid, down: true, at: 10.25), .press)
        // The tap's up for the first press, stamped 10.1, handled late.
        XCTAssertEqual(paths.report(.flag, down: false, at: 10.101), .none)
        XCTAssertTrue(paths.down)
        XCTAssertEqual(paths.report(.hid, down: false, at: 10.4), .release)
    }

    // MARK: 5. Fn used as a modifier on an Apple keyboard

    func testFnPlusAnArrowRightAwayStillCancels() {
        let h = TriggerHarness(.fn)
        hid(h, true, 10)
        h.send(HotkeyEvent(.down, 123, .function, at: 10.01))
        XCTAssertEqual(h.did, ["start", "cancel"])
    }

    func testFnPlusDeleteRightAwayStillCancels() {
        let h = TriggerHarness(.fn)
        hid(h, true, 10)
        h.send(HotkeyEvent(.down, 51, .function, at: 10.02))
        XCTAssertEqual(h.did, ["start", "cancel"])
    }

    func testOnlyControlSpaceSentWithTheHIDFnIsTheSameKey() {
        let h = TriggerHarness(.fn)
        hid(h, true, 10)
        h.send(HotkeyEvent(.down, 49, [], at: 10.004))
        XCTAssertEqual(h.did, ["start", "cancel"], "Space without ⌃ is a key typed with Fn held")
    }

    // MARK: 6. Input Monitoring granted later

    func testTheListenerLooksAgainWhenTheAppBecomesActive() {
        let center = NotificationCenter()
        let listener = FnHIDListener(notifications: center)
        let before = listener.refreshCount
        center.post(name: NSApplication.didBecomeActiveNotification, object: nil)
        XCTAssertEqual(listener.refreshCount, before + 1)
    }
}
