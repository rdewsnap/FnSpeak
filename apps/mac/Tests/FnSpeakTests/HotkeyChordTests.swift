// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// Drives a HotkeyTrigger with made-up events and records what it did.
final class TriggerHarness {
    let trigger = HotkeyTrigger()
    var did: [String] = []
    /// When each finish says the key was let go; nil for none.
    var finishedAt: [TimeInterval?] = []
    var lines: [String] = []
    private var timers: [() -> Void] = []
    var startAllowed = true

    init(_ hotkey: Hotkey, _ style: HotkeyTrigger.Style = .both) {
        trigger.hotkey = hotkey
        trigger.style = style
        trigger.onStart = { [unowned self] in
            did.append(startAllowed ? "start" : "refused")
            return startAllowed
        }
        trigger.onFinish = { [unowned self] in
            did.append("finish")
            finishedAt.append($0)
        }
        trigger.onCancel = { [unowned self] in did.append("cancel") }
        trigger.onHandsFree = { [unowned self] in did.append("handsFree") }
        trigger.whyNotStarted = { "paused" }
        trigger.schedule = { [unowned self] _, fire in timers.append(fire) }
        trigger.log = { [unowned self] in lines.append($0) }
        trigger.fnSetting = { "0" }
    }

    var timersArmed: Int { timers.count }

    /// The double-tap wait runs out.
    func fireTimers() {
        let pending = timers
        timers = []
        pending.forEach { $0() }
    }

    func send(_ events: HotkeyEvent...) { events.forEach(trigger.handle) }
}

/// Raw flags as macOS sends them: the device-independent bit plus the
/// left/right bit.
let leftControl = NSEvent.ModifierFlags(rawValue: NSEvent.ModifierFlags.control.rawValue | 0x1)
let rightOptionFlags = NSEvent.ModifierFlags(rawValue: NSEvent.ModifierFlags.option.rawValue | 0x40)

func ctrlDown(_ t: TimeInterval) -> HotkeyEvent { HotkeyEvent(.flags, 59, leftControl, at: t) }
func ctrlUp(_ t: TimeInterval) -> HotkeyEvent { HotkeyEvent(.flags, 59, [], at: t) }
func space(_ kind: HotkeyEvent.Kind, _ t: TimeInterval, ctrl: Bool = true, repeat isRepeat: Bool = false) -> HotkeyEvent {
    HotkeyEvent(kind, 49, ctrl ? leftControl : [], at: t, isRepeat: isRepeat)
}

/// ⌃Space as a hotkey, with the sequences a keyboard that sends the chord
/// for one key (a Globe key mapped to ⌃Space) can produce.
final class HotkeyChordTests: XCTestCase {
    // MARK: Held chords

