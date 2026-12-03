// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Meetings are opt in: what each switch position allows, how the setting
/// is first loaded, and what turning it on later downloads.
final class MeetingsGateTests: XCTestCase {
    private func gate(_ enabled: Bool, speech: Bool = true, autoDetect: Bool = true) -> MeetingsGate {
        MeetingsGate(enabled: enabled, hasLocalSpeech: speech, autoDetect: autoDetect)
    }

    /// Off means off everywhere, with or without the speech model.
    func testOffOffersNothing() {
        for speech in [true, false] {
            let off = gate(false, speech: speech)
            XCTAssertFalse(off.showsMeetingButton)
            XCTAssertFalse(off.readsCalendar)
            XCTAssertFalse(off.detectsCalls)
            XCTAssertFalse(off.offersRecording)
            XCTAssertFalse(off.showsMenuItems)
            XCTAssertFalse(off.showsMeetingsPage)
            XCTAssertEqual(off.upcomingInMenu, .hidden)
            XCTAssertEqual(off.start, .off)
        }
    }

    func testOnWithTheSpeechModelOffersEverything() {
        let on = gate(true)
        XCTAssertTrue(on.showsMeetingButton)
        XCTAssertTrue(on.readsCalendar)
        XCTAssertTrue(on.detectsCalls)
        XCTAssertTrue(on.offersRecording)
        XCTAssertTrue(on.showsMenuItems)
        XCTAssertTrue(on.showsMeetingsPage)
        XCTAssertEqual(on.upcomingInMenu, .joinAndRecord)
        XCTAssertEqual(on.start, .go)
    }

    /// On without the speech model: the feature is there, but nothing offers
    /// to record what can't be transcribed. A direct start offers the install.
    func testOnWithoutTheSpeechModelOnlyJoins() {
        let on = gate(true, speech: false)
        XCTAssertTrue(on.showsMeetingButton)
        XCTAssertFalse(on.offersRecording)
        XCTAssertFalse(on.detectsCalls)
        XCTAssertEqual(on.upcomingInMenu, .joinOnly)
        XCTAssertEqual(on.start, .needsModels)
    }

    func testSuggestingRecordingFollowsItsOwnSetting() {
        XCTAssertFalse(gate(true, autoDetect: false).detectsCalls)
        XCTAssertTrue(gate(true, autoDetect: false).offersRecording)
    }

    // MARK: - Loading

    func testExistingInstallsKeepMeetingsAndNewOnesStartOff() {
        XCTAssertTrue(MeetingsGate.initialEnabled(stored: nil, onboarded: true))
        XCTAssertFalse(MeetingsGate.initialEnabled(stored: nil, onboarded: false))
        XCTAssertFalse(MeetingsGate.initialEnabled(stored: false, onboarded: true))
        XCTAssertTrue(MeetingsGate.initialEnabled(stored: true, onboarded: false))
    }

    private func freshDefaults() -> UserDefaults {
        let name = "MeetingsGateTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    /// A new install saves "off" at once, so finishing onboarding without
    /// ticking meetings doesn't turn them into an existing install's "on".
    func testANewInstallStaysOffAfterOnboarding() {
        let defaults = freshDefaults()
        XCTAssertFalse(Preferences.loadMeetingsEnabled(defaults, onboarded: false))
        XCTAssertEqual(defaults.object(forKey: "meetingsEnabled") as? Bool, false)
        // Next launch, onboarding done.
        XCTAssertFalse(Preferences.loadMeetingsEnabled(defaults, onboarded: true))
    }

    func testAnUpdatedInstallIsSavedAsOn() {
        let defaults = freshDefaults()
        XCTAssertTrue(Preferences.loadMeetingsEnabled(defaults, onboarded: true))
        XCTAssertEqual(defaults.object(forKey: "meetingsEnabled") as? Bool, true)
    }

    func testWhatWasChosenIsKept() {
        let defaults = freshDefaults()
        defaults.set(true, forKey: "meetingsEnabled")
        XCTAssertTrue(Preferences.loadMeetingsEnabled(defaults, onboarded: false))
        defaults.set(false, forKey: "meetingsEnabled")
        XCTAssertFalse(Preferences.loadMeetingsEnabled(defaults, onboarded: true))
    }

    // MARK: - Turning on later

    private func toTurnOn(cloud: Bool, mode: String = "local", present: Set<ModelDownloader.Item> = [],
                          lacksSummary: Bool = false) -> [ModelDownloader.Item] {
        MeetingsGate.modelsToTurnOn(usesCloud: cloud, mode: mode, isPresent: { present.contains($0) }, lacksSummaryModel: lacksSummary)
    }

    func testTurningOnDownloadsTheSpeechAndSpeakerModels() {
        XCTAssertEqual(toTurnOn(cloud: true), [.whisper, .speakers])
        XCTAssertEqual(toTurnOn(cloud: true, present: [.whisper]), [.speakers])
        XCTAssertEqual(toTurnOn(cloud: false, present: [.whisper, .speakers]), [])
    }

    /// Only Local writes summaries on this Mac, so only Local may need a model for them.
    func testOnlyLocalCanNeedASummaryModel() {
        XCTAssertEqual(toTurnOn(cloud: false, present: [.whisper], lacksSummary: true), [.speakers, .general])
        XCTAssertEqual(toTurnOn(cloud: true, present: [.whisper], lacksSummary: true), [.speakers])
        XCTAssertEqual(toTurnOn(cloud: false, mode: "filterOnly", present: [.whisper], lacksSummary: true), [.speakers])
    }

    /// The onboarding download list follows the same switch.
    func testOnboardingOnlyFetchesMeetingModelsWhenTicked() {
        let off = OnboardingModels.needed(choice: "cloud", offlineBackup: false, recordsMeetings: false,
                                          isPresent: { _ in false }, lacksSummaryModel: true)
        XCTAssertFalse(off.contains(.speakers))
        XCTAssertFalse(off.contains(.general))
        let on = OnboardingModels.needed(choice: "cloud", offlineBackup: false, recordsMeetings: true,
                                         isPresent: { _ in false }, lacksSummaryModel: true)
        XCTAssertTrue(on.contains(.speakers))
    }
}
