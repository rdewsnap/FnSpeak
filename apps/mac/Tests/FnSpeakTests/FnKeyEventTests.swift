// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// Reading Fn (the Globe key) from flagsChanged events, as different Macs
/// and macOS versions send them.
final class FnKeyEventTests: XCTestCase {
    func testTheClassicFnKeyCode() {
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 63, flags: .function, wasDown: false), .down)
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 63, flags: [], wasDown: true), .up)
    }

    func testTheGlobeKeyCode() {
        // Globe keyboards can report the key as 179 rather than 63.
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 179, flags: .function, wasDown: false), .down)
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 179, flags: [], wasDown: true), .up)
    }

    func testAnFnEventWithoutTheFnFlagIsNotGuessed() {
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 63, flags: [], wasDown: false), .unclear)
    }

    func testAnotherModifierWhileFnIsHeldSaysNothingAboutFn() {
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 56, flags: [.function, .shift], wasDown: true), .notFn)
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 56, flags: [.shift], wasDown: false), .notFn)
    }

    func testAnUnknownKeyCodeThatFlipsTheFnFlag() {
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 0, flags: .function, wasDown: false), .down)
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 0, flags: [], wasDown: true), .up)
        XCTAssertEqual(HotkeyMonitor.readFn(keyCode: 0, flags: .function, wasDown: true), .notFn)
    }

    func testTheGlobeKeyItselfIsNeverAShortcutOfFn() {
        // Some macOS versions send a key down for Globe right after the
        // flags change: that must not cancel the dictation as Fn+key.
        XCTAssertFalse(HotkeyMonitor.makesShortcut(keyCode: 179, hotkey: .fn))
        XCTAssertFalse(HotkeyMonitor.makesShortcut(keyCode: 63, hotkey: .fn))
        XCTAssertTrue(HotkeyMonitor.makesShortcut(keyCode: 123, hotkey: .fn))
        XCTAssertTrue(HotkeyMonitor.makesShortcut(keyCode: 123, hotkey: .rightOption))
    }
}
