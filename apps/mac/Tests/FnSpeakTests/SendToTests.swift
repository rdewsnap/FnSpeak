// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class SendToTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("sendto-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: root.appendingPathComponent("locked").path)
        try? FileManager.default.removeItem(at: root)
    }

    // MARK: Folder health

    func testFolderHealth() throws {
        XCTAssertEqual(FolderHealth.check(""), .notChosen)
        XCTAssertEqual(FolderHealth.check(root.path), .ok)
        XCTAssertEqual(FolderHealth.check(root.appendingPathComponent("gone").path), .missing)
        let file = root.appendingPathComponent("a.md")
        try "x".write(to: file, atomically: true, encoding: .utf8)
        XCTAssertEqual(FolderHealth.check(file.path), .missing, "a file isn't a folder")
        let locked = root.appendingPathComponent("locked", isDirectory: true)
        try FileManager.default.createDirectory(at: locked, withIntermediateDirectories: true)
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: locked.path)
        XCTAssertEqual(FolderHealth.check(locked.path), .notWritable)
        XCTAssertNotNil(FolderHealth.missing.message)
        XCTAssertNotNil(FolderHealth.notWritable.message)
        XCTAssertNil(FolderHealth.ok.message)
    }

    // MARK: Never outside the folder

    func testFilesStayInsideTheFolder() throws {
        XCTAssertEqual(SafePath.file("Note-1.md", in: root)?.deletingLastPathComponent().resolvingSymlinksInPath().path,
                       root.resolvingSymlinksInPath().path)
        XCTAssertNil(SafePath.file("../escape.md", in: root))
        XCTAssertNil(SafePath.file("sub/inner.md", in: root))
        XCTAssertNil(SafePath.file("..", in: root))
        XCTAssertNil(SafePath.file("", in: root))
    }

    func testALinkToElsewhereIsNotWrittenThrough() throws {
        let outside = root.appendingPathComponent("outside.md")
        try "keep".write(to: outside, atomically: true, encoding: .utf8)
        let vault = root.appendingPathComponent("vault", isDirectory: true)
        try FileManager.default.createDirectory(at: vault, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: vault.appendingPathComponent("Note-1.md"), withDestinationURL: outside)
        XCTAssertNil(SafePath.file("Note-1.md", in: vault))
    }

    func testAMissingFolderIsntMadeAgain() {
        let gone = root.appendingPathComponent("gone", isDirectory: true)
        XCTAssertThrowsError(try SafePath.checkFolder(gone))
        XCTAssertFalse(FileManager.default.fileExists(atPath: gone.path))
        XCTAssertNoThrow(try SafePath.checkFolder(root))
    }

    // MARK: Connecting and choosing

    private func connection(notes: String = "", meetings: String = "/Users/sam/Documents", chosen: Bool = false,
                            sendNotes: Bool = true, sendMeetings: Bool = false) -> FolderConnection {
        FolderConnection(notesFolder: notes, meetingsFolder: meetings, meetingsFolderChosen: chosen,
                         sendNotes: sendNotes, sendMeetings: sendMeetings)
    }

    func testConnectingSendsNotesAndMovesMeetingsThatHadNoFolderOfTheirOwn() {
        let next = connection().connecting("/Users/sam/Vault")
        XCTAssertEqual(next.notesFolder, "/Users/sam/Vault")
        XCTAssertTrue(next.notesGoThere)
        XCTAssertEqual(next.meetingsTarget, "/Users/sam/Vault")
        XCTAssertFalse(next.sendMeetings, "meetings aren't switched on by connecting")
    }

    func testConnectingLeavesMeetingsThatAreAlreadySavingWhereTheyAre() {
        // Saving to Documents, never chosen: the files keep going there,
        // and that's what's shown.
        let next = connection(sendMeetings: true).connecting("/Users/sam/Vault")
        XCTAssertEqual(next.meetingsTarget, "/Users/sam/Documents")
        XCTAssertEqual(connection(notes: "/Users/sam/Vault", sendMeetings: true).meetingsTarget, "/Users/sam/Documents")
    }

    func testMeetingsInTheOldNotesFolderMoveWithIt() {
        let next = connection(notes: "/Users/sam/Old", meetings: "/Users/sam/Old", chosen: true, sendMeetings: true)
            .connecting("/Users/sam/Vault")
        XCTAssertEqual(next.meetingsTarget, "/Users/sam/Vault")
    }

    func testConnectingKeepsAMeetingsFolderTheUserPicked() {
        let next = connection(meetings: "/Users/sam/Meetings", chosen: true).connecting("/Users/sam/Vault")
        XCTAssertEqual(next.meetingsTarget, "/Users/sam/Meetings")
        XCTAssertTrue(next.meetingsSeparate)
    }

    func testMeetingsFollowTheNotesFolderUntilChosen() {
        let c = connection(notes: "/Users/sam/Vault")
        XCTAssertEqual(c.meetingsTarget, "/Users/sam/Vault")
        let on = c.sendingMeetings(true)
        XCTAssertTrue(on.sendMeetings)
        XCTAssertEqual(on.meetingsFolder, "/Users/sam/Vault")
        XCTAssertTrue(on.meetingsFolderChosen)
        // Without a notes folder, meetings keep the folder they always had.
        XCTAssertEqual(connection().sendingMeetings(true).meetingsTarget, "/Users/sam/Documents")
    }

    func testNotesOffKeepsTheFolderConnected() {
        let c = connection(notes: "/Users/sam/Vault", sendNotes: false)
        XCTAssertTrue(c.isConnected)
        XCTAssertFalse(c.notesGoThere)
    }

    func testDisconnectingStopsBoth() {
        let next = connection(notes: "/Users/sam/Vault", sendMeetings: true).disconnecting()
        XCTAssertFalse(next.isConnected)
        XCTAssertFalse(next.notesGoThere)
        XCTAssertFalse(next.sendMeetings)
        XCTAssertEqual(next.meetingsFolder, "/Users/sam/Documents", "Export Markdown still has somewhere to start")
    }

    func testExistingSetupsKeepWorking() {
        // A folder chosen under Notes before: notes still go there.
        XCTAssertTrue(connection(notes: "/Users/sam/Vault").notesGoThere)
        // Meetings saved to Documents before, with no notes folder: still connected.
        XCTAssertTrue(connection(sendMeetings: true).isConnected)
    }
}
