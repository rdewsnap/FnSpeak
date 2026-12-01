// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// Recording Fn (the Globe key) as the hotkey on a Mac that reports it
/// under a key code other than 63, and that hotkey then acting as Fn.
final class FnKeyRecordingTests: XCTestCase {
    /// Press and release a key that only sends flagsChanged events.
    private func tap(_ code: UInt16, down: NSEvent.ModifierFlags, up: NSEvent.ModifierFlags = [],
                     into capture: inout HotkeyCapture) -> HotkeyCapture.Outcome {
        XCTAssertEqual(capture.flagsChanged(keyCode: code, flags: down), HotkeyCapture.Outcome.nothing)
        return capture.flagsChanged(keyCode: code, flags: up)
    }

    // MARK: Recorder

    func testTheClassicFnKeyRecordsAsFn() {
        var capture = HotkeyCapture()
        XCTAssertEqual(tap(63, down: .function, into: &capture), .captured(.fn))
    }

    func testAnFnKeyUnderAnUnknownCodeRecordsAsFn() {
        for code: UInt16 in [179, 200] {
            var capture = HotkeyCapture()
            guard case .captured(let hotkey) = tap(code, down: .function, into: &capture) else {
                return XCTFail("code \(code) recorded nothing")
            }
            XCTAssertTrue(hotkey.isFn)
            XCTAssertEqual(hotkey.keyCode, code, "remembers the code this Mac sent")
            XCTAssertTrue(hotkey.isModifierOnly)
            XCTAssertEqual(hotkey.modifierFlag, .function)
            XCTAssertEqual(hotkey.displayName, "Fn")
        }
    }

