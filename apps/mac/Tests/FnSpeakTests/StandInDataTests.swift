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

    /// A stand-in whose Models (or any top-level entry) is a link into a
    /// real folder is refused, dangling or not; a real folder inside the
    /// stand-in is too.
    func testLinksInsideTheStandInToTheRealFoldersAreRefused() throws {
        let fm = FileManager.default
        let support = home.appendingPathComponent("Library/Application Support")
        let realModels = support.appendingPathComponent("FnSpeak/Models")
        try fm.createDirectory(at: realModels, withIntermediateDirectories: true)
        let cases: [(String, URL)] = [
            ("Models", realModels),
            ("notes.db", support.appendingPathComponent("FnSpeak/notes.db")),     // dangling
            ("Logs", home.appendingPathComponent("Library/Logs/FnSpeak")),
            ("Kept audio", support.appendingPathComponent("FnSpeak")),
            ("Up", support),                                                      // holds a real folder
        ]
        for (name, target) in cases {
            let standIn = home.appendingPathComponent("standin-\(UUID().uuidString)")
            try fm.createDirectory(at: standIn, withIntermediateDirectories: true)
            try fm.createSymbolicLink(at: standIn.appendingPathComponent(name), withDestinationURL: target)
            guard case .refused = mode(standIn.path) else { return XCTFail("\(name) → \(target.path) should be refused") }
        }
        // A relative link counts the same.
        let relative = home.appendingPathComponent("standin-relative")
        try fm.createDirectory(at: relative, withIntermediateDirectories: true)
        try fm.createSymbolicLink(atPath: relative.appendingPathComponent("Models").path,
                                  withDestinationPath: "../Library/Application Support/FnSpeak/Models")
        guard case .refused = mode(relative.path) else { return XCTFail("a relative link should be refused") }
        // The stand-in itself holding the real folder.
        guard case .refused = mode(support.path) else { return XCTFail("a folder holding the real one should be refused") }

        // Links further down count too: inside Logs, inside a Models subfolder.
        let logs = support.deletingLastPathComponent().appendingPathComponent("Logs/FnSpeak")
        try fm.createDirectory(at: logs, withIntermediateDirectories: true)
        for (folder, target) in [("Logs", logs.appendingPathComponent("fnspeak.log")),
                                 ("Models/whisper", realModels.appendingPathComponent("probe-\(UUID().uuidString)"))] {
            let standIn = home.appendingPathComponent("standin-deep-\(UUID().uuidString)")
            let inner = standIn.appendingPathComponent(folder)
            try fm.createDirectory(at: inner, withIntermediateDirectories: true)
            try fm.createSymbolicLink(at: inner.appendingPathComponent("link"), withDestinationURL: target)
            guard case .refused = mode(standIn.path) else { return XCTFail("\(folder)/link → \(target.path) should be refused") }
        }

        // A settings.plist linked to the real preferences (even a domain
        // that doesn't exist yet), a link to the Keychains, and a hard link.
        let library = support.deletingLastPathComponent()
        for (name, target) in [("settings.plist", library.appendingPathComponent("Preferences/com.fnspeak.FnSpeak.plist")),
                               ("keys", library.appendingPathComponent("Keychains/new-\(UUID().uuidString)"))] {
            let standIn = home.appendingPathComponent("standin-prefs-\(UUID().uuidString)")
            try fm.createDirectory(at: standIn, withIntermediateDirectories: true)
            try fm.createSymbolicLink(at: standIn.appendingPathComponent(name), withDestinationURL: target)
            guard case .refused = mode(standIn.path) else { return XCTFail("\(name) → \(target.path) should be refused") }
        }
        let scratchFile = home.appendingPathComponent("scratch-\(UUID().uuidString).db")
        try Data("x".utf8).write(to: scratchFile)
        let hard = home.appendingPathComponent("standin-hard-\(UUID().uuidString)")
        try fm.createDirectory(at: hard.appendingPathComponent("Models"), withIntermediateDirectories: true)
        try fm.linkItem(at: scratchFile, to: hard.appendingPathComponent("Models/model.bin"))
        guard case .refused = mode(hard.path) else { return XCTFail("a hard link should be refused") }
        XCTAssertTrue(real.contains { $0.lastPathComponent == "Preferences" })
        XCTAssertTrue(real.contains { $0.lastPathComponent == "Keychains" })

        // A link to a safe folder that itself holds a link to the real log
        // (the check walks into linked folders), and a loop of links that
        // must not hang it.
        let elsewhere = home.appendingPathComponent("safe-\(UUID().uuidString)")
        try fm.createDirectory(at: elsewhere, withIntermediateDirectories: true)
        try fm.createSymbolicLink(at: elsewhere.appendingPathComponent("fnspeak.log"),
                                  withDestinationURL: logs.appendingPathComponent("fnspeak.log"))
        let through = home.appendingPathComponent("standin-through-\(UUID().uuidString)")
        try fm.createDirectory(at: through, withIntermediateDirectories: true)
        try fm.createSymbolicLink(at: through.appendingPathComponent("Logs"), withDestinationURL: elsewhere)
        guard case .refused = mode(through.path) else { return XCTFail("a link inside a linked folder should be refused") }
        let loop = home.appendingPathComponent("standin-loop-\(UUID().uuidString)")
        try fm.createDirectory(at: loop.appendingPathComponent("a"), withIntermediateDirectories: true)
        try fm.createSymbolicLink(at: loop.appendingPathComponent("a/back"), withDestinationURL: loop)
        XCTAssertNotNil(mode(loop.path).standIn, "a loop back into the stand-in is fine, and ends")

        // Its own folders, and links to other scratch, are fine.
        let ok = home.appendingPathComponent("standin-ok")
        try fm.createDirectory(at: ok.appendingPathComponent("Models"), withIntermediateDirectories: true)
        try fm.createDirectory(at: home.appendingPathComponent("elsewhere"), withIntermediateDirectories: true)
        try fm.createSymbolicLink(at: ok.appendingPathComponent("Kept audio"), withDestinationURL: home.appendingPathComponent("elsewhere"))
        let okMode = mode(ok.path)
        XCTAssertNotNil(okMode.standIn)
        XCTAssertTrue(TestData.isScratch(ok.appendingPathComponent("Models"), mode: okMode, realFolders: real))
        XCTAssertFalse(TestData.isScratch(realModels, mode: okMode, realFolders: real))
        XCTAssertFalse(TestData.isScratch(ok.appendingPathComponent("Models"), mode: .real, realFolders: real))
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
        let shots = ["FNSPEAK_SNAPSHOTS": home.appendingPathComponent("shots").path]
        let standIn = mode(home.appendingPathComponent("x").path)
        XCTAssertNotNil(TestData.launchRefusal(environment: shots, mode: .real, realFolders: real))
        XCTAssertNil(TestData.launchRefusal(environment: shots, mode: standIn, realFolders: real))
        // The pill's snapshots too: a launch without a stand-in migrates,
        // logs and uses the Keychain for real.
        let pill = shots.merging(["FNSPEAK_SNAPSHOT_ONLY": "pill"]) { $1 }
        XCTAssertNotNil(TestData.launchRefusal(environment: pill, mode: .real, realFolders: real))
        XCTAssertNotNil(TestData.launchRefusal(environment: pill, mode: .refused("no"), realFolders: real))
        XCTAssertNil(TestData.launchRefusal(environment: pill, mode: standIn, realFolders: real))
    }

    /// The pictures (and refused.txt) never go into a real folder.
    func testASnapshotFolderInARealFolderIsRefused() throws {
        let standIn = mode(home.appendingPathComponent("x").path)
        let support = home.appendingPathComponent("Library/Application Support")
        let link = home.appendingPathComponent("shots-link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: support.appendingPathComponent("FnSpeak"))
        for folder in [support.appendingPathComponent("FnSpeak/shots"),
                       support.appendingPathComponent("FnSpeak"),
                       home.appendingPathComponent("Library/Logs/FnSpeak/shots"),
                       support,                                   // holds the real folder
                       link, link.appendingPathComponent("new")] {
            XCTAssertFalse(TestData.isSafeSnapshotFolder(folder, realFolders: real), folder.path)
            XCTAssertNotNil(TestData.launchRefusal(environment: ["FNSPEAK_SNAPSHOTS": folder.path], mode: standIn, realFolders: real),
                            folder.path)
        }
        XCTAssertTrue(TestData.isSafeSnapshotFolder(home.appendingPathComponent("shots"), realFolders: real))
    }

    /// `..` after a link steps back from where the link went, as the file
    /// system does: `L/../FnSpeak` with L linked to FnSpeak is the real
    /// FnSpeak folder, and is refused, and what's written is what's checked.
    func testDotDotAfterALinkIsFollowedLikeTheFileSystem() throws {
        let fm = FileManager.default
        let support = home.appendingPathComponent("Library/Application Support")
        try fm.createDirectory(at: support.appendingPathComponent("FnSpeak"), withIntermediateDirectories: true)
        let link = home.appendingPathComponent("L")
        try fm.createSymbolicLink(at: link, withDestinationURL: support.appendingPathComponent("FnSpeak"))
        let sneaky = link.path + "/../FnSpeak"
        XCTAssertEqual(TestData.resolved(URL(fileURLWithPath: sneaky)).path, support.appendingPathComponent("FnSpeak").path)
        XCTAssertFalse(TestData.isSafeSnapshotFolder(URL(fileURLWithPath: sneaky), realFolders: real))
        let env = ["FNSPEAK_SNAPSHOTS": sneaky + "/shots"]
        XCTAssertNotNil(TestData.launchRefusal(environment: env, mode: mode(home.appendingPathComponent("x").path), realFolders: real))
        XCTAssertNil(TestData.refusalNoteFolder(environment: env, realFolders: real))
        XCTAssertEqual(TestData.snapshotFolder(env)?.path, support.appendingPathComponent("FnSpeak/shots").path)
        guard case .refused = mode(sneaky) else { return XCTFail("a data folder through link/.. should be refused") }

        // A link that dangles is followed to where it will be made, relative
        // links too.
        let dangling = home.appendingPathComponent("D")
        try fm.createSymbolicLink(atPath: dangling.path, withDestinationPath: "Library/Application Support/FnSpeak/new")
        XCTAssertEqual(TestData.resolved(dangling.appendingPathComponent("shots")).path,
                       support.appendingPathComponent("FnSpeak/new/shots").path)
        XCTAssertFalse(TestData.isSafeSnapshotFolder(dangling, realFolders: real))

        // A plain folder is itself, `..` between plain folders is lexical.
        XCTAssertEqual(TestData.resolved(home.appendingPathComponent("a/b/../c")).path, home.appendingPathComponent("a/c").path)
    }

    /// What can't be listed or looked at can't be checked: refused, never
    /// taken as empty.
    func testWhatCantBeCheckedIsRefused() throws {
        let fm = FileManager.default
        let locked = home.appendingPathComponent("standin-locked-\(UUID().uuidString)")
        try fm.createDirectory(at: locked.appendingPathComponent("Models"), withIntermediateDirectories: true)
        try fm.setAttributes([.posixPermissions: 0], ofItemAtPath: locked.appendingPathComponent("Models").path)
        defer { try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: locked.appendingPathComponent("Models").path) }
        guard case .refused = mode(locked.path) else { return XCTFail("a folder that can't be listed should be refused") }

        let dangling = home.appendingPathComponent("standin-dangling-\(UUID().uuidString)")
        try fm.createDirectory(at: dangling, withIntermediateDirectories: true)
        try fm.createSymbolicLink(at: dangling.appendingPathComponent("Models"),
                                  withDestinationURL: home.appendingPathComponent("nowhere-\(UUID().uuidString)"))
        guard case .refused = mode(dangling.path) else { return XCTFail("a link to nothing should be refused") }

        // A stand-in not made yet is fine: there's nothing in it.
        XCTAssertNotNil(mode(home.appendingPathComponent("not-made-\(UUID().uuidString)").path).standIn)
    }

    /// A loop of links has no end: refused, never taken as written.
    func testALoopOfLinksIsRefused() throws {
        let fm = FileManager.default
        let loop = home.appendingPathComponent("data")
        try fm.createSymbolicLink(atPath: loop.path, withDestinationPath: loop.path)
        XCTAssertNil(TestData.resolvedIfPossible(loop))
        XCTAssertNil(TestData.resolvedIfPossible(loop.appendingPathComponent("shots")))
        guard case .refused = mode(loop.path) else { return XCTFail("a data folder that loops should be refused") }
        let standIn = mode(home.appendingPathComponent("x").path)
        XCTAssertNotNil(TestData.launchRefusal(environment: ["FNSPEAK_SNAPSHOTS": loop.path], mode: standIn, realFolders: real))
        XCTAssertFalse(TestData.isSafeSnapshotFolder(loop, realFolders: real))
        XCTAssertThrowsError(try SnapshotFile.write(Data(), named: "a.png", in: loop, realFolders: real))
        // A two-step loop inside a stand-in.
        let inside = home.appendingPathComponent("standin-loop2-\(UUID().uuidString)")
        try fm.createDirectory(at: inside, withIntermediateDirectories: true)
        try fm.createSymbolicLink(atPath: inside.appendingPathComponent("a").path, withDestinationPath: "b")
        try fm.createSymbolicLink(atPath: inside.appendingPathComponent("b").path, withDestinationPath: "a")
        guard case .refused = mode(inside.path) else { return XCTFail("a loop inside a stand-in should be refused") }
        XCTAssertFalse(TestData.isClear(inside, realFolders: real))
    }

    /// A refusal is noted beside the pictures only when that folder is safe;
    /// with both paths in the real folder it goes to stderr alone.
    func testARefusalIsNeverWrittenIntoARealFolder() {
        let realShots = home.appendingPathComponent("Library/Application Support/FnSpeak/shots").path
        let both = ["FNSPEAK_DATA_DIR": home.appendingPathComponent("Library/Application Support/FnSpeak").path,
                    "FNSPEAK_SNAPSHOTS": realShots]
        guard case .refused = mode(both["FNSPEAK_DATA_DIR"]) else { return XCTFail("the real folder should be refused") }
        XCTAssertNil(TestData.refusalNoteFolder(environment: both, realFolders: real))
        let safe = ["FNSPEAK_SNAPSHOTS": home.appendingPathComponent("shots").path]
        XCTAssertEqual(TestData.refusalNoteFolder(environment: safe, realFolders: real)?.lastPathComponent, "shots")
        XCTAssertNil(TestData.refusalNoteFolder(environment: [:], realFolders: real))
    }

    /// Set but empty is refused, and DevTools reads it the same way (no
    /// snapshot folder), so it can't draw from wherever the app started.
    func testABlankSnapshotFolderIsRefused() {
        let standIn = mode(home.appendingPathComponent("x").path)
        for blank in ["", " "] {
            let env = ["FNSPEAK_SNAPSHOTS": blank]
            XCTAssertNotNil(TestData.launchRefusal(environment: env, mode: standIn, realFolders: real))
            XCTAssertNotNil(TestData.launchRefusal(environment: env, mode: .real, realFolders: real))
            XCTAssertNil(TestData.snapshotFolder(env))
            XCTAssertNil(TestData.refusalNoteFolder(environment: env, realFolders: real))
        }
    }
}
