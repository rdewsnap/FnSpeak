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

    // MARK: - Electron and Chromium apps

    private let electronFrameworks = ["Electron Framework.framework", "Squirrel.framework", "Mantle.framework"]

    func testElectronAndChromiumEmbeddedAreSpottedByTheirFramework() {
        XCTAssertTrue(ElectronAccessibility.hasMarker(frameworks: electronFrameworks))
        XCTAssertTrue(ElectronAccessibility.hasMarker(frameworks: ["Chromium Embedded Framework.framework"]))
        XCTAssertFalse(ElectronAccessibility.hasMarker(frameworks: ["Sparkle.framework"]))
        XCTAssertFalse(ElectronAccessibility.hasMarker(frameworks: []))
    }

    func testAFailedSwitchOnIsTriedAgainAndASuccessIsNot() {
        let pid: pid_t = 987_654
        ElectronAccessibility.forget(pid: pid)
        XCTAssertTrue(ElectronAccessibility.claim(pid: pid))
        XCTAssertFalse(ElectronAccessibility.settle(pid: pid, code: .cannotComplete))
        XCTAssertFalse(ElectronAccessibility.hasTried(pid: pid), "released for the next activation")
        XCTAssertTrue(ElectronAccessibility.claim(pid: pid))
        XCTAssertTrue(ElectronAccessibility.settle(pid: pid, code: .success))
        XCTAssertTrue(ElectronAccessibility.hasTried(pid: pid))
        XCTAssertFalse(ElectronAccessibility.claim(pid: pid))
        ElectronAccessibility.forget(pid: pid)
    }

    /// An app that always refuses isn't asked on every focus read.
    func testAnAppThatKeepsRefusingIsLeftAloneAfterThreeTries() {
        let pid: pid_t = 987_655
        ElectronAccessibility.forget(pid: pid)
        for attempt in 1...ElectronAccessibility.maxTries {
            XCTAssertTrue(ElectronAccessibility.claim(pid: pid), "try \(attempt)")
            ElectronAccessibility.settle(pid: pid, code: .attributeUnsupported)
        }
        XCTAssertEqual(ElectronAccessibility.maxTries, 3)
        XCTAssertTrue(ElectronAccessibility.hasTried(pid: pid))
        XCTAssertFalse(ElectronAccessibility.claim(pid: pid))
        // A new process with the same id starts again.
        ElectronAccessibility.forget(pid: pid)
        XCTAssertTrue(ElectronAccessibility.claim(pid: pid))
        ElectronAccessibility.forget(pid: pid)
    }

    func testAccessibilityIsSwitchedOnForASilentElectronApp() {
        XCTAssertTrue(ElectronAccessibility.shouldSwitchOn(bundleId: "com.example.chat", frameworks: electronFrameworks, answering: false, alreadyTried: false))
        // Known by id when the bundle can't be read.
        XCTAssertTrue(ElectronAccessibility.shouldSwitchOn(bundleId: "com.anthropic.claudefordesktop", frameworks: [], answering: false, alreadyTried: false))
    }

    func testAccessibilityIsLeftAloneWhereItIsNotNeeded() {
        // Already describing the focus.
        XCTAssertFalse(ElectronAccessibility.shouldSwitchOn(bundleId: "com.example.chat", frameworks: electronFrameworks, answering: true, alreadyTried: false))
        // Tried for this process already.
        XCTAssertFalse(ElectronAccessibility.shouldSwitchOn(bundleId: "com.example.chat", frameworks: electronFrameworks, answering: false, alreadyTried: true))
        // Not Electron: a native app that says nothing is left as it is.
        XCTAssertFalse(ElectronAccessibility.shouldSwitchOn(bundleId: "com.apple.finder", frameworks: ["Sparkle.framework"], answering: false, alreadyTried: false))
        XCTAssertFalse(ElectronAccessibility.shouldSwitchOn(bundleId: nil, frameworks: [], answering: false, alreadyTried: false))
    }

    func testOnlyASpecificRoleCountsAsAnswering() {
        XCTAssertTrue(ElectronAccessibility.isAnswering(role: "AXTextArea"))
        XCTAssertTrue(ElectronAccessibility.isAnswering(role: "AXButton"))
        XCTAssertFalse(ElectronAccessibility.isAnswering(role: "AXWebArea"))
        XCTAssertFalse(ElectronAccessibility.isAnswering(role: "AXWindow"))
        XCTAssertFalse(ElectronAccessibility.isAnswering(role: nil))
    }

    func testTheOlderAttributeIsOnlyForAppsThatDontKnowTheNewOne() {
        XCTAssertTrue(ElectronAccessibility.needsEnhancedFallback(code: .attributeUnsupported))
        XCTAssertFalse(ElectronAccessibility.needsEnhancedFallback(code: .success))
        XCTAssertFalse(ElectronAccessibility.needsEnhancedFallback(code: .cannotComplete))
        XCTAssertFalse(ElectronAccessibility.needsEnhancedFallback(code: .noValue))
    }

    func testAQuitAppIsForgottenSoItsProcessIdCanBeTriedAgain() {
        let pid: pid_t = 987_654
        ElectronAccessibility.forget(pid: pid)
        XCTAssertTrue(ElectronAccessibility.claim(pid: pid))
        XCTAssertFalse(ElectronAccessibility.claim(pid: pid), "once per process")
        XCTAssertTrue(ElectronAccessibility.hasTried(pid: pid))
        ElectronAccessibility.forget(pid: pid)
        XCTAssertFalse(ElectronAccessibility.hasTried(pid: pid))
        XCTAssertTrue(ElectronAccessibility.claim(pid: pid))
        ElectronAccessibility.forget(pid: pid)
    }

    func testAPasteIntoClaudeLandsEvenWhenItsBoxCantBeRead() {
        let claude = "com.anthropic.claudefordesktop"
        XCTAssertEqual(TextInserter.blindPaste(after: .unknown, answered: false, appId: claude), .landed)
        // Other apps that say nothing are still unknown.
        XCTAssertEqual(TextInserter.blindPaste(after: .unknown, answered: false, appId: "com.example.chat"), .cantTell)
        // An app that answers and shows no box is not rescued by its name.
        XCTAssertEqual(TextInserter.blindPaste(after: .unknown, answered: true, appId: claude), .nowhere)
    }
}