    func testAChordDownInTheSameMillisecondAndHeldDictatesUntilLetGo() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10))
        h.send(space(.down, 10.5, repeat: true), space(.down, 10.53, repeat: true))
        h.send(space(.up, 12), ctrlUp(12))
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertEqual(h.timersArmed, 0)
    }

    func testKeyUpBeforeModifierUpEndsThePressOnce() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.001), space(.up, 11), ctrlUp(11.002))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testModifierLetGoFirstEndsThePressAndTheLateKeyUpChangesNothing() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.001), ctrlUp(11))
        XCTAssertEqual(h.did, ["start", "finish"])
        // The key still held repeats without ⌃: that's typing, not the hotkey.
        h.send(space(.down, 11.05, ctrl: false, repeat: true), space(.up, 11.2, ctrl: false))
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertFalse(h.trigger.triggerDown)
    }

    func testAutoRepeatKeyDownsNeverStartAnotherRecording() {
        let h = TriggerHarness(.controlSpace, .hold)
        h.send(ctrlDown(10), space(.down, 10))
        for i in 1...20 { h.send(space(.down, 10.4 + Double(i) * 0.03, repeat: true)) }
        h.send(space(.up, 11.5), ctrlUp(11.5))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    // MARK: Momentary chords

    func testAMomentaryChordWhileTheKeyIsStillHeldActsAsATap() {
        // The keyboard sends ⌃Space down and up within 8 ms however long the
        // key is held. Before, "both" started a recording, then cancelled it
        // 350 ms later as an unanswered first tap of a double-tap.
        let h = TriggerHarness(.controlSpace, .both)
        h.send(ctrlDown(10), space(.down, 10), space(.up, 10.008), ctrlUp(10.008))
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.fireTimers()
        XCTAssertEqual(h.did, ["start", "handsFree"], "the recording carries on")
        XCTAssertTrue(h.trigger.active)
        // The next press of the key finishes it.
        h.send(ctrlDown(13), space(.down, 13), space(.up, 13.006), ctrlUp(13.006))
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
        XCTAssertFalse(h.trigger.active)
        h.fireTimers()
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
    }

    func testAMomentaryChordInHoldStyleTogglesInsteadOfFinishingAtOnce() {
        // Before, hold style finished an 8 ms recording straight away.
        let h = TriggerHarness(.controlSpace, .hold)
        h.send(ctrlDown(10), space(.down, 10), space(.up, 10.008), ctrlUp(10.008))
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.send(ctrlDown(14), space(.down, 14), space(.up, 14.01), ctrlUp(14.01))
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
    }

    func testAMomentaryChordInToggleStyleWorksAsBefore() {
        let h = TriggerHarness(.controlSpace, .toggle)
        h.send(ctrlDown(10), space(.down, 10), space(.up, 10.008), ctrlUp(10.008))
        XCTAssertEqual(h.did, ["start"])
        h.send(ctrlDown(14), space(.down, 14), space(.up, 14.008), ctrlUp(14.008))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testAMomentaryChordLettingGoOfTheModifierFirstIsStillATap() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.002), ctrlUp(10.006), space(.up, 10.007, ctrl: false))
        XCTAssertEqual(h.did, ["start", "handsFree"])
    }

    func testAChordSentInTwoBluetoothReportsStillCountsAsOneKey() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.015), space(.up, 10.03), ctrlUp(10.045))
        XCTAssertEqual(h.did, ["start", "handsFree"])
    }

    func testAMomentaryChordThatComesBackOnReleaseActsLikeAHold() {
        // A keyboard that sends the chord once on press and once on release.
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10), space(.up, 10.005), ctrlUp(10.005))
        h.send(ctrlDown(12), space(.down, 12), space(.up, 12.005), ctrlUp(12.005))
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
    }

    // MARK: People pressing ⌃Space, unchanged

    func testAPersonsQuickTapOfTheChordStillWaitsForADoubleTap() {
        // ⌃ held first, Space tapped 120 ms later for 50 ms: not one key.
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.12), space(.up, 10.17))
        XCTAssertEqual(h.did, ["start"])
        XCTAssertEqual(h.timersArmed, 1)
        h.fireTimers()
        XCTAssertEqual(h.did, ["start", "cancel"])
    }

    func testAPersonsDoubleTapStillGoesHandsFree() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.12), space(.up, 10.2), space(.down, 10.4), space(.up, 10.48), ctrlUp(10.6))
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.fireTimers()
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.send(ctrlDown(14), space(.down, 14.1), space(.up, 14.2), ctrlUp(14.3))
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
    }

    func testAPersonsHoldOfTheChordFinishesOnRelease() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.15), space(.up, 12), ctrlUp(12.1))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    // MARK: Lost events

    func testALostKeyUpDoesNotLeaveTheHotkeyStuck() {
        // Before, the second press was taken as "already down" and did
        // nothing, and its key up only ended the first one.
        let h = TriggerHarness(.controlSpace, .hold)
        h.send(ctrlDown(10), space(.down, 10.1))   // key up never arrives
        h.send(space(.down, 15))
        XCTAssertEqual(h.did, ["start", "finish", "start"])
        h.send(space(.up, 17), ctrlUp(17))
        XCTAssertEqual(h.did, ["start", "finish", "start", "finish"])
        XCTAssertTrue(h.lines.contains { $0.contains("key up was missed") })
    }

    func testALostKeyUpInToggleStyleStillToggles() {
        let h = TriggerHarness(.controlSpace, .toggle)
        h.send(ctrlDown(10), space(.down, 10.1))
        h.send(space(.down, 15))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testTheKeyWithoutItsModifierIsTyping() {
        let h = TriggerHarness(.controlSpace)
        h.send(space(.down, 10, ctrl: false), space(.up, 10.1, ctrl: false))
        XCTAssertEqual(h.did, [])
    }

    func testAKeyThatArrivesBeforeItsModifierIsNotTheHotkey() {
        // Space with no ⌃ yet is typed; the press can't be taken back. A
        // keyboard doing this would show in the recorder as plain Space.
        let h = TriggerHarness(.controlSpace)
        h.send(space(.down, 10, ctrl: false), ctrlDown(10.001), space(.up, 10.01), ctrlUp(10.012))
        XCTAssertEqual(h.did, [])
        XCTAssertFalse(h.trigger.triggerDown)
    }

    // MARK: Pure rules

    func testOneKeyAndMomentaryThresholds() {
        XCTAssertTrue(HotkeyTrigger.cameAsOneKey(modifiersAt: 10, keyAt: 10))
        XCTAssertTrue(HotkeyTrigger.cameAsOneKey(modifiersAt: 10, keyAt: 10.024))
        XCTAssertFalse(HotkeyTrigger.cameAsOneKey(modifiersAt: 10, keyAt: 10.04))
        XCTAssertFalse(HotkeyTrigger.cameAsOneKey(modifiersAt: nil, keyAt: 10))
        XCTAssertFalse(HotkeyTrigger.cameAsOneKey(modifiersAt: 10.01, keyAt: 10))
        XCTAssertTrue(HotkeyTrigger.isMomentary(pressedAt: 10, releasedAt: 10))
        XCTAssertTrue(HotkeyTrigger.isMomentary(pressedAt: 10, releasedAt: 10.049))
        XCTAssertFalse(HotkeyTrigger.isMomentary(pressedAt: 10, releasedAt: 10.07))
    }
}

