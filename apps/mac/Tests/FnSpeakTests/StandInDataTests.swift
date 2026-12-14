// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Developer runs on a stand-in data folder never touch the real data,
/// Keychain, logs or old FnSpeak items; a "stand-in" that is really the
/// real folder stops the launch; snapshots need a stand-in.
final class StandInDataTests: XCTestCase {
    private var home: URL!
    private var real: [URL] { TestData.realFolders(home: home) }

    override func setUpWithError() throws {
        home = TestData.resolved(FileManager.default.temporaryDirectory.appendingPathComponent("StandIn-\(UUID().uuidString)"))
        try FileManager.default.createDirectory(at: home.appendingPathComponent("Library/Application Support/FnSpeak"),
                                                withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: home)
    }

    private func mode(_ dir: String?) -> TestData.Mode {
        TestData.mode(environment: dir.map { ["FNSPEAK_DATA_DIR": $0] } ?? [:], realFolders: real)
    }

    func testOnlyASetFolderCounts() {
        XCTAssertEqual(mode(nil), .real)
        XCTAssertEqual(mode(""), .real)
        XCTAssertEqual(mode(home.appendingPathComponent("fixture").path).standIn?.lastPathComponent, "fixture")
    }

    func testTheRealFoldersAreRefusedHoweverTheyAreSpelled() throws {
        let support = home.appendingPathComponent("Library/Application Support")
        for path in [support.appendingPathComponent("FnSpeak").path,
                     support.appendingPathComponent("FnSpeak").path + "/",
                     support.appendingPathComponent("FnSpeak/Models").path,
                     support.appendingPathComponent("FnSpeak").path,
                     support.appendingPathComponent("fnspeak").path,
                     support.appendingPathComponent("Other/../FnSpeak").path,
                     home.appendingPathComponent("Library/Logs/FnSpeak").path] {
            guard case .refused = mode(path) else { return XCTFail("\(path) should be refused") }
        }
        // A link to the real folder, or to a folder inside it.
        let link = home.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: support.appendingPathComponent("FnSpeak"))
        guard case .refused = mode(link.path) else { return XCTFail("a symlink to the real folder should be refused") }
        guard case .refused = mode(link.appendingPathComponent("new").path) else {
            return XCTFail("a folder inside the real one, through a symlink, should be refused")
        }
        // Beside it is fine.
        XCTAssertNotNil(mode(support.appendingPathComponent("FnSpeak-test").path).standIn)
    }

    /// CFFIXED_USER_HOME and HOME move what `homeDirectoryForCurrentUser`
    /// and NSHomeDirectory say, but not the real folders.
    func testTheRealHomeIgnoresTheEnvironment() {
        let fromDatabase = String(cString: getpwuid(getuid())!.pointee.pw_dir)
        XCTAssertEqual(TestData.realHome().path, fromDatabase)
        XCTAssertEqual(TestData.realFolders().first?.path,
                       fromDatabase + "/Library/Application Support/FnSpeak")
        // This test process may itself run with a moved home; the real
        // folders never follow it.
        if let moved = ProcessInfo.processInfo.environment["CFFIXED_USER_HOME"] {
            XCTAssertFalse(TestData.realHome().path.hasPrefix(moved))
        }
    }

    func testFnSpeakMigrationRunsOnlyOnTheRealData() {
        XCTAssertTrue(ModelLocator.runsLegacyMigration(mode: .real))
        XCTAssertFalse(ModelLocator.runsLegacyMigration(mode: mode(home.appendingPathComponent("x").path)))
        XCTAssertFalse(ModelLocator.runsLegacyMigration(mode: .refused("no")))
    }

    func testARefusedStandInStopsTheLaunch() {
        XCTAssertNotNil(TestData.launchRefusal(environment: [:], mode: .refused("no")))
        XCTAssertNil(TestData.launchRefusal(environment: [:], mode: .real))
    }

    func testSnapshotsOfTheRealDataAreRefused() {
        let shots = ["FNSPEAK_SNAPSHOTS": "/tmp/shots"]
        XCTAssertNotNil(TestData.launchRefusal(environment: shots, mode: .real))
        XCTAssertNil(TestData.launchRefusal(environment: shots, mode: mode(home.appendingPathComponent("x").path)))
        // The pill and its cards read no data, so they can still be drawn for artwork.
        XCTAssertNil(TestData.launchRefusal(environment: shots.merging(["FNSPEAK_SNAPSHOT_ONLY": "pill"]) { $1 }, mode: .real))
        XCTAssertNotNil(TestData.launchRefusal(environment: shots.merging(["FNSPEAK_SNAPSHOT_ONLY": "pill"]) { $1 },
                                               mode: .refused("no")))
    }
}
