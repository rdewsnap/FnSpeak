// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The "Your words" box on onboarding's connectors step: what it accepts,
/// what counts as something done, and where a word waits for the engine.
final class OnboardingWordsTests: XCTestCase {
    private func check(_ input: String, shown: [String] = [], known: Set<String> = []) -> OnboardingWords.Entry {
        OnboardingWords.check(input, shown: shown, vocabulary: known)
    }

    func testEmptyAndWhitespaceAreIgnored() {
        XCTAssertEqual(check(""), .empty)
        XCTAssertEqual(check("   "), .empty)
        XCTAssertEqual(check(" \t "), .empty)
    }

    func testWordsAreTrimmed() {
        XCTAssertEqual(check("  Zorbex  "), .word("Zorbex"))
        XCTAssertEqual(check("Plinth Quay"), .word("Plinth Quay"))
    }

    func testDuplicatesAreNotAddedTwice() {
        XCTAssertEqual(check("zorbex", shown: ["Zorbex"]), .alreadyShown("Zorbex"))
        XCTAssertEqual(check(" ZORBEX ", shown: ["Plinth", "Zorbex"]), .alreadyShown("Zorbex"))
    }

    func testAWordAlreadyInTheVocabularyIsNotAddedAgain() {
        XCTAssertEqual(check("Zorbex", known: ["zorbex"]), .alreadyKnown)
    }

    /// Typed before the engine loaded, then saved: still removable, unless
    /// the word was in the vocabulary already.
    func testWaitingWordsCanStillBeRemovedOnceSaved() {
        OnboardingWords.resetAdded()
        OnboardingWords.noteSaved(["Zorbex", "Plinth"], over: ["plinth"])
        XCTAssertTrue(OnboardingWords.canRemove("Zorbex"))
        XCTAssertFalse(OnboardingWords.canRemove("Plinth"))
        OnboardingWords.resetAdded()
    }

    func testOnlyWordsKnownToBeNewThisRunCanBeRemoved() {
        OnboardingWords.resetAdded()
        XCTAssertFalse(OnboardingWords.canRemove("Zorbex"), "a word that was there before, or couldn't be checked")
        OnboardingWords.noteAdded("Zorbex")
        XCTAssertTrue(OnboardingWords.canRemove("zorbex"))
        XCTAssertFalse(OnboardingWords.canRemove("Plinth"))
        OnboardingWords.resetAdded()
    }

    func testAWordStillWaitingForTheEngineCanBeRemoved() {
        OnboardingWords.resetAdded()
        XCTAssertFalse(OnboardingWords.canRemove("Zorbex"))
        XCTAssertTrue(OnboardingWords.canRemove("zorbex", pending: ["Zorbex"]))
        XCTAssertFalse(OnboardingWords.canRemove("Plinth", pending: ["Zorbex"]), "one that existed before stays")
    }

    func testVeryLongInputIsRefusedAtTheImportLimit() {
        XCTAssertEqual(check(String(repeating: "a", count: 80)), .word(String(repeating: "a", count: 80)))
        XCTAssertEqual(check(String(repeating: "a", count: 81)), .tooLong)
        // Spaces around it don't count toward the length.
        XCTAssertEqual(check("  " + String(repeating: "a", count: 80) + "  "), .word(String(repeating: "a", count: 80)))
    }

    func testAddingAWordCountsAsSomethingForTheButton() {
        XCTAssertFalse(OnboardingWords.somethingDone(connected: false, words: []))
        XCTAssertTrue(OnboardingWords.somethingDone(connected: false, words: ["Zorbex"]))
        XCTAssertTrue(OnboardingWords.somethingDone(connected: true, words: []))
        XCTAssertEqual(OnboardingModels.continueTitle(on: .connectors, connectedAny: OnboardingWords.somethingDone(connected: false, words: ["Zorbex"])), "Continue")
        XCTAssertEqual(OnboardingModels.continueTitle(on: .connectors, connectedAny: OnboardingWords.somethingDone(connected: false, words: [])), "Skip")
    }

    /// The engine isn't running yet on this step, so a word waits for it
    /// and can be taken back before it's saved.
    func testAWordWaitsForTheEngineAndCanBeTakenBack() {
        let engine = EngineController()
        engine.addTermsWhenReady(["Zorbex", "Plinth"], source: .user)
        XCTAssertEqual(engine.pendingTerms.map(\.text), ["Zorbex", "Plinth"])
        engine.removeTerm("zorbex")
        XCTAssertEqual(engine.pendingTerms.map(\.text), ["Plinth"])
    }
}
