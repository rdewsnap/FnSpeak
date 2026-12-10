// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// Fn read from a keyboard's HID values: the usages kept, joining it with
/// the Fn flag, the recorder, and what a report descriptor declares.
final class FnHIDTests: XCTestCase {
    // MARK: Usages

    func testOnlyTheFnAndGlobeUsagesAreKept() {
        XCTAssertTrue(FnHIDUsage.isFn(page: 0xFF, usage: 0x03))
        XCTAssertTrue(FnHIDUsage.isFn(page: 0xFF01, usage: 0x03))
        XCTAssertTrue(FnHIDUsage.isFn(page: 0x0C, usage: 0x29D))
        XCTAssertFalse(FnHIDUsage.isFn(page: 0x07, usage: 0x04), "A")
        XCTAssertFalse(FnHIDUsage.isFn(page: 0x07, usage: 0xE0), "left control")
        XCTAssertFalse(FnHIDUsage.isFn(page: 0x0C, usage: 0xCD), "play/pause")
        XCTAssertFalse(FnHIDUsage.isFn(page: 0xFF, usage: 0x04))
    }

    func testTheRawLogNeverSeesTypingKeys() {
        for usage: UInt32 in [0x04, 0x1D, 0x1E, 0x27, 0x28, 0x2C, 0x38, 0x39, 0x4F, 0x54, 0x67, 0x87, 0x89, 0xB0, 0xDD] {
            XCTAssertFalse(FnHIDUsage.isLoggableRaw(page: 0x07, usage: usage), "keyboard usage \(usage)")
        }
        for usage: UInt32 in 0xE0...0xE7 { XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: 0x07, usage: usage)) }
        XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: 0xFF, usage: 0x03))
        XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: 0x0C, usage: 0x29D))
        XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: 0xFF00, usage: 0x77))
    }

    func testAMouseIsLeftOutOfTheRawLog() {
        // A tester's mouse filled the 200-line budget with these in a second.
        for usage: UInt32 in [0x30, 0x31, 0x38] { XCTAssertFalse(FnHIDUsage.isLoggableRaw(page: 0x01, usage: usage)) }
        XCTAssertFalse(FnHIDUsage.isLoggableRaw(page: 0x09, usage: 0x01), "mouse button")
        XCTAssertFalse(FnHIDUsage.isLoggableRaw(page: 0x0C, usage: 0x238), "horizontal scroll")
        XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: 0x01, usage: 0x81), "system power and sleep keys stay")
        XCTAssertTrue(FnHIDUsage.isLoggableRaw(page: 0x07, usage: 0xE0), "Left Control, as his Fn key sends")
    }

    // MARK: Joining the two paths

    func testAnAppleKeyboardSeenOnBothPathsPressesOnce() {
        var paths = FnPaths()
        XCTAssertEqual(paths.report(.flag, down: true, at: 10), .press)
        XCTAssertEqual(paths.report(.hid, down: true, at: 10.001), .none)
        XCTAssertEqual(paths.report(.hid, down: false, at: 11), .release)
        XCTAssertEqual(paths.report(.flag, down: false, at: 11.002), .none)
        XCTAssertFalse(paths.down)
    }

    func testALateDownFromTheOtherPathAfterTheReleaseIsAnEcho() {
        var paths = FnPaths()
        XCTAssertEqual(paths.report(.flag, down: true, at: 10), .press)
        XCTAssertEqual(paths.report(.flag, down: false, at: 10.1), .release)
        // HID's down, stamped before the release, handled after it.
        XCTAssertEqual(paths.report(.hid, down: true, at: 10.002), .none)
        XCTAssertEqual(paths.report(.hid, down: false, at: 10.101), .none)
        // A real second tap a moment later still counts.
        XCTAssertEqual(paths.report(.hid, down: true, at: 10.3), .press)
    }

    func testHIDAloneMakesAPress() {
        var paths = FnPaths()
        XCTAssertEqual(paths.report(.hid, down: true, at: 10), .press)
        XCTAssertEqual(paths.pressedBy, .hid)
        XCTAssertEqual(paths.report(.hid, down: true, at: 10.5), .none, "a repeat")
        XCTAssertEqual(paths.report(.hid, down: false, at: 12), .release)
    }

    // MARK: The trigger

    private func hid(_ h: TriggerHarness, _ down: Bool, _ t: TimeInterval) {
        h.trigger.handleHIDFn(down: down, at: t, page: 0xFF, usage: 0x03, vendor: 8738, product: 514)
    }

    func testFnReadFromHIDDictates() {
        let h = TriggerHarness(.fn)
        hid(h, true, 10)
        hid(h, false, 12)
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertTrue(h.lines.contains("Fn key: HID saw page 0xff usage 0x3 down from vendor 8738 product 514: press"))
    }

    func testFnFromHIDAndTheFlagDictatesOnce() {
        let h = TriggerHarness(.fn)
        h.send(HotkeyEvent(.flags, 63, .function, at: 10))
        hid(h, true, 10.002)
        hid(h, false, 12)
        h.send(HotkeyEvent(.flags, 63, [], at: 12.001))
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertTrue(h.lines.contains { $0.contains("already down (the Fn flag got there first)") })
    }

    func testADoubleTapReadFromHIDGoesHandsFree() {
        let h = TriggerHarness(.fn)
        hid(h, true, 10); hid(h, false, 10.1); hid(h, true, 10.3); hid(h, false, 10.4)
        XCTAssertEqual(h.did, ["start", "handsFree"])
        hid(h, true, 13); hid(h, false, 13.1)
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
    }

    func testAChordSentWithTheHIDFnIsNotFnUsedAsAModifier() {
        // A key that sends the Fn usage and ⌃Space together.
        let h = TriggerHarness(.fn)
        hid(h, true, 10)
        h.send(ctrlDown(10.003), space(.down, 10.004))
        XCTAssertEqual(h.did, ["start"], "not cancelled")
        h.send(space(.up, 12), ctrlUp(12))
        hid(h, false, 12.001)
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testFnFromHIDUsedAsAModifierStillCancels() {
        let h = TriggerHarness(.fn)
        hid(h, true, 10)
        h.send(HotkeyEvent(.down, 123, [], at: 10.3))   // an arrow, 300 ms in
        XCTAssertEqual(h.did, ["start", "cancel"])
    }

    func testHIDFnDoesNothingWhenFnIsntTheHotkey() {
        let h = TriggerHarness(.controlSpace)
        hid(h, true, 10)
        hid(h, false, 11)
        XCTAssertEqual(h.did, [])
    }

    // MARK: The notice and permission

    func testTheNoticeNeedsBothPathsToHaveSeenNothing() {
        XCTAssertEqual(FnKeyWatch.notice(warn: false, hidRunning: false, inputMonitoring: .denied), .none)
        XCTAssertEqual(FnKeyWatch.notice(warn: true, hidRunning: true, inputMonitoring: .allowed), .missing)
        XCTAssertEqual(FnKeyWatch.notice(warn: true, hidRunning: false, inputMonitoring: .denied), .needsInputMonitoring(.denied))
        XCTAssertEqual(FnKeyWatch.notice(warn: true, hidRunning: false, inputMonitoring: .notAsked), .needsInputMonitoring(.notAsked))
        XCTAssertFalse(FnFallback.needsInputMonitoringText.contains("don't send"), "doesn't blame the keyboard")
        XCTAssertFalse(FnFallback.needsInputMonitoringText.contains("!"))
    }

    // MARK: The recorder

    func testTheRecorderRecordsFnFromHID() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.hidFn(down: true, at: 10), .nothing)
        XCTAssertEqual(capture.hidFn(down: false, at: 10.2), .captured(.fn))
    }

    func testTheChordTheSameKeySendsWhileFnIsDownIsIgnored() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.hidFn(down: true, at: 10), .nothing)
        XCTAssertEqual(capture.flagsChanged(keyCode: 59, flags: leftControl, at: 10.001), .nothing)
        XCTAssertEqual(capture.keyDown(keyCode: 49, flags: leftControl, at: 10.001), .nothing)
        XCTAssertEqual(capture.flagsChanged(keyCode: 59, flags: [], at: 10.006), .nothing)
        XCTAssertEqual(capture.hidFn(down: false, at: 10.006), .captured(.fn))
    }

    func testAChordJustBeforeTheHIDFnIsTheSameKey() {
        XCTAssertTrue(HotkeyCapture.sameKeyAsFn(keyAt: 10, fnAt: 10.004))
        XCTAssertTrue(HotkeyCapture.sameKeyAsFn(keyAt: 10.004, fnAt: 10))
        XCTAssertFalse(HotkeyCapture.sameKeyAsFn(keyAt: 10, fnAt: 10.3))
        XCTAssertFalse(HotkeyCapture.sameKeyAsFn(keyAt: 10, fnAt: nil))
    }

    func testAnHIDReleaseWithoutAPressRecordsNothing() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.hidFn(down: false, at: 10), .nothing)
    }

    // MARK: Report descriptors

    func testADescriptorWithApplesFnByte() {
        // A keyboard report whose reserved byte is the Apple top case Fn
        // usage, as Apple keyboards and keyboards copying them declare it.
        let bytes: [UInt8] = [
            0x05, 0x01, 0x09, 0x06, 0xA1, 0x01,             // Generic Desktop, Keyboard, Collection
            0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02,
            0x05, 0xFF, 0x09, 0x03, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02, // Apple top case, KeyboardFn
            0x05, 0x07, 0x19, 0x00, 0x2A, 0xFF, 0x00, 0x95, 0x06, 0x81, 0x00,
            0xC0,
        ]
        let summary = HIDDescriptorSummary.read(bytes)
        XCTAssertEqual(summary.pages, [0x01, 0x07, 0xFF])
        XCTAssertTrue(summary.appleFn)
        XCTAssertFalse(summary.globe)
        XCTAssertEqual(summary.text, "usage pages 0x1 0x7 0xff; Apple Fn usage yes; Globe usage no")
    }

    func testADescriptorWhoseConsumerRangeCoversGlobe() {
        let bytes: [UInt8] = [
            0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01,             // Consumer, Consumer Control
            0x19, 0x00, 0x2A, 0xFF, 0x03, 0x15, 0x00, 0x26, 0xFF, 0x03, 0x75, 0x10, 0x95, 0x01, 0x81, 0x00,
            0xC0,
        ]
        let summary = HIDDescriptorSummary.read(bytes)
        XCTAssertTrue(summary.globe)
        XCTAssertFalse(summary.appleFn)
    }

    func testAVendorKeyboardPageFnWithATwoByteUsagePage() {
        let bytes: [UInt8] = [0x06, 0x01, 0xFF, 0x09, 0x03, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02]
        let summary = HIDDescriptorSummary.read(bytes)
        XCTAssertEqual(summary.pages, [0xFF01])
        XCTAssertTrue(summary.appleFn)
    }

    func testAPlainKeyboardDeclaresNeither() {
        let bytes: [UInt8] = [0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00, 0xC0]
        let summary = HIDDescriptorSummary.read(bytes)
        XCTAssertFalse(summary.appleFn)
        XCTAssertFalse(summary.globe)
    }

    func testATruncatedDescriptorDoesntCrash() {
        _ = HIDDescriptorSummary.read([0x06, 0x01])
        _ = HIDDescriptorSummary.read([0xFE, 0x05])
        _ = HIDDescriptorSummary.read([])
    }
}
