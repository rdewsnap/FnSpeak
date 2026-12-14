// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// "No notes yet" fills the window only when there is truly nothing to
/// show: not while the engine starts, not when meetings can be searched,
/// and not over a meeting someone just opened.
final class NotesEmptyPageTests: XCTestCase {
    private func empty(loaded: Bool = true, notes: Int = 0, meetings: Bool = false,
                       selected: Bool = false, searching: Bool = false) -> Bool {
        NotesRootView.showsEmptyPage(loaded: loaded, noteCount: notes, hasMeetings: meetings,
                                     hasSelection: selected, isSearching: searching)
    }

    func testShownWhenThereIsNothingAtAll() {
        XCTAssertTrue(empty())
    }

    func testHiddenUntilTheNotesHaveBeenRead() {
        XCTAssertFalse(empty(loaded: false))
    }

    func testHiddenWhenThereAreNotesMeetingsASelectionOrASearch() {
        XCTAssertFalse(empty(notes: 1))
        XCTAssertFalse(empty(meetings: true))
        XCTAssertFalse(empty(selected: true))
        XCTAssertFalse(empty(searching: true))
    }

    func testTheRightPaneSaysNothingUntilTheNotesAreRead() {
        XCTAssertNil(NotesRootView.emptyDetail(loaded: false, searching: false, noteCount: 0))
        XCTAssertEqual(NotesRootView.emptyDetail(loaded: true, searching: false, noteCount: 0),
                       "No notes yet. Search finds what was said in your meetings.")
        XCTAssertEqual(NotesRootView.emptyDetail(loaded: true, searching: false, noteCount: 3), "Pick a note")
        XCTAssertEqual(NotesRootView.emptyDetail(loaded: false, searching: true, noteCount: 0), "Pick a result")
    }
}
