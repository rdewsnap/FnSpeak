// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The cards write exactly what the old dropdowns and switches wrote.
final class SettingsChoicesTests: XCTestCase {
    func testWhereItRunsIsReadFromRunsOnAndMode() {
        XCTAssertEqual(RunsOnChoice.current(runsOn: "mac", mode: "local"), .mac)
        XCTAssertEqual(RunsOnChoice.current(runsOn: "mac", mode: "raw"), .mac)
        XCTAssertEqual(RunsOnChoice.current(runsOn: "mac", mode: "filterOnly"), .mac)
        XCTAssertEqual(RunsOnChoice.current(runsOn: "mac", mode: "ownModel"), .ownModel)
        XCTAssertEqual(RunsOnChoice.current(runsOn: "cloud", mode: "local"), .cloud)
        // Cloud wins: ownModel is only what a dictation the cloud can't take falls back to.
        XCTAssertEqual(RunsOnChoice.current(runsOn: "cloud", mode: "ownModel"), .cloud)
    }

    func testPickingThisMacKeepsTheCleanupModeUnlessItWasYourOwnModel() {
        XCTAssertEqual(RunsOnChoice.mac.settings(currentMode: "raw").runsOn, "mac")
        XCTAssertEqual(RunsOnChoice.mac.settings(currentMode: "raw").mode, "raw")
        XCTAssertEqual(RunsOnChoice.mac.settings(currentMode: "filterOnly").mode, "filterOnly")
        // As Advanced's own-model switch did when turned off.
        XCTAssertEqual(RunsOnChoice.mac.settings(currentMode: "ownModel").mode, "local")
    }

    func testPickingCloudOnlyChangesRunsOn() {
        let next = RunsOnChoice.cloud.settings(currentMode: "filterOnly")
        XCTAssertEqual(next.runsOn, "cloud")
        XCTAssertEqual(next.mode, "filterOnly")
    }

    func testPickingYourOwnModelRunsSpeechHere() {
        let next = RunsOnChoice.ownModel.settings(currentMode: "local")
        XCTAssertEqual(next.runsOn, "mac")
        XCTAssertEqual(next.mode, "ownModel")
        // And from Cloud, as the old switch under Advanced could only be used off Cloud.
        XCTAssertEqual(RunsOnChoice.ownModel.settings(currentMode: "local").runsOn, "mac")
    }

    func testEveryChoiceRoundTrips() {
        for choice in RunsOnChoice.allCases {
            for mode in ["local", "raw", "filterOnly", "ownModel"] {
                let next = choice.settings(currentMode: mode)
                XCTAssertEqual(RunsOnChoice.current(runsOn: next.runsOn, mode: next.mode), choice, "\(choice) from \(mode)")
            }
        }
    }

    func testCleanupCardsShowFilterOnlyAsTheLocalModel() {
        XCTAssertEqual(CleanupTab.shownMode(for: "filterOnly"), CleanupChoice.local.rawValue)
        XCTAssertEqual(CleanupTab.shownMode(for: "raw"), CleanupChoice.raw.rawValue)
        XCTAssertEqual(Set(CleanupChoice.allCases.map(\.rawValue)), ["local", "raw"])
    }

    func testTriggerAndPillCardsStoreTheOldValues() {
        XCTAssertEqual(TriggerChoice.allCases.map(\.rawValue), ["hold", "toggle", "both"])
        XCTAssertEqual(PillPositionChoice.allCases.map(\.rawValue), ["bottom", "left", "right", "hidden"])
    }

    func testRetiredPillPositionsSettleAtTheBottom() {
        XCTAssertEqual(Preferences.pillPosition(stored: "top"), "bottom")
        XCTAssertEqual(Preferences.pillPosition(stored: "cursor"), "bottom")
        XCTAssertEqual(Preferences.pillPosition(stored: nil), "bottom")
        XCTAssertEqual(Preferences.pillPosition(stored: "nonsense"), "bottom")
        for kept in ["bottom", "left", "right", "hidden"] {
            XCTAssertEqual(Preferences.pillPosition(stored: kept), kept)
        }
    }

    func testEveryStyleHasAnExample() {
        for style in WritingStyle.allCases {
            XCTAssertFalse(style.example.said.isEmpty)
            XCTAssertNotEqual(style.example.said, style.example.typed)
        }
    }
}