/// Lone modifier keys and Fn behave as they did before the chord handling.
final class HotkeyModifierTriggerTests: XCTestCase {
    private func ropt(_ down: Bool, _ t: TimeInterval) -> HotkeyEvent {
        HotkeyEvent(.flags, 61, down ? rightOptionFlags : [], at: t)
    }

    func testRightOptionHeldDictates() {
        let h = TriggerHarness(.rightOption)
        h.send(ropt(true, 10), ropt(false, 12))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testAMomentaryRightOptionIsStillAQuickTap() {
        // No chord here, so no toggling: the first half of a double-tap.
        let h = TriggerHarness(.rightOption)
        h.send(ropt(true, 10), ropt(false, 10.005))
        XCTAssertEqual(h.did, ["start"])
        h.fireTimers()
        XCTAssertEqual(h.did, ["start", "cancel"])
    }

    func testRightOptionDoubleTap() {
        let h = TriggerHarness(.rightOption)
        h.send(ropt(true, 10), ropt(false, 10.1), ropt(true, 10.3))
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.send(ropt(false, 10.4), ropt(true, 13), ropt(false, 13.1))
        XCTAssertEqual(h.did, ["start", "handsFree", "finish"])
    }

    func testRightOptionUsedAsAModifierCancels() {
        let h = TriggerHarness(.rightOption)
        h.send(ropt(true, 10), HotkeyEvent(.down, 8, rightOptionFlags, at: 10.2))
        XCTAssertEqual(h.did, ["start", "cancel"])
        h.send(ropt(false, 10.3))
        XCTAssertEqual(h.did, ["start", "cancel"])
    }

    func testFnHeldDictates() {
        let h = TriggerHarness(.fn)
        h.send(HotkeyEvent(.flags, 63, .function, at: 10), HotkeyEvent(.flags, 63, [], at: 11))
        XCTAssertEqual(h.did, ["start", "finish"])
        XCTAssertTrue(h.lines.contains { $0.hasPrefix("Fn key: tap saw flags change code 63, fn flag on") })
    }

    func testFnKeyDownStandsInUntilAFlagsChangeIsSeen() {
        let h = TriggerHarness(.fn)
        h.send(HotkeyEvent(.down, 179, .function, at: 10), HotkeyEvent(.up, 179, [], at: 11))
        XCTAssertEqual(h.did, ["start", "finish"])
    }

    func testARefusedStartIgnoresItsRelease() {
        let h = TriggerHarness(.rightOption)
        h.startAllowed = false
        h.send(ropt(true, 10), ropt(false, 11))
        XCTAssertEqual(h.did, ["refused"])
        XCTAssertTrue(h.lines.contains("Hotkey: press seen, dictation didn't start (paused)"))
    }

    func testEscCancels() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.1), space(.up, 10.15), space(.down, 10.3), space(.up, 10.35), ctrlUp(10.4))
        XCTAssertEqual(h.did, ["start", "handsFree"])
        h.send(HotkeyEvent(.down, 53, [], at: 12))
        XCTAssertEqual(h.did, ["start", "handsFree", "cancel"])
    }

    func testARecordingStartedElsewhereIsFinishedByAPress() {
        let h = TriggerHarness(.controlSpace)
        h.trigger.recordingStartedElsewhere()
        h.send(ctrlDown(10), space(.down, 10.1), space(.up, 10.6), ctrlUp(10.7))
        XCTAssertEqual(h.did, ["finish"])
    }
}
