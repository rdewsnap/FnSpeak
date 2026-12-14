// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The unit tests never reach main.swift's check, so the test process
/// itself always runs on a stand-in: its data, Keychain items, settings and
/// log are the test run's own, whatever FNSPEAK_DATA_DIR says.
final class TestHostStandInTests: XCTestCase {
    func testThisTestRunIsOnAStandIn() throws {
        let standIn = try XCTUnwrap(TestData.standIn, "the test process must run on a stand-in")
        XCTAssertTrue(TestData.isScratch(ModelLocator.supportDirectory))
        XCTAssertTrue(TestData.isScratch(ModelLocator.modelsDirectory))
        XCTAssertTrue(TestData.isSameOrInside(TestData.resolved(Log.directory), TestData.resolved(standIn)))
        XCTAssertNotEqual(Keychain.service(mode: TestData.current), Keychain.service(mode: .real))
        XCTAssertFalse(AppDefaults.shared === UserDefaults.standard)
        XCTAssertFalse(ModelLocator.runsLegacyMigration(mode: TestData.current))
        XCTAssertFalse(TestData.allowsOutsideWrites())
    }

    func testAnUnsetOrRefusedFolderBecomesATemporaryOne() throws {
        let temp = TestData.resolved(FileManager.default.temporaryDirectory.appendingPathComponent("Host-\(UUID().uuidString)"))
        defer { try? FileManager.default.removeItem(at: temp) }
        let real = TestData.realFolders(home: temp.appendingPathComponent("home"))
        let refused = ["FNSPEAK_DATA_DIR": real[0].appendingPathComponent("x").path]
        for env in [[:], ["FNSPEAK_DATA_DIR": ""], refused] {
            let mode = TestData.forProcess(environment: env, testing: true, realFolders: real, temporary: temp)
            let dir = try XCTUnwrap(mode.standIn, "\(env)")
            XCTAssertTrue(TestData.isSameOrInside(dir, temp))
        }
        // A TMPDIR that is, or leads into, a real folder isn't used: the
        // test run falls back to a folder of its own in /private/tmp.
        let support = temp.appendingPathComponent("home/Library/Application Support")
        try FileManager.default.createDirectory(at: support.appendingPathComponent("FnSpeak"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: "/private/tmp/FnSpeakTests-\(getuid())-\(getpid())") }
        let linkedTemp = temp.appendingPathComponent("linked-tmp")
        try FileManager.default.createSymbolicLink(at: linkedTemp, withDestinationURL: support.appendingPathComponent("FnSpeak"))
        for badTemp in [support.appendingPathComponent("FnSpeak"), linkedTemp] {
            let dir = try XCTUnwrap(TestData.forProcess(environment: [:], testing: true, realFolders: real, temporary: badTemp).standIn)
            XCTAssertEqual(dir.path, TestData.resolved(URL(fileURLWithPath: "/private/tmp/FnSpeakTests-\(getuid())-\(getpid())")).path)
            XCTAssertTrue(TestData.isClear(dir, realFolders: real))
        }

        // A TMPDIR where the folder can't be made (it's a file) falls back too.
        let file = temp.appendingPathComponent("a-file")
        try Data("x".utf8).write(to: file)
        let fallback = try XCTUnwrap(TestData.forProcess(environment: [:], testing: true, realFolders: real, temporary: file).standIn)
        XCTAssertEqual(fallback.path, TestData.resolved(URL(fileURLWithPath: "/private/tmp/FnSpeakTests-\(getuid())-\(getpid())")).path)
        XCTAssertTrue(FileManager.default.fileExists(atPath: fallback.path))

        // A valid one is kept; outside tests nothing changes.
        let own = ["FNSPEAK_DATA_DIR": temp.appendingPathComponent("own").path]
        XCTAssertEqual(TestData.forProcess(environment: own, testing: true, realFolders: real, temporary: temp).standIn?.lastPathComponent, "own")
        XCTAssertEqual(TestData.forProcess(environment: [:], testing: false, realFolders: real, temporary: temp), .real)
        guard case .refused = TestData.forProcess(environment: refused, testing: false, realFolders: real, temporary: temp) else {
            return XCTFail("outside tests a refused folder stays refused")
        }
    }
}
