// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// What the hotkey writes to the log: its own key and modifiers, and what
/// it decided, never any other key.
final class HotkeyDiagnosticsTests: XCTestCase {
    private func eventLines(_ h: TriggerHarness) -> [String] { h.lines.filter { $0.hasPrefix("Hotkey key:") } }

    func testAChordPressLogsEachEventAndEachDecision() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10.004), space(.up, 12.004), ctrlUp(12.01))
        let events = eventLines(h)
        XCTAssertEqual(events.count, 4)
        XCTAssertEqual(events[0], "Hotkey key: tap saw flags change code 59, flags 0x40001 (control), repeat no, first this run")
        XCTAssertEqual(events[1], "Hotkey key: tap saw key down code 49, flags 0x40001 (control), repeat no, 4 ms since the last")
        XCTAssertEqual(events[2], "Hotkey key: tap saw key up code 49, flags 0x40001 (control), repeat no, 2000 ms since the last")
        XCTAssertEqual(events[3], "Hotkey key: tap saw flags change code 59, flags 0x0 (none), repeat no, 6 ms since the last")
        XCTAssertTrue(h.lines.contains("Hotkey: the chord came from one key (key 4 ms after its modifiers)"))
        XCTAssertTrue(h.lines.contains("Hotkey: press accepted, starting (hold, or double-tap for hands-free)"))
        XCTAssertTrue(h.lines.contains("Hotkey: release after 2000 ms, finishing"))
    }

    func testAMomentaryChordSaysWhatWasMadeOfIt() {
        let h = TriggerHarness(.controlSpace)
        h.send(ctrlDown(10), space(.down, 10), space(.up, 10.008), ctrlUp(10.008))
        XCTAssertTrue(h.lines.contains { $0.contains("released after 8 ms by the keyboard itself") })
    }

    func testAQuickTapAndTheDoubleTapWaitAreLogged() {
        let h = TriggerHarness(.rightOption)
        h.send(HotkeyEvent(.flags, 61, rightOptionFlags, at: 10), HotkeyEvent(.flags, 61, [], at: 10.1))
        h.fireTimers()
        XCTAssertTrue(h.lines.contains("Hotkey: release after 100 ms, a quick tap: waiting 350 ms for a second tap"))
        XCTAssertTrue(h.lines.contains("Hotkey: no second tap, cancelled"))
    }

    func testOtherKeysAreNeverLogged() {
        let h = TriggerHarness(.controlSpace)
        // Typing: letters, Space on its own, ⌃A in a terminal.
        h.send(HotkeyEvent(.down, 0, [], at: 1), HotkeyEvent(.up, 0, [], at: 1.1))
        h.send(space(.down, 2, ctrl: false), space(.up, 2.1, ctrl: false))
        h.send(ctrlDown(5), HotkeyEvent(.down, 0, leftControl, at: 5.2), HotkeyEvent(.up, 0, leftControl, at: 5.3), ctrlUp(5.4))
        h.send(HotkeyEvent(.flags, 56, NSEvent.ModifierFlags(rawValue: NSEvent.ModifierFlags.shift.rawValue | 0x2), at: 6))
        let events = eventLines(h)
        XCTAssertEqual(events.count, 2, "only ⌃ going down and up")
        XCTAssertTrue(events.allSatisfy { $0.contains("code 59") })
        XCTAssertFalse(h.lines.contains { $0.contains("code 0") || $0.contains("code 56") })
    }

    func testTheKeyWithoutItsModifiersIsLoggedOnlyWhenPartOfAPress() {
        let hotkey = Hotkey.controlSpace
        XCTAssertFalse(HotkeyTrigger.isLoggable(space(.down, 10, ctrl: false), hotkey: hotkey, triggerDown: false, lastModifierAt: nil))
        XCTAssertFalse(HotkeyTrigger.isLoggable(space(.down, 10, ctrl: false), hotkey: hotkey, triggerDown: false, lastModifierAt: 9))
        XCTAssertTrue(HotkeyTrigger.isLoggable(space(.down, 10, ctrl: false), hotkey: hotkey, triggerDown: false, lastModifierAt: 9.99))
        XCTAssertTrue(HotkeyTrigger.isLoggable(space(.up, 10, ctrl: false), hotkey: hotkey, triggerDown: true, lastModifierAt: nil))
        XCTAssertTrue(HotkeyTrigger.isLoggable(space(.down, 10), hotkey: hotkey, triggerDown: false, lastModifierAt: nil))
    }

    func testRightOptionLogsOnlyItsOwnKey() {
        let h = TriggerHarness(.rightOption)
        h.send(HotkeyEvent(.flags, 61, rightOptionFlags, at: 10), HotkeyEvent(.down, 8, rightOptionFlags, at: 10.2),
               HotkeyEvent(.flags, 61, [], at: 10.3))
        let events = eventLines(h)
        XCTAssertEqual(events.count, 2)
        XCTAssertFalse(h.lines.contains { $0.contains("code 8") })
        XCTAssertTrue(h.lines.contains("Hotkey: another key went down 200 ms into the press: used as a modifier, cancelled"))
    }

    func testFnKeepsItsOwnLinesAndAddsDecisions() {
        let h = TriggerHarness(.fn)
        h.send(HotkeyEvent(.flags, 63, .function, at: 10), HotkeyEvent(.flags, 63, [], at: 11))
        XCTAssertTrue(eventLines(h).isEmpty)
        XCTAssertEqual(h.lines.filter { $0.hasPrefix("Fn key:") }.count, 2)
        XCTAssertTrue(h.lines.contains("Hotkey: release after 1000 ms, finishing"))
    }

    func testEventLinesStopAfterSixtyThenCount() {
        let h = TriggerHarness(.controlSpace)
        for i in 0..<300 { h.send(ctrlDown(Double(i)), ctrlUp(Double(i) + 0.1)) }
        let events = eventLines(h)
        XCTAssertEqual(events.filter { $0.contains("saw") }.count, 60)
        XCTAssertTrue(events[59].hasSuffix("(no more of these this run, a count every 200)"))
        XCTAssertEqual(events.filter { $0 == "Hotkey key: 200 more hotkey key events not logged" }.count, 2)
    }

    func testDecisionLinesAreCappedToo() {
        let h = TriggerHarness(.controlSpace, .toggle)
        for i in 0..<200 { h.send(space(.down, Double(i)), space(.up, Double(i) + 0.2)) }
        let decisions = h.lines.filter { $0.hasPrefix("Hotkey: ") }
        XCTAssertEqual(decisions.filter { !$0.contains("more decisions not logged") }.count, 60)
        XCTAssertEqual(decisions.filter { $0 == "Hotkey: 100 more decisions not logged" }.count, 3)
    }

    func testLogBudget() {
        var budget = LogBudget(first: 2, summaryEvery: 3)
        let verdicts = (0..<8).map { _ in budget.take() }
        XCTAssertEqual(verdicts, [.write, .write, .skip, .skip, .summary(3), .skip, .skip, .summary(3)])
    }

    func testTheEventDescriptionIsNumbersAndModifierNames() {
        let e = HotkeyEvent(.down, 49, [leftControl, .option, .capsLock], at: 1, isRepeat: true, fromTap: false)
        XCTAssertEqual(HotkeyTrigger.describe(e), "monitor saw key down code 49, flags 0xd0001 (control option caps lock), repeat yes")
    }

    // MARK: Surroundings

    func testSurroundingsAreLoggedOnceAndOnChange() {
        var log = HotkeyEnvironmentLog()
        XCTAssertEqual(log.update(secureInput: "off", frontmost: nil, shortcut: "none", hotkeyName: "⌃Space", bound: "b"),
                       ["Hotkey bound: b", "Hotkey: secure input is off", "Hotkey: ⌃Space; macOS shortcuts on the same keys: none"])
        XCTAssertEqual(log.update(secureInput: "off", frontmost: nil, shortcut: "none", hotkeyName: "⌃Space", bound: "b"), [])
        XCTAssertEqual(log.update(secureInput: "off", frontmost: "com.apple.TextEdit", shortcut: "none", hotkeyName: "⌃Space", bound: "b"),
                       ["Hotkey: frontmost app at the press: com.apple.TextEdit"])
        XCTAssertEqual(log.update(secureInput: "off", frontmost: "com.apple.TextEdit", shortcut: "none", hotkeyName: "⌃Space", bound: "b"), [])
        XCTAssertEqual(log.update(secureInput: "on, held by com.example.Passwords", frontmost: nil, shortcut: "none", hotkeyName: "⌃Space", bound: "b"),
                       ["Hotkey: secure input is on, held by com.example.Passwords (keys other than modifiers can't reach FnSpeak while it is)"])
    }

    func testTheBoundHotkeyIsLoggedAtStartAndOnEveryChange() {
        var log = HotkeyEnvironmentLog()
        let fn = HotkeyEnvironmentLog.bound(preset: "fn", hotkey: .fn, style: "both")
        let ropt = HotkeyEnvironmentLog.bound(preset: "rightOption", hotkey: .rightOption, style: "both")
        XCTAssertEqual(fn, "preset fn, Fn, key code 63, modifiers 0x0 (none), behaviour both")
        XCTAssertEqual(HotkeyEnvironmentLog.bound(preset: "custom", hotkey: .controlSpace, style: "hold"),
                       "preset custom, ⌃Space, key code 49, modifiers 0x40000 (control), behaviour hold")
        XCTAssertTrue(log.update(secureInput: "off", frontmost: nil, shortcut: "none", hotkeyName: "Fn", bound: fn).contains("Hotkey bound: \(fn)"))
        XCTAssertEqual(log.update(secureInput: "off", frontmost: nil, shortcut: "none", hotkeyName: "Fn", bound: fn), [])
        // Fn to Right Option: the shortcut line doesn't change, the bound line must.
        XCTAssertEqual(log.update(secureInput: "off", frontmost: nil, shortcut: "none", hotkeyName: "Right ⌥", bound: ropt),
                       ["Hotkey bound: \(ropt)"])
    }

    func testEventsAndPressesTellTheMonitorToLookAround() {
        let h = TriggerHarness(.controlSpace)
        var calls: [Bool] = []
        h.trigger.onHotkeyEvent = { calls.append($0) }
        h.send(ctrlDown(10), space(.down, 10.2))
        XCTAssertTrue(calls.contains(true), "a press")
        XCTAssertTrue(calls.contains(false), "a modifier on its own, which is all secure input lets through")
    }
}