    func testTheGlobeKeysOwnKeyDownDoesNotSpoilTheRecording() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.flagsChanged(keyCode: 200, flags: .function), .nothing)
        XCTAssertEqual(capture.keyDown(keyCode: 200, flags: .function), .nothing)
        XCTAssertEqual(capture.keyDown(keyCode: 179, flags: .function), .nothing)
        XCTAssertEqual(capture.flagsChanged(keyCode: 200, flags: []), .captured(.fnKey(code: 200)))
    }

    func testTheGlobeKeyDownBeforeItsFlagsChangeShowsNoError() {
        var capture = HotkeyCapture()
        XCTAssertEqual(capture.keyDown(keyCode: 179, flags: .function), .nothing)
        XCTAssertEqual(tap(63, down: .function, into: &capture), .captured(.fn))
    }

    func testAnFnRecordedUnderAnOrdinaryKeysCodeLeavesThatKeyAlone() {
        // A remapper can send Fn's flags change as code 0, which is also A.
        let fn = Hotkey.fnKey(code: 0)
        XCTAssertTrue(fn.isFn)
        XCTAssertFalse(HotkeyMonitor.isFnKeyCode(0, hotkey: fn))
        XCTAssertTrue(HotkeyMonitor.makesShortcut(keyCode: 0, hotkey: fn))

        var capture = HotkeyCapture()
        XCTAssertEqual(capture.flagsChanged(keyCode: 0, flags: .function), .nothing)
        guard case .problem = capture.keyDown(keyCode: 0, flags: .function) else { return XCTFail("A while Fn is held is another key") }
        XCTAssertEqual(capture.flagsChanged(keyCode: 0, flags: []), .nothing)
    }

    func testCapsLockWhileAModifierIsHeldDoesNotLoseIt() {
        var capture = HotkeyCapture()
        let rightOptionDown = NSEvent.ModifierFlags(rawValue: NSEvent.ModifierFlags.option.rawValue | 0x40)
        XCTAssertEqual(capture.flagsChanged(keyCode: 61, flags: rightOptionDown), .nothing)
        XCTAssertEqual(capture.flagsChanged(keyCode: 57, flags: rightOptionDown.union(.capsLock)), .nothing)
        XCTAssertEqual(capture.flagsChanged(keyCode: 61, flags: .capsLock), .captured(.rightOption))
    }

    func testFnWithAnotherModifierHeldRecordsNothing() {
        var capture = HotkeyCapture()
        XCTAssertEqual(tap(200, down: [.function, .command], up: [.command], into: &capture), .nothing)
    }

    func testAnUnknownCodeThatLeavesTheFnFlagAloneRecordsNothing() {
        // Caps Lock (57) isn't in the modifier table and never sets the Fn flag.
        var capture = HotkeyCapture()
        XCTAssertEqual(tap(57, down: .capsLock, up: [], into: &capture), .nothing)
        XCTAssertEqual(capture.flagsChanged(keyCode: 57, flags: .capsLock), .nothing)
    }

    func testOtherKeysRecordAsBefore() {
        var capture = HotkeyCapture()
        let rightOptionDown = NSEvent.ModifierFlags(rawValue: NSEvent.ModifierFlags.option.rawValue | 0x40)
        XCTAssertEqual(tap(61, down: rightOptionDown, into: &capture), .captured(.rightOption))

        capture = HotkeyCapture()
        XCTAssertEqual(capture.keyDown(keyCode: 49, flags: .control), .captured(.controlSpace))

        capture = HotkeyCapture()
        XCTAssertEqual(capture.keyDown(keyCode: 53, flags: []), .stop)

        capture = HotkeyCapture()
        guard case .problem = capture.keyDown(keyCode: 0, flags: []) else { return XCTFail("A alone is not a hotkey") }

        capture = HotkeyCapture()
        XCTAssertEqual(capture.flagsChanged(keyCode: 61, flags: rightOptionDown), .nothing)
        XCTAssertEqual(capture.keyDown(keyCode: 0, flags: .option), .captured(Hotkey(keyCode: 0, modifiers: .option)))
    }

    // MARK: The hotkey it makes

    func testAnFnHotkeyUnderAnyCodeReadsItsStateFromTheFnFlag() {
        let fn = Hotkey.fnKey(code: 200)
        XCTAssertTrue(fn.isDown(in: .function))
        XCTAssertFalse(fn.isDown(in: []))
        XCTAssertFalse(fn.isDown(in: .option))
        XCTAssertTrue(Hotkey.fn.isFn)
        XCTAssertFalse(Hotkey.rightOption.isFn)
        XCTAssertFalse(Hotkey.controlSpace.isFn)
        XCTAssertFalse(Hotkey(keyCode: 63, modifiers: .control).isFn)
    }

    func testTheListenerTreatsTheRecordedCodeAsTheGlobeKey() {
        let fn = Hotkey.fnKey(code: 200)
        XCTAssertTrue(HotkeyMonitor.isFnKeyCode(200, hotkey: fn))
        XCTAssertTrue(HotkeyMonitor.isFnKeyCode(63, hotkey: fn))
        XCTAssertTrue(HotkeyMonitor.isFnKeyCode(179, hotkey: fn))
        XCTAssertFalse(HotkeyMonitor.isFnKeyCode(200, hotkey: .rightOption))
        XCTAssertFalse(HotkeyMonitor.makesShortcut(keyCode: 200, hotkey: fn))
        XCTAssertTrue(HotkeyMonitor.makesShortcut(keyCode: 123, hotkey: fn))
        XCTAssertTrue(HotkeyMonitor.makesShortcut(keyCode: 200, hotkey: .rightOption))
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 200, flags: .function, wasDown: false), .down)
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 200, flags: [], wasDown: true), .up)
    }

    func testTheNotesShortcutConflictsWithAnyFn() {
        let legacyFn = Hotkey(keyCode: 63, modifiers: [])
        XCTAssertTrue(NotesController.conflict(legacyFn, dictation: .fnKey(code: 200)))
        XCTAssertFalse(NotesController.conflict(Hotkey(keyCode: 49, modifiers: .option), dictation: .fnKey(code: 200)))
        XCTAssertTrue(NotesController.conflict(.controlSpace, dictation: .controlSpace))
    }

    func testKeepFnHoldsForAnFnUnderAnyCode() {
        XCTAssertTrue(FnKeySetting.shouldHold(keepFnKey: true, hotkey: .fnKey(code: 200), paused: false))
        XCTAssertTrue(FnKeySetting.shouldHold(keepFnKey: true, hotkey: .fn, paused: false))
        XCTAssertFalse(FnKeySetting.shouldHold(keepFnKey: true, hotkey: .fnKey(code: 200), paused: true))
        XCTAssertFalse(FnKeySetting.shouldHold(keepFnKey: false, hotkey: .fnKey(code: 200), paused: false))
        XCTAssertFalse(FnKeySetting.shouldHold(keepFnKey: true, hotkey: .rightOption, paused: false))
    }

    // MARK: Preferences

    func testTheFnPresetCarriesTheRecordedCode() {
        let custom = Hotkey(keyCode: 0, modifiers: .option)
        let fn = Preferences.dictationHotkey(preset: "fn", fnKeyCode: 200, custom: custom)
        XCTAssertTrue(fn.isFn)
        XCTAssertEqual(fn.keyCode, 200)
        XCTAssertEqual(Preferences.dictationHotkey(preset: "fn", fnKeyCode: 63, custom: custom), .fn)
        XCTAssertEqual(Preferences.dictationHotkey(preset: "rightOption", fnKeyCode: 200, custom: custom), .rightOption)
        XCTAssertEqual(Preferences.dictationHotkey(preset: "rightCommand", fnKeyCode: 200, custom: custom), .rightCommand)
        XCTAssertEqual(Preferences.dictationHotkey(preset: "controlSpace", fnKeyCode: 200, custom: custom), .controlSpace)
        XCTAssertEqual(Preferences.dictationHotkey(preset: "custom", fnKeyCode: 200, custom: custom), custom)
        // An Fn recorded as a custom key by an earlier version still counts.
        XCTAssertTrue(Preferences.dictationHotkey(preset: "custom", fnKeyCode: 63, custom: Hotkey(keyCode: 63, modifiers: [])).isFn)
    }

    func testARecordedFnSurvivesBeingSavedAndLoaded() {
        let prefs = Preferences.shared
        let preset = prefs.hotkeyPreset, custom = prefs.customHotkey
        let fnCode = UserDefaults.standard.object(forKey: "fnKeyCode")
        defer {
            prefs.hotkeyPreset = preset
            prefs.customHotkey = custom
            UserDefaults.standard.set(fnCode, forKey: "fnKeyCode")
        }

        prefs.useRecordedHotkey(.fnKey(code: 200))
        XCTAssertEqual(prefs.hotkeyPreset, HotkeyPreset.fn.rawValue, "shows as the Fn preset")
        XCTAssertEqual(prefs.hotkey, .fnKey(code: 200))

        // What a relaunch reads back from disk.
        let defaults = UserDefaults.standard
        let reloaded = Preferences.dictationHotkey(
            preset: defaults.string(forKey: "hotkeyPreset") ?? "",
            fnKeyCode: defaults.integer(forKey: "fnKeyCode"),
            custom: prefs.customHotkey)
        XCTAssertTrue(reloaded.isFn)
        XCTAssertEqual(reloaded.keyCode, 200)

        let combo = Hotkey(keyCode: 7, modifiers: [.control, .option])
        prefs.useRecordedHotkey(combo)
        XCTAssertEqual(prefs.hotkeyPreset, HotkeyPreset.custom.rawValue)
        XCTAssertEqual(prefs.hotkey, combo)
    }
}
