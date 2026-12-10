// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// Saying so when Fn never arrives, macOS's own shortcuts on the hotkey's
/// keys, and the recorder explaining a chord sent by one key.
final class FnMissingTests: XCTestCase {
    // MARK: Fn never arrives

    func testFnEventsAndOtherKeyPresses() {
        XCTAssertTrue(FnKeyWatch.isFnEvent(HotkeyEvent(.flags, 63, .function, at: 1)))
        XCTAssertTrue(FnKeyWatch.isFnEvent(HotkeyEvent(.flags, 200, .function, at: 1)))
        XCTAssertTrue(FnKeyWatch.isFnEvent(HotkeyEvent(.down, 179, [], at: 1)))
        XCTAssertFalse(FnKeyWatch.isFnEvent(ctrlDown(1)))
        XCTAssertFalse(FnKeyWatch.isFnEvent(space(.down, 1)))

        // A Globe key that sends ⌃Space counts; a modifier on its own and a
        // ⌘ shortcut (⌘W, ⌘Tab) don't.
        XCTAssertTrue(FnKeyWatch.isOtherKeyPress(space(.down, 1)))
        XCTAssertTrue(FnKeyWatch.isOtherKeyPress(HotkeyEvent(.down, 48, [], at: 1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(ctrlDown(1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(HotkeyEvent(.down, 13, .command, at: 1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(HotkeyEvent(.down, 48, .command, at: 1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(space(.down, 1, repeat: true)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(space(.up, 1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(ctrlUp(1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(HotkeyEvent(.flags, 63, .function, at: 1)))
        XCTAssertFalse(FnKeyWatch.isOtherKeyPress(HotkeyEvent(.flags, 57, .capsLock, at: 1)))
    }

    func testWhenToSayFnHasntBeenSeen() {
        let opened = Date(timeIntervalSince1970: 1000)
        let key = opened.addingTimeInterval(5)
        func warn(fn: Bool = true, seen: Bool = false, keyAt: Date? = nil, fallback: TimeInterval? = nil, at: TimeInterval) -> Bool {
            FnKeyWatch.shouldWarn(hotkeyIsFn: fn, fnSeen: seen, firstKeyAt: keyAt, openedAt: opened,
                                  fallback: fallback, now: opened.addingTimeInterval(at))
        }
        XCTAssertFalse(warn(at: 60), "no key pressed, no fallback: nothing to go on")
        XCTAssertFalse(warn(keyAt: key, at: 7), "a key two seconds ago: give it time")
        XCTAssertTrue(warn(keyAt: key, at: 8))
        XCTAssertFalse(warn(seen: true, keyAt: key, at: 60), "Fn has arrived")
        XCTAssertFalse(warn(fn: false, keyAt: key, at: 60), "another hotkey")
        XCTAssertFalse(warn(fallback: 12, at: 11))
        XCTAssertTrue(warn(fallback: 12, at: 12), "the try-it box, where a press is expected")
    }

    func testThirdPartyKeyboardsOnly() {
        let other = AttachedKeyboard(name: "BT keyboard", maker: "Some Maker", transport: "Bluetooth Low Energy", vendor: 8738, product: 514)
        let appleUSB = AttachedKeyboard(name: "Magic Keyboard", maker: "Apple Inc.", transport: "USB", vendor: 1452, product: 666)
        let appleBT = AttachedKeyboard(name: "Magic Keyboard", maker: "?", transport: "Bluetooth", vendor: 76, product: 666)
        let internalKB = AttachedKeyboard(name: "Apple Internal Keyboard / Trackpad", maker: "Apple", transport: "FIFO", vendor: 0, product: 0)
        XCTAssertTrue(AttachedKeyboard.onlyThirdParty([other]))
        XCTAssertFalse(AttachedKeyboard.onlyThirdParty([other, appleUSB]))
        XCTAssertFalse(AttachedKeyboard.onlyThirdParty([other, appleBT]))
        XCTAssertFalse(AttachedKeyboard.onlyThirdParty([other, internalKB]))
        XCTAssertFalse(AttachedKeyboard.onlyThirdParty([]), "none found says nothing")
    }

    func testTheKeysOfferedInsteadOfFn() {
        XCTAssertEqual(FnFallback.suggestions(onlyThirdParty: true), [.rightOption, .rightCommand])
        XCTAssertEqual(FnFallback.suggestions(onlyThirdParty: false), [.rightCommand, .rightOption])
    }

    func testAFirstRunOnAnotherMakersKeyboardStartsOnRightOption() {
        XCTAssertEqual(FnFallback.firstRunPreset(stored: nil, onlyThirdParty: true, fnSeen: false), .rightOption)
        XCTAssertNil(FnFallback.firstRunPreset(stored: nil, onlyThirdParty: true, fnSeen: true), "its Fn works")
        XCTAssertNil(FnFallback.firstRunPreset(stored: nil, onlyThirdParty: false, fnSeen: false), "an Apple keyboard is attached")
        XCTAssertNil(FnFallback.firstRunPreset(stored: "fn", onlyThirdParty: true, fnSeen: false), "a key already chosen stays")
        XCTAssertEqual(FnFallback.cardOrder(onlyThirdParty: true).first, .rightOption)
        XCTAssertEqual(FnFallback.cardOrder(onlyThirdParty: false).first, .fn)
        XCTAssertEqual(Set(FnFallback.cardOrder(onlyThirdParty: true)), Set(FnFallback.cardOrder(onlyThirdParty: false)))
        XCTAssertEqual(FnFallback.missingText, "FnSpeak hasn't seen the Fn key. Some keyboards don't send it to the Mac. Pick another key.")
        XCTAssertFalse(FnFallback.missingText.contains("!"))
        XCTAssertFalse(FnFallback.thirdPartyText.contains("!"))
    }

    // MARK: macOS's shortcuts

    private func entry(_ enabled: Int, _ code: Int, _ mods: Int) -> [String: Any] {
        ["enabled": enabled, "value": ["parameters": [32, code, mods], "type": "standard"]]
    }

    func testWithNoSettingsMacOSDefaultsApply() {
        let entries = SymbolicHotkeys.entries(from: [:])
        guard case .on(let found) = SymbolicHotkeys.conflict(for: .controlSpace, in: entries) else { return XCTFail() }
        XCTAssertEqual(found.id, 60)
        XCTAssertTrue(found.isDefault)
        guard case .on(let spotlight) = SymbolicHotkeys.conflict(for: Hotkey(keyCode: 49, modifiers: .command), in: entries) else { return XCTFail() }
        XCTAssertEqual(spotlight.id, 64)
        XCTAssertEqual(SymbolicHotkeys.conflict(for: .rightOption, in: entries), .none)
        XCTAssertEqual(SymbolicHotkeys.conflict(for: Hotkey(keyCode: 49, modifiers: [.control, .shift]), in: entries), .none)
    }

    func testAShortcutSwitchedOffIsOff() {
        let entries = SymbolicHotkeys.entries(from: ["60": entry(0, 49, 262_144)])
        guard case .off(let found) = SymbolicHotkeys.conflict(for: .controlSpace, in: entries) else { return XCTFail() }
        XCTAssertEqual(found.id, 60)
        XCTAssertFalse(found.isDefault)
    }

    func testAnEntryWithOnlyEnabledTakesTheDefaultKeys() {
        let entries = SymbolicHotkeys.entries(from: ["60": ["enabled": false]])
        guard case .off = SymbolicHotkeys.conflict(for: .controlSpace, in: entries) else { return XCTFail() }
    }

    func testMovedShortcutsAndOtherIds() {
        // Input source switching moved to ⌃⌥Space, and an app shortcut on ⌃⇧Space.
        let entries = SymbolicHotkeys.entries(from: ["60": entry(1, 49, 786_432), "61": entry(0, 49, 786_432),
                                                     "190": entry(1, 49, 393_216), "33": entry(1, 65535, 0)])
        XCTAssertEqual(SymbolicHotkeys.conflict(for: .controlSpace, in: entries), .none)
        guard case .on(let moved) = SymbolicHotkeys.conflict(for: Hotkey(keyCode: 49, modifiers: [.control, .option]), in: entries)
        else { return XCTFail() }
        XCTAssertEqual(moved.id, 60, "the one that's on comes first")
        guard case .on(let other) = SymbolicHotkeys.conflict(for: Hotkey(keyCode: 49, modifiers: [.control, .shift]), in: entries)
        else { return XCTFail() }
        XCTAssertEqual(other.id, 190)
        XCTAssertEqual(other.name, "a macOS shortcut")
        XCTAssertFalse(entries.contains { $0.id == 33 }, "no key set")
    }

    func testAShortcutWithItsKeysTakenOffIsNotAssumedToBeTheDefault() {
        let entries = SymbolicHotkeys.entries(from: ["60": entry(1, 65535, 0)])
        XCTAssertEqual(SymbolicHotkeys.conflict(for: .controlSpace, in: entries), .none)
    }

    func testUnreadableSettings() {
        XCTAssertEqual(SymbolicHotkeys.conflict(for: .controlSpace, in: nil), .unknown)
        XCTAssertEqual(SymbolicHotkeys.describe(for: .controlSpace, in: nil), "couldn't read macOS's shortcuts")
    }

    func testDescriptionForTheLogAndReport() {
        let entries = SymbolicHotkeys.entries(from: ["60": entry(1, 49, 262_144)])
        XCTAssertEqual(SymbolicHotkeys.describe(for: .controlSpace, in: entries), "60 (select the previous input source) ⌃Space on")
        XCTAssertEqual(SymbolicHotkeys.describe(for: .rightOption, in: entries), "none")
        XCTAssertEqual(SymbolicHotkeys.describe(for: Hotkey(keyCode: 49, modifiers: .command), in: entries),
                       "64 (show Spotlight search) ⌘Space on (macOS default, not in the user's settings)")
    }

    func testTheChooserNamesTheConflict() {
        let found = SymbolicHotkeys.Entry(id: 60, keyCode: 49, modifiers: .control, enabled: true, isDefault: false)
        XCTAssertEqual(HotkeyChooser.conflictText(hotkey: .controlSpace, entry: found),
                       "macOS also uses ⌃Space to select the previous input source, and that shortcut is on, so a press can do both. Pick another key, or turn the shortcut off in Keyboard Settings → Keyboard Shortcuts.")
        let assumed = SymbolicHotkeys.Entry(id: 60, keyCode: 49, modifiers: .control, enabled: true, isDefault: true)
        XCTAssertEqual(HotkeyChooser.conflictText(hotkey: .controlSpace, entry: assumed),
                       "macOS uses ⌃Space to select the previous input source unless that shortcut has been turned off, so a press can do both. Pick another key, or turn the shortcut off in Keyboard Settings → Keyboard Shortcuts.")
    }

    // MARK: Recorder: a chord from one key

    func testAChordFromOneKeyIsRecordedAsItIsAndNoticed() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.flagsChanged(keyCode: 59, flags: leftControl, at: 100), .nothing)
        XCTAssertEqual(capture.keyDown(keyCode: 49, flags: leftControl, at: 100.001), .captured(.controlSpace))
        XCTAssertTrue(capture.lastCaptureCameAsOneKey)
    }

    func testAPersonPressingTheChordIsNotNoticed() {
        var capture = HotkeyCapture()
        _ = capture.flagsChanged(keyCode: 59, flags: leftControl, at: 100)
        XCTAssertEqual(capture.keyDown(keyCode: 49, flags: leftControl, at: 100.18), .captured(.controlSpace))
        XCTAssertFalse(capture.lastCaptureCameAsOneKey)
    }

    func testTheLastModifierDownIsWhatCounts() {
        // ⌃ held a while, then ⇧ and the key together: one key sent ⇧Key.
        var capture = HotkeyCapture()
        _ = capture.flagsChanged(keyCode: 59, flags: leftControl, at: 100)
        let both = NSEvent.ModifierFlags(rawValue: leftControl.rawValue | NSEvent.ModifierFlags.shift.rawValue | 0x2)
        _ = capture.flagsChanged(keyCode: 56, flags: both, at: 101)
        XCTAssertEqual(capture.keyDown(keyCode: 49, flags: both, at: 101.002), .captured(Hotkey(keyCode: 49, modifiers: [.control, .shift])))
        XCTAssertTrue(capture.lastCaptureCameAsOneKey)
    }

    func testWithoutTimesNothingIsNoticed() {
        var capture = HotkeyCapture()
        _ = capture.flagsChanged(keyCode: 59, flags: leftControl)
        XCTAssertEqual(capture.keyDown(keyCode: 49, flags: leftControl), .captured(.controlSpace))
        XCTAssertFalse(capture.lastCaptureCameAsOneKey)
    }

    func testAFunctionKeyAloneIsNeverAChord() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.keyDown(keyCode: 105, flags: [], at: 100), .captured(Hotkey(keyCode: 105, modifiers: [])))
        XCTAssertFalse(capture.lastCaptureCameAsOneKey)
    }

    func testTheChordNoticeWording() {
        let on = SymbolicHotkeys.Entry(id: 60, keyCode: 49, modifiers: .control, enabled: true, isDefault: false)
        let off = SymbolicHotkeys.Entry(id: 60, keyCode: 49, modifiers: .control, enabled: false, isDefault: false)
        XCTAssertEqual(HotkeyCapture.chordNotice(.controlSpace, momentary: false, conflict: .unknown),
                       "Your keyboard sends ⌃Space (Control-Space) for that key. It will work as the hotkey, but macOS may also use ⌃Space to switch input sources.")
        XCTAssertEqual(HotkeyCapture.chordNotice(.controlSpace, momentary: false, conflict: .on(on)),
                       "Your keyboard sends ⌃Space (Control-Space) for that key. It will work as the hotkey, but macOS uses ⌃Space too.")
        XCTAssertEqual(HotkeyCapture.chordNotice(.controlSpace, momentary: false, conflict: .on(SymbolicHotkeys.defaults[0])),
                       "Your keyboard sends ⌃Space (Control-Space) for that key. It will work as the hotkey, but macOS may also use ⌃Space.")
        XCTAssertEqual(HotkeyCapture.chordNotice(.controlSpace, momentary: false, conflict: .off(off)),
                       "Your keyboard sends ⌃Space (Control-Space) for that key. It will work as the hotkey.")
        XCTAssertEqual(HotkeyCapture.chordNotice(.controlSpace, momentary: true, conflict: .none),
                       "Your keyboard sends ⌃Space (Control-Space) for that key. It will work as the hotkey. The keyboard lets go of it straight away, so press it once to start and again to stop. To hold a key while you talk, pick Right Option.")
        XCTAssertEqual(HotkeyCapture.chordNotice(Hotkey(keyCode: 49, modifiers: [.control, .shift]), momentary: false, conflict: .unknown),
                       "Your keyboard sends ⌃⇧Space (Control-Shift-Space) for that key. It will work as the hotkey.")
    }
}
