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

    private func needed(_ choice: String, backup: Bool = true, meetings: Bool = false,
                        present: Set<ModelDownloader.Item> = [], lacksSummary: Bool = false) -> [ModelDownloader.Item] {
        OnboardingModels.needed(choice: choice, offlineBackup: backup, recordsMeetings: meetings,
                                isPresent: { present.contains($0) }, lacksSummaryModel: lacksSummary)
    }

    func testLocalNeedsSpeechAndCleanup() {
        XCTAssertEqual(needed("local"), [.whisper, .cleanup])
        // The backup box is only offered with Cloud; Local always gets both.
        XCTAssertEqual(needed("local", backup: false), [.whisper, .cleanup])
    }

    func testLocalWithMeetingsAddsSpeakersAndSummaries() {
        XCTAssertEqual(needed("local", meetings: true, lacksSummary: true), [.whisper, .cleanup, .speakers, .general])
    }

    func testCloudWithTheBackupInstallsSpeechAndCleanupTogether() {
        XCTAssertEqual(needed("cloud"), [.whisper, .cleanup])
    }

    func testCloudWithoutTheBackupNeedsNothing() {
        XCTAssertEqual(needed("cloud", backup: false), [])
    }

    /// Meetings are transcribed on this Mac, so they bring the speech model
    /// even when the backup was turned down. Cloud writes the summaries.
    func testCloudMeetingsNeedTheSpeechModelButNoSummaryModel() {
        XCTAssertEqual(needed("cloud", backup: false, meetings: true, lacksSummary: true), [.whisper, .speakers])
        XCTAssertEqual(needed("cloud", meetings: true, lacksSummary: true), [.whisper, .cleanup, .speakers])
    }

    /// Never only the speech model or only the cleanup model, unless the
    /// other is already here.
    func testSpeechAndCleanupAreNeverOfferedAlone() {
        for choice in OnboardingModels.choices {
            let list = needed(choice)
            XCTAssertEqual(list.contains(.whisper), list.contains(.cleanup), choice)
        }
        XCTAssertEqual(needed("cloud", present: [.whisper]), [.cleanup])
    }

    func testNothingNeededWhenEverythingIsThere() {
        XCTAssertEqual(needed("local", meetings: true, present: Set(ModelDownloader.Item.allCases)), [])
    }

    func testThereIsNoGettingPastTheChoiceWithoutMakingOne() {
        XCTAssertFalse(OnboardingModels.canContinue(from: .cleanup, micGranted: true, choice: nil, speechModelReady: true))
        XCTAssertTrue(OnboardingModels.canContinue(from: .cleanup, micGranted: true, choice: "cloud", speechModelReady: false))
        XCTAssertFalse(OnboardingModels.canContinue(from: .permissions, micGranted: false, choice: "local", speechModelReady: true))
    }

    /// Local can't dictate until Whisper is here; Cloud works while its backup downloads.
    func testOnlyLocalWaitsForTheSpeechModel() {
        XCTAssertFalse(OnboardingModels.canContinue(from: .models, micGranted: true, choice: "local", speechModelReady: false))
        XCTAssertTrue(OnboardingModels.canContinue(from: .models, micGranted: true, choice: "local", speechModelReady: true))
        XCTAssertTrue(OnboardingModels.canContinue(from: .models, micGranted: true, choice: "cloud", speechModelReady: false))
    }

    func testFilterOnlyShowsAsLocalModelInSettings() {
        XCTAssertEqual(CleanupTab.shownMode(for: "filterOnly"), "local")
        XCTAssertEqual(CleanupTab.shownMode(for: "local"), "local")
        XCTAssertEqual(CleanupTab.shownMode(for: "raw"), "raw")
        XCTAssertEqual(CleanupTab.shownMode(for: "ownModel"), "ownModel")
    }
}
