// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Developer runs on a stand-in data folder never touch the real data,
/// Keychain or old FnSpeak items, and snapshots need one.
final class StandInDataTests: XCTestCase {
    func testOnlyASetFolderCounts() {
        XCTAssertNil(ModelLocator.standInDataDirectory(environment: [:]))
        XCTAssertNil(ModelLocator.standInDataDirectory(environment: ["FNSPEAK_DATA_DIR": ""]))
        XCTAssertEqual(ModelLocator.standInDataDirectory(environment: ["FNSPEAK_DATA_DIR": "/tmp/x"]), "/tmp/x")
    }

    func testFnSpeakMigrationIsSkippedOnAStandInFolder() {
        XCTAssertTrue(ModelLocator.runsLegacyMigration(environment: [:]))
        XCTAssertFalse(ModelLocator.runsLegacyMigration(environment: ["FNSPEAK_DATA_DIR": "/tmp/x"]))
    }

    func testSnapshotsOfTheRealDataAreRefused() {
        XCTAssertNotNil(DevTools.snapshotRefusal(environment: ["FNSPEAK_SNAPSHOTS": "/tmp/shots"]))
        XCTAssertNil(DevTools.snapshotRefusal(environment: ["FNSPEAK_SNAPSHOTS": "/tmp/shots", "FNSPEAK_DATA_DIR": "/tmp/x"]))
        // The pill and its cards read no data, so they can still be drawn for artwork.
        XCTAssertNil(DevTools.snapshotRefusal(environment: ["FNSPEAK_SNAPSHOTS": "/tmp/shots", "FNSPEAK_SNAPSHOT_ONLY": "pill"]))
    }
}
