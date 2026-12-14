// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Snapshot files are never written through a link or a hard link, and
/// never into a real folder; every snapshot write goes through one helper.
final class SnapshotFileTests: XCTestCase {
    private var root: URL!
    private var real: [URL] { TestData.realFolders(home: root.appendingPathComponent("home")) }

    override func setUpWithError() throws {
        root = TestData.resolved(FileManager.default.temporaryDirectory.appendingPathComponent("SnapshotFile-\(UUID().uuidString)"))
        try FileManager.default.createDirectory(at: root.appendingPathComponent("shots"), withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    func testAPlainFileIsWrittenAndReplaced() throws {
        let shots = root.appendingPathComponent("shots")
        try SnapshotFile.write(Data("one, longer".utf8), named: "a.png", in: shots, realFolders: real)
        try SnapshotFile.write(Data("two".utf8), named: "a.png", in: shots, realFolders: real)
        XCTAssertEqual(try String(contentsOf: shots.appendingPathComponent("a.png"), encoding: .utf8), "two")
    }

    /// `pill-listening.png` linked to a database: the database is untouched.
    func testALinkAtTheNameIsNeverFollowed() throws {
        let shots = root.appendingPathComponent("shots")
        let db = root.appendingPathComponent("notes.db")
        try Data("database".utf8).write(to: db)
        try FileManager.default.createSymbolicLink(at: shots.appendingPathComponent("pill-listening.png"), withDestinationURL: db)
        XCTAssertThrowsError(try SnapshotFile.write(Data("png".utf8), named: "pill-listening.png", in: shots, realFolders: real))
        // A dangling one isn't created through either.
        let gone = root.appendingPathComponent("not-yet.db")
        try FileManager.default.createSymbolicLink(at: shots.appendingPathComponent("b.png"), withDestinationURL: gone)
        XCTAssertThrowsError(try SnapshotFile.write(Data("png".utf8), named: "b.png", in: shots, realFolders: real))
        XCTAssertEqual(try String(contentsOf: db, encoding: .utf8), "database")
        XCTAssertFalse(FileManager.default.fileExists(atPath: gone.path))
    }

    func testAHardLinkAtTheNameIsNeverTruncated() throws {
        let shots = root.appendingPathComponent("shots")
        let db = root.appendingPathComponent("notes.db")
        try Data("database".utf8).write(to: db)
        try FileManager.default.linkItem(at: db, to: shots.appendingPathComponent("c.png"))
        XCTAssertThrowsError(try SnapshotFile.write(Data("png".utf8), named: "c.png", in: shots, realFolders: real))
        XCTAssertEqual(try String(contentsOf: db, encoding: .utf8), "database")
    }

    func testARealFolderOrANameWithAPathIsRefused() {
        let realShots = root.appendingPathComponent("home/Library/Application Support/FnSpeak/shots")
        XCTAssertThrowsError(try SnapshotFile.write(Data(), named: "a.png", in: realShots, realFolders: real))
        XCTAssertFalse(FileManager.default.fileExists(atPath: realShots.path))
        XCTAssertThrowsError(try SnapshotFile.write(Data(), named: "../a.png", in: root.appendingPathComponent("shots"), realFolders: real))
    }

    /// No snapshot code writes a file any other way.
    func testEverySnapshotWriteUsesTheHelper() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FnSpeak")
        for name in ["DevTools.swift", "main.swift", "Main/KitGallery.swift"] {
            let text = try String(contentsOf: sources.appendingPathComponent(name), encoding: .utf8)
            XCTAssertFalse(text.contains(".write(to"), name)
        }
    }
}
