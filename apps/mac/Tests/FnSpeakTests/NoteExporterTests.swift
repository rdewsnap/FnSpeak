// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Cleaning up after a renamed or deleted note only ever touches that
/// note's own file, in a folder that may be somebody's whole Obsidian vault.
final class NoteExporterTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("NoteExporterTests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    private func note(_ id: Int64, _ title: String, body: String = "Zorbex") -> Note {
        Note(id: id, createdAt: 1, updatedAt: 2, title: title, bodyMd: body, source: .quick, meetingId: nil, tags: [], pinned: false)
    }

    private func meeting(_ id: Int64, _ title: String) -> Meeting {
        Meeting(id: id, startedAt: 1, endedAt: 2, title: title, calendarEventId: nil, participants: [], status: .done,
                summaryMd: nil, actionItems: [], transcriptMd: nil, notesMd: nil, segments: [])
    }

    private func put(_ name: String, _ text: String) throws {
        try text.write(to: folder.appendingPathComponent(name), atomically: true, encoding: .utf8)
    }

    private var names: Set<String> { Set((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []) }

    func testARenamedNoteReplacesItsFileAndADeletedOneLosesIt() throws {
        try NoteExporter.write(note(7, "Old"), to: folder)
        try NoteExporter.write(note(17, "Seventeen"), to: folder)
        try NoteExporter.write(note(7, "New"), to: folder)
        XCTAssertEqual(names, ["New-7.md", "Seventeen-17.md"])
        NoteExporter.remove(id: 7, from: folder)
        XCTAssertEqual(names, ["Seventeen-17.md"])
    }

    func testAnUntitledNoteThatGetsATitleKeepsOneFile() throws {
        // A dictated note is saved untitled, then a title is written for it.
        try NoteExporter.write(note(3, ""), to: folder)
        XCTAssertEqual(names, ["Untitled-3.md"])
        try NoteExporter.write(note(3, "Groceries"), to: folder)
        XCTAssertEqual(names, ["Groceries-3.md"])
    }

    func testASavedCopyIsNamedForItsTitle() {
        XCTAssertEqual(NoteExporter.saveName(for: note(3, "Plans: 2027/Q1")), "Plans 2027 Q1.md")
        XCTAssertEqual(NoteExporter.saveName(for: note(3, "")), "Untitled.md")
    }

    func testACopySavedByHandInTheFolderIsNeverCleanedUp() throws {
        // Save Markdown… into the export folder, named like note 7's file.
        try put("Archive-7.md", NoteExporter.document(for: note(7, "Archive"), owned: false))
        try NoteExporter.write(note(7, "Renamed"), to: folder)
        XCTAssertEqual(names, ["Archive-7.md", "Renamed-7.md"])
        NoteExporter.remove(id: 7, from: folder)
        XCTAssertEqual(names, ["Archive-7.md"])
        XCTAssertFalse(NoteExporter.document(for: note(7, "Archive"), owned: false).contains("fnspeak_id"))
    }

    func testSomeoneElsesFileWithTheSameNameIsNeverWrittenOver() throws {
        try put("Chapter-8.md", "My own chapter")
        let url = try NoteExporter.write(note(8, "Chapter"), to: folder)
        XCTAssertEqual(url.lastPathComponent, "Chapter 2-8.md")
        XCTAssertEqual(try String(contentsOf: folder.appendingPathComponent("Chapter-8.md"), encoding: .utf8), "My own chapter")
        // Written again, it keeps its own file rather than taking a third name.
        XCTAssertEqual(try NoteExporter.write(note(8, "Chapter"), to: folder).lastPathComponent, "Chapter 2-8.md")
        XCTAssertEqual(names, ["Chapter-8.md", "Chapter 2-8.md"])
    }

    func testAMeetingNeverWritesOverSomeoneElsesFile() throws {
        let name = NoteExporter.fileName(for: meeting(4, "Sync"))
        try put(name, "Not FnSpeak's")
        let url = try NoteExporter.write(meeting(4, "Sync"), markdown: "Plinth", to: folder)
        XCTAssertNotEqual(url.lastPathComponent, name)
        XCTAssertEqual(try String(contentsOf: folder.appendingPathComponent(name), encoding: .utf8), "Not FnSpeak's")
    }

    func testAChangeOfCaseOnlyKeepsTheFile() throws {
        try NoteExporter.write(note(9, "Case"), to: folder)
        let url = try NoteExporter.write(note(9, "case"), to: folder)
        XCTAssertEqual(names.count, 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        XCTAssertTrue(try String(contentsOf: url, encoding: .utf8).contains("fnspeak_id: 9"))
    }

    func testANoteLeavesAMeetingWithItsIdAlone() throws {
        let saved = try NoteExporter.write(meeting(7, "Planning"), markdown: "Plinth", to: folder).lastPathComponent
        try NoteExporter.write(note(7, "Old"), to: folder)
        try NoteExporter.write(note(7, "New"), to: folder)
        XCTAssertEqual(names, [saved, "New-7.md"])
        NoteExporter.remove(id: 7, from: folder)
        XCTAssertEqual(names, [saved])
    }

    func testAMeetingLeavesANoteNamedLikeOneAlone() throws {
        try NoteExporter.write(note(7, "Team-meeting"), to: folder)
        try NoteExporter.write(meeting(7, "Old"), markdown: "Plinth", to: folder)
        let saved = try NoteExporter.write(meeting(7, "New"), markdown: "Plinth", to: folder).lastPathComponent
        XCTAssertEqual(names, [saved, "Team-meeting-7.md"])
    }

    func testFilesThatAreNotFnSpeaksAreLeftAlone() throws {
        try put("Chapter-7.md", "My own file")
        try put("Quote-7.md", "My own\n---\nfnspeak_id: 7\n---\n")
        try put("Open-7.md", "---\ntitle: \"x\"\nfnspeak_id: 7\n")
        try put("Other-7.md", "---\nfnspeak_id: 70\n---\nfnspeak_id: 7\n")
        try put("Empty-7.md", "")
        let mine: Set = ["Chapter-7.md", "Quote-7.md", "Open-7.md", "Other-7.md", "Empty-7.md"]
        try NoteExporter.write(note(7, "Mine"), to: folder)
        XCTAssertEqual(names, mine.union(["Mine-7.md"]))
        NoteExporter.remove(id: 7, from: folder)
        XCTAssertEqual(names, mine)
    }

    /// Saved again by an editor on Windows.
    func testAFileWithWindowsLineEndingsIsStillTheNotes() throws {
        try put("Old-7.md", "---\r\ntitle: \"Old\"\r\nfnspeak_id: 7\r\n---\r\n\r\nZorbex\r\n")
        NoteExporter.remove(id: 7, from: folder)
        XCTAssertTrue(names.isEmpty)
    }
}
