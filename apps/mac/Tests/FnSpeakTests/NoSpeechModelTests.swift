// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A new Mac on Local that hasn't downloaded the models yet: the real
/// engine starts with no speech model, notes work, and a dictation is
/// refused with the reason that asks for the models.
final class NoSpeechModelTests: XCTestCase {
    private var dir: URL!
    private var engine: FnSpeakEngine!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("NoSpeechModel-\(UUID().uuidString)", isDirectory: true)
        let speech = OfflineModels.speech(whisper: nil, usesCloud: false)
        engine = try FnSpeakEngine(config: EngineConfig(dataDir: dir.path, speech: speech, mode: .filterOnly,
                                                        local: nil, cloud: nil, speakerModel: nil))
    }

    override func tearDownWithError() throws {
        engine = nil
        try? FileManager.default.removeItem(at: dir)
    }

    func testNotesWorkWithNoSpeechModel() throws {
        let made = try engine.createNote(note: NoteInput(title: "Groceries", bodyMd: "eggs", source: .quick,
                                                          meetingId: nil, tags: [], pinned: false))
        XCTAssertEqual(try engine.notes(limit: 10).map(\.title), ["Groceries"])
        var input = made.input
        input.bodyMd = "eggs, milk"
        XCTAssertEqual(try engine.updateNote(id: made.id, note: input).bodyMd, "eggs, milk")
        XCTAssertEqual(try engine.search(query: "milk").count, 1)
        XCTAssertTrue(try engine.deleteNote(id: made.id))
        XCTAssertTrue(try engine.notes(limit: 10).isEmpty)
    }

    func testADictationIsRefusedAndAsksForTheModels() {
        var audio = [Float](repeating: 0.0001, count: 32_000)
        for i in 0..<32_000 where (i / 4_000) % 2 == 0 { audio[i] = sin(Float(i) / 10) * 0.3 }
        let context = DictationSafetyNet.neutralContext(.init(place: .onThisMac))
        var code: String?
        do { _ = try engine.dictate(audio: audio, context: context) } catch FnSpeakError.NeedsSpeechModel(let reason) { code = reason } catch {
            return XCTFail("expected NeedsSpeechModel, got \(error)")
        }
        XCTAssertEqual(code, OfflineModels.noCloudCode)
        XCTAssertTrue(OfflineModels.message(for: code ?? "").contains("download the models"))
    }
}

/// The engine always comes up when it can, so notes and history work:
/// here a Whisper file that won't load and a cleanup model that isn't there.
final class EngineStartFallbackTests: XCTestCase {
    func testABrokenWhisperAndMissingCleanupStillStart() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("StartFallback-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let whisper = dir.appendingPathComponent("ggml-large-v3-turbo-q5_0.bin")
        try Data("not a model".utf8).write(to: whisper)
        let local = LocalModel(serverBinary: dir.appendingPathComponent("no-llama-server").path,
                               modelPath: dir.appendingPathComponent("no-model.gguf").path,
                               lightModelPath: nil, summaryModelPath: nil, cleanupOnly: true)
        let config = EngineConfig(dataDir: dir.path, speech: .whisper(modelPath: whisper.path), mode: .local,
                                  local: local, cloud: nil, speakerModel: nil)
        let started = try XCTUnwrap(EngineController.startsForTest(config), "the engine should come up")
        guard case .cloudOnly = started.speech else { return XCTFail("should start with no speech model") }
        XCTAssertTrue(started.speechBroken)
        XCTAssertTrue(started.cleanupOff)
    }
}
