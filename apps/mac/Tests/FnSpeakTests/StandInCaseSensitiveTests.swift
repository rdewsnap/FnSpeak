// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The link check tells folders apart by device and inode, not by name, so
/// on a case-sensitive disk a `qa` beside `QA` is still walked into.
final class StandInCaseSensitiveTests: XCTestCase {
    private var root: URL!
    private var mount: URL { root.appendingPathComponent("mnt") }
    private var attached = false

    override func setUpWithError() throws {
        root = TestData.resolved(FileManager.default.temporaryDirectory.appendingPathComponent("CaseSensitive-\(UUID().uuidString)"))
        try FileManager.default.createDirectory(at: mount, withIntermediateDirectories: true)
        let image = root.appendingPathComponent("cs.dmg").path
        guard hdiutil(["create", "-quiet", "-size", "8m", "-fs", "Case-sensitive APFS", "-volname", "FnSpeakCS", image]),
              hdiutil(["attach", "-quiet", "-nobrowse", "-noverify", "-mountpoint", mount.path, image]) else {
            throw XCTSkip("couldn't make a case-sensitive disk image here")
        }
        attached = true
    }

    override func tearDownWithError() throws {
        if attached { _ = hdiutil(["detach", "-quiet", "-force", mount.path]) }
        try? FileManager.default.removeItem(at: root)
    }

    private func hdiutil(_ arguments: [String]) -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/hdiutil")
        process.arguments = arguments
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        guard (try? process.run()) != nil else { return false }
        process.waitUntilExit()
        return process.terminationStatus == 0
    }

    func testASiblingThatDiffersOnlyInCaseIsWalked() throws {
        let fm = FileManager.default
        let home = root.appendingPathComponent("home")
        let real = TestData.realFolders(home: home)
        let realModels = home.appendingPathComponent("Library/Application Support/FnSpeak/Models")
        try fm.createDirectory(at: realModels, withIntermediateDirectories: true)

        let standIn = TestData.resolved(mount).appendingPathComponent("standin")
        try fm.createDirectory(at: standIn.appendingPathComponent("QA"), withIntermediateDirectories: true)
        try fm.createDirectory(at: standIn.appendingPathComponent("qa"), withIntermediateDirectories: true)
        // Only one of them is really there twice if the disk ignores case.
        guard (try fm.contentsOfDirectory(atPath: standIn.path)).count == 2 else {
            throw XCTSkip("the image isn't case-sensitive")
        }
        // The link sits in whichever of the two the walk reaches second.
        for name in ["qa", "QA"] {
            let link = standIn.appendingPathComponent(name).appendingPathComponent("models")
            try? fm.removeItem(at: standIn.appendingPathComponent("qa/models"))
            try? fm.removeItem(at: standIn.appendingPathComponent("QA/models"))
            try fm.createSymbolicLink(at: link, withDestinationURL: realModels)
            guard case .refused = TestData.mode(environment: ["FNSPEAK_DATA_DIR": standIn.path], realFolders: real) else {
                return XCTFail("a link inside \(name) should be found")
            }
        }
    }

    func testTheSameFolderIsKnownByWhatItIs() throws {
        let a = TestData.FileID(root)
        let b = TestData.FileID(URL(fileURLWithPath: root.path + "/./"))
        XCTAssertNotNil(a)
        XCTAssertEqual(a, b)
        XCTAssertNotEqual(a, TestData.FileID(mount))
        XCTAssertNil(TestData.FileID(root.appendingPathComponent("nothing-here")))
    }
}
