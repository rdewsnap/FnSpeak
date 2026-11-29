// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Automatic lists are on until turned off, and the choice is kept.
final class AutomaticListsTests: XCTestCase {
    private var defaults: UserDefaults!
    private let suite = "AutomaticListsTests"

    override func setUp() {
        defaults = UserDefaults(suiteName: suite)
        defaults.removePersistentDomain(forName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
    }

    func testOnByDefault() {
        XCTAssertTrue(AutomaticLists.isEnabled(in: defaults))
    }

    func testTurningOffIsKept() {
        defaults.set(false, forKey: AutomaticLists.key)
        XCTAssertFalse(AutomaticLists.isEnabled(in: defaults))
    }

    func testDictatedChecklistStaysAMarkdownTask() {
        let body = "Grocery list:\n- [ ] Apples\n- [ ] Oranges\n- [x] Chicken"
        XCTAssertEqual(NoteText.normalizeTasks(body), body)
    }
}
