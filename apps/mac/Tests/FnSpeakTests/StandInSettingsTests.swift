// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A stand-in run keeps its settings in its own folder and never reads or
/// writes the real app's defaults, so it can't take over (or remove) real
/// ticked action items, model choices or onboarding.
final class StandInSettingsTests: XCTestCase {
    private let suiteName = "com.fnspeak.FnSpeak.tests.standin"
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("StandInSettings-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        try? FileManager.default.removeItem(at: folder)
    }

    func testARealRunUsesTheAppsOwnDefaults() {
        XCTAssertTrue(AppDefaults.make(for: .real) === UserDefaults.standard)
    }

    func testAStandInKeepsItsSettingsInItsFolder() throws {
        let defaults = AppDefaults.make(for: .standIn(folder), suiteName: suiteName)
        XCTAssertFalse(defaults === UserDefaults.standard)
        defaults.set(true, forKey: "onboarded")
        defaults.set(["7": ["Send the deck"]], forKey: "meetingActionItemsDone")

        let saved = try XCTUnwrap(NSDictionary(contentsOf: AppDefaults.file(in: folder)) as? [String: Any])
        XCTAssertEqual(saved["onboarded"] as? Bool, true)
        XCTAssertNotNil(saved["meetingActionItemsDone"])
        XCTAssertNil(UserDefaults.standard.persistentDomain(forName: Bundle.main.bundleIdentifier ?? "")?["meetingActionItemsDone"])

        // The next run on this folder starts from what was saved, and
        // nothing else: whatever the domain held before is dropped.
        UserDefaults(suiteName: suiteName)?.set("left over", forKey: "stale")
        (["onboarded": true] as NSDictionary).write(to: AppDefaults.file(in: folder), atomically: true)
        let again = AppDefaults.make(for: .standIn(folder), suiteName: suiteName)
        XCTAssertEqual(again.bool(forKey: "onboarded"), true)
        XCTAssertNil(again.object(forKey: "stale"))
        XCTAssertNil(again.object(forKey: "meetingActionItemsDone"))
    }

    func testANewStandInStartsEmpty() {
        UserDefaults(suiteName: suiteName)?.set(true, forKey: "onboarded")
        let defaults = AppDefaults.make(for: .standIn(folder), suiteName: suiteName)
        XCTAssertNil(defaults.object(forKey: "onboarded"))
    }

    func testTheStandInDomainIsNeverTheAppsOwn() {
        XCTAssertNotEqual(AppDefaults.standInSuite, Bundle.main.bundleIdentifier)
        XCTAssertTrue(AppDefaults.standInSuite.hasSuffix(".standin"))
    }
}
