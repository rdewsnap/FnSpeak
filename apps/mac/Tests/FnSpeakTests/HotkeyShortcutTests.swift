// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Another key pressed while the dictation key is held: a shortcut
/// (Fn+arrow) right after the press, typing during a dictation later on.
final class HotkeyShortcutTests: XCTestCase {
    func testAKeyRightAfterThePressIsAShortcut() {
        XCTAssertTrue(HotkeyMonitor.isShortcut(keyAt: 10.2, pressedAt: 10.0))
        XCTAssertTrue(HotkeyMonitor.isShortcut(keyAt: 10.0, pressedAt: 10.0))
    }

    func testAKeyWellIntoADictationIsNot() {
        // Holding Fn, talking, then tapping space: the dictation carries on.
        XCTAssertFalse(HotkeyMonitor.isShortcut(keyAt: 11.5, pressedAt: 10.0))
        XCTAssertFalse(HotkeyMonitor.isShortcut(keyAt: 40.0, pressedAt: 10.0))
    }
}
