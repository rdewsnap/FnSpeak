// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The order of the first-run steps, which models each setup choice asks
/// for, and what the Cleanup settings show for a retired choice.
final class OnboardingTests: XCTestCase {
    func testHotkeyComesBeforeTryingIt() {
        let steps = OnboardingStep.allCases
        let hotkey = try! XCTUnwrap(steps.firstIndex(of: .hotkey))
        let tryIt = try! XCTUnwrap(steps.firstIndex(of: .tryIt))
        XCTAssertLessThan(hotkey, tryIt)
    }

    func testTryingItIsTheLastStep() {
        XCTAssertEqual(OnboardingStep.allCases.last, .tryIt)
        XCTAssertEqual(OnboardingStep.allCases.count, 5)
    }

    func testOnboardingNoLongerOffersFilterOnly() {
        XCTAssertEqual(OnboardingModels.choices, ["local", "cloud"])
    }

    func testLocalNeedsSpeechAndCleanup() {
        let needed = OnboardingModels.needed(choice: "local", recordsMeetings: false,
                                             isPresent: { _ in false }, lacksSummaryModel: false)
        XCTAssertEqual(needed, [.whisper, .cleanup])
    }

    func testLocalWithMeetingsAddsSpeakersAndSummaries() {
        let needed = OnboardingModels.needed(choice: "local", recordsMeetings: true,
                                             isPresent: { _ in false }, lacksSummaryModel: true)
        XCTAssertEqual(needed, [.whisper, .cleanup, .speakers, .general])
    }

    func testCloudNeverAsksForTheCleanupOrSummaryModel() {
        let needed = OnboardingModels.needed(choice: "cloud", recordsMeetings: true,
                                             isPresent: { _ in false }, lacksSummaryModel: true)
        XCTAssertFalse(needed.contains(.cleanup))
        XCTAssertFalse(needed.contains(.general))
        XCTAssertTrue(needed.contains(.speakers))
    }

    /// The app can't start its engine without a speech model on this Mac,
    /// even for FnSpeak Cloud (EngineController.makeConfig), so it stays
    /// on the list until that changes.
    func testCloudStillNeedsTheSpeechModelToStart() {
        let needed = OnboardingModels.needed(choice: "cloud", recordsMeetings: false,
                                             isPresent: { _ in false }, lacksSummaryModel: false)
        XCTAssertEqual(needed, [.whisper])
    }

    func testNothingNeededWhenEverythingIsThere() {
        let needed = OnboardingModels.needed(choice: "local", recordsMeetings: true,
                                             isPresent: { _ in true }, lacksSummaryModel: false)
        XCTAssertEqual(needed, [])
    }

    func testFilterOnlyShowsAsLocalModelInSettings() {
        XCTAssertEqual(CleanupTab.shownMode(for: "filterOnly"), "local")
        XCTAssertEqual(CleanupTab.shownMode(for: "local"), "local")
        XCTAssertEqual(CleanupTab.shownMode(for: "raw"), "raw")
        XCTAssertEqual(CleanupTab.shownMode(for: "ownModel"), "ownModel")
    }
}
