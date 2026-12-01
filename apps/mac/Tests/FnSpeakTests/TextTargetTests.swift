// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Where a finished dictation goes: into a text box, onto the card, or
/// pasted blind with a way back.
final class TextTargetTests: XCTestCase {
    private let finder = "com.apple.finder"
    private let settings = "com.apple.systempreferences"
    private let electron = "md.obsidian"

    // MARK: - What has focus

    func testATextRoleIsAField() {
        for role in ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField", "AXSecureTextField"] {
            XCTAssertEqual(TextInserter.classify(role: role, editableText: false, appId: electron), .field, role)
        }
    }

    func testAnyRoleWithEditableTextIsAField() {
        XCTAssertEqual(TextInserter.classify(role: "AXGroup", editableText: true, appId: electron), .field)
        XCTAssertEqual(TextInserter.classify(role: "AXWebArea", editableText: true, appId: finder), .field)
    }

    func testAPlainControlIsNothing() {
        for role in ["AXButton", "AXOutline", "AXList", "AXImage", "AXTable"] {
            XCTAssertEqual(TextInserter.classify(role: role, editableText: false, appId: electron), .nothing, role)
        }
    }

    /// Electron and browsers say little until asked, so a window or group
    /// may still be an editor there.
    func testAVagueRoleInAnAppThatSaysLittleIsUnknown() {
        for role in ["AXWindow", "AXGroup", "AXScrollArea", "AXWebArea", "AXApplication", "AXUnknown"] {
            XCTAssertEqual(TextInserter.classify(role: role, editableText: false, appId: electron), .unknown, role)
        }
        XCTAssertEqual(TextInserter.classify(role: "AXGroup", editableText: false, appId: nil), .unknown)
    }

    /// Finder's desktop is a scroll area holding a group, both called
    /// "desktop". Nothing there takes text.
    func testTheDesktopIsNothing() {
        XCTAssertEqual(TextInserter.classify(role: "AXScrollArea", editableText: false, appId: finder), .nothing)
        XCTAssertEqual(TextInserter.classify(role: "AXGroup", editableText: false, appId: finder), .nothing)
    }

    func testAVagueRoleInSystemSettingsIsNothing() {
        XCTAssertEqual(TextInserter.classify(role: "AXGroup", editableText: false, appId: settings), .nothing)
        XCTAssertEqual(TextInserter.classify(role: "AXWindow", editableText: false, appId: settings), .nothing)
    }

    /// Finder with no window left, say: nothing has focus at all.
    func testNoFocusInAnAppThatDescribesItselfIsNothing() {
        XCTAssertEqual(TextInserter.classify(role: nil, editableText: false, appId: finder), .nothing)
    }

    /// Nothing reports focus at all: ⌘V has nowhere known to go, in any app.
    /// Electron apps report no focus with the cursor in a text box, so the
    /// text is still pasted there (with Copy offered), never held back.
    func testNoFocusElsewhereIsUnknownAndStillPasted() {
        XCTAssertEqual(TextInserter.classify(role: nil, editableText: false, appId: electron), .unknown)
        XCTAssertEqual(TextInserter.classify(role: nil, editableText: false, appId: nil), .unknown)
        XCTAssertEqual(TextInserter.delivery(started: .unknown, now: .unknown, sameApp: true), .pasteOfferingCopy)
    }

    func testFinderStillTakesTextInItsFields() {
        // Renaming a file, or the search box.
        XCTAssertEqual(TextInserter.classify(role: "AXTextField", editableText: true, appId: finder), .field)
    }

    // MARK: - Where the text goes

    func testAFieldIsPastedInto() {
        XCTAssertEqual(TextInserter.delivery(started: .field, now: .field, sameApp: true), .paste)
        XCTAssertEqual(TextInserter.delivery(started: .nothing, now: .field, sameApp: false), .paste)
    }

    func testNothingShowsTheCard() {
        XCTAssertEqual(TextInserter.delivery(started: .field, now: .nothing, sameApp: true), .card)
        XCTAssertEqual(TextInserter.delivery(started: .unknown, now: .nothing, sameApp: false), .card)
    }

    /// Began in a text box, then clicked out to the same app's page.
    func testLeavingTheFieldInTheSameAppShowsTheCard() {
        XCTAssertEqual(TextInserter.delivery(started: .field, now: .unknown, sameApp: true), .card)
    }

    /// Focus couldn't be read (no Accessibility, the query failed, nothing
    /// focused): never claim a paste, show the card with the text copied.
    func testUnreadableFocusShowsTheCard() {
        XCTAssertEqual(TextInserter.delivery(started: .unknown, now: .unreadable, sameApp: true), .card)
        XCTAssertEqual(TextInserter.delivery(started: .field, now: .unreadable, sameApp: false), .card)
        XCTAssertEqual(TextInserter.delivery(started: .unreadable, now: .unreadable, sameApp: true), .card)
    }

    func testWithoutAccessibilityFocusIsUnreadable() {
        XCTAssertEqual(TextInserter.target(trusted: false), .unreadable)
    }

    /// A vague element in an app that says little (an Electron editor):
    /// paste, and keep a copy one click away.
    func testUnknownPastesAndOffersACopy() {
        XCTAssertEqual(TextInserter.delivery(started: .unknown, now: .unknown, sameApp: true), .pasteOfferingCopy)
        XCTAssertEqual(TextInserter.delivery(started: .field, now: .unknown, sameApp: false), .pasteOfferingCopy)
        XCTAssertEqual(TextInserter.delivery(started: .nothing, now: .unknown, sameApp: true), .pasteOfferingCopy)
    }

    /// A paste made without knowing there was a text box is judged by what
    /// has focus a moment later.
    func testABlindPasteIsJudgedByWhatHasFocusAfter() {
        // A chat app moved focus to its box: it went in.
        XCTAssertEqual(TextInserter.blindPaste(after: .field, answered: true), .landed)
        // A web page with nothing selected still has nothing selected.
        XCTAssertEqual(TextInserter.blindPaste(after: .unknown, answered: true), .nowhere)
        XCTAssertEqual(TextInserter.blindPaste(after: .nothing, answered: true), .nowhere)
        // A busy app that doesn't answer: no telling.
        XCTAssertEqual(TextInserter.blindPaste(after: .unknown, answered: false), .cantTell)
    }
}
