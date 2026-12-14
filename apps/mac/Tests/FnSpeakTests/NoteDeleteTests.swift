// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Deleting the open note (the trash button and the list's Delete both call
/// `NotesWindowModel.delete`) takes it out of the database and the list,
/// opens the next note and offers Undo.
final class NoteDeleteTests: XCTestCase {
    private var dir: URL!
    private var engine: FnSpeakEngine!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("NoteDelete-\(UUID().uuidString)", isDirectory: true)
        engine = try FnSpeakEngine(config: EngineConfig(dataDir: dir.path, speech: OfflineModels.speech(whisper: nil, usesCloud: false),
                                                        mode: .filterOnly, local: nil, cloud: nil, speakerModel: nil))
    }

    override func tearDownWithError() throws {
        engine = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func note(_ title: String) throws -> Note {
        try engine.createNote(note: NoteInput(title: title, bodyMd: "", source: .quick, meetingId: nil, tags: [], pinned: false))
    }

    private func wait(_ what: String, until done: () -> Bool) {
        let deadline = Date().addingTimeInterval(5)
        while !done(), Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
        XCTAssertTrue(done(), what)
    }

    func testDeleteRemovesTheNoteFromTheDatabaseAndTheList() throws {
        let tiles = try note("Order blue tiles")
        let plumber = try note("Call the plumber")
        let model = NotesWindowModel(store: NotesStore(core: engine))
        model.reload()
        wait("loaded") { model.notes.count == 2 }
        model.selection = .note(plumber.id)

        model.delete(plumber)

        wait("gone from the list") { !model.notes.contains { $0.id == plumber.id } }
        XCTAssertEqual(try engine.notes(limit: 10).map(\.id), [tiles.id])
        XCTAssertEqual(model.selection, .note(tiles.id))
        XCTAssertEqual(model.deleted?.id, plumber.id)
    }
}
