// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// When AI cleanup can't run: what's wrong, what the app says, and the one
/// button that fixes it.
final class CleanupProblemTests: XCTestCase {
    private var folder: URL!
    private let ours = ModelDownloader.Item.cleanup.fileName

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: folder) }

    /// A sparse file, so a "whole" model takes no disk.
    private func model(_ name: String, magic: String = "GGUF", bytes: UInt64) throws -> URL {
        let url = folder.appendingPathComponent(name)
        try Data(magic.utf8).write(to: url)
        let handle = try FileHandle(forWritingTo: url)
        try handle.truncate(atOffset: bytes)
        try handle.close()
        return url
    }

    private func whole() throws -> URL { try model(ours, bytes: CleanupProblem.downloadBytes) }

    private func find(_ error: String = "llama-server exited during startup (exit status: 1)", mode: Mode = .local, server: Bool = true,
                      model: URL?, ours: URL? = nil, again: Bool = false, intact: Bool = false) -> CleanupProblem {
        .find(error: error, mode: mode, hasServer: server, model: model, downloaded: ours, triedAgain: again, isIntact: { _ in intact })
    }

    func testAMissingServerMeansTheAppIsIncompleteWhateverTheModel() throws {
        XCTAssertEqual(find(server: false, model: try whole()), .appIncomplete)
        XCTAssertEqual(find(server: false, model: nil), .appIncomplete)
    }

    func testAServerThatWontRunMeansTheAppIsIncomplete() throws {
        XCTAssertEqual(find("couldn't start llama-server: Permission denied", model: try whole()), .appIncomplete)
    }

    func testAServerIsAskedWhetherItRuns() {
        XCTAssertTrue(CleanupProblem.runs(URL(fileURLWithPath: "/usr/bin/true")))
        XCTAssertFalse(CleanupProblem.runs(URL(fileURLWithPath: "/usr/bin/false")))
        XCTAssertFalse(CleanupProblem.runs(folder.appendingPathComponent("gone")))
    }

    func testNoModelIsMissing() {
        XCTAssertEqual(find(model: nil), .modelMissing)
    }

    func testACutShortOrWrongFileIsDamaged() throws {
        XCTAssertEqual(find(model: try model(ours, bytes: 5_000)), .modelDamaged)
        XCTAssertEqual(find(model: try model("other.gguf", magic: "<htm", bytes: 5_000)), .modelDamaged)
    }

    func testAWholeModelIsTriedAgainBeforeADownloadIsOffered() throws {
        let file = try whole()
        XCTAssertEqual(find(model: file), .didNotStart)
        XCTAssertEqual(find(model: file, again: true), .modelDamaged, "never left with a button that keeps failing")
    }

    /// Homebrew's llama-server once failed to load a perfectly good model.
    func testAModelThatIsAsPublishedIsNeverDownloadedAgain() throws {
        XCTAssertEqual(find(model: try whole(), again: true, intact: true), .appIncomplete)
    }

    func testChecksum() throws {
        let file = folder.appendingPathComponent("abc")
        try Data("abc".utf8).write(to: file)
        XCTAssertEqual(CleanupProblem.sha256(of: file), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        XCTAssertNil(CleanupProblem.sha256(of: folder.appendingPathComponent("gone")))
    }

    func testAnotherModelThatFailsGivesWayToOursWhenItIsHere() throws {
        let other = try model("my-own.gguf", bytes: 5_000)
        let mine = try whole()
        XCTAssertEqual(find(model: other, ours: mine), .didNotStart)
        XCTAssertEqual(find(model: other, ours: mine, again: true), .otherModelFails)
        XCTAssertEqual(find(model: other, ours: nil, again: true), .modelDamaged)
        let broken = try model("broken.gguf", magic: "nope", bytes: 10)
        XCTAssertEqual(find(model: broken, ours: mine), .otherModelFails)
    }

    func testYourOwnModelIsNotAProblemWithThisMacs() {
        XCTAssertEqual(find("cloud mode needs a provider", mode: .cloud, server: false, model: nil), .notSetUp)
    }

    func testEveryProblemIsSaidPlainlyWithAWayOut() {
        for problem in CleanupProblem.allCases {
            let detail = problem.detail(flavor: "customer")
            for word in ["llama", "GGUF", "filter", "server", "exit status"] {
                XCTAssertFalse(detail.localizedCaseInsensitiveContains(word), "\(problem): \(detail)")
            }
            XCTAssertNotNil(problem.button(flavor: "customer"), "\(problem) leaves the user stuck")
        }
    }

    /// The public app would replace a tester's or the owner's build.
    func testOnlyTheCustomerBuildIsSentToThePublicDownload() {
        XCTAssertEqual(CleanupProblem.appIncomplete.button(flavor: "customer"), "Get FnSpeak Again")
        XCTAssertEqual(CleanupProblem.appIncomplete.button(flavor: "tester"), "Report a Problem…")
        XCTAssertNil(CleanupProblem.appIncomplete.button(flavor: "developer"))
    }

    func testOnlyAQuickFailureIsRetriedByItself() {
        XCTAssertTrue(CleanupProblem.worthRetrying("llama-server exited during startup (signal: 9)"))
        // That one already took a minute and a half, and dictation waits for it.
        XCTAssertFalse(CleanupProblem.worthRetrying("llama-server didn't become ready in time"))
        XCTAssertFalse(CleanupProblem.worthRetrying("couldn't start llama-server: Permission denied"))
    }

    func testStatusSaysWhatIsOff() {
        XCTAssertEqual(EngineSummary.ready(problem: .didNotStart, cloudWarning: nil), "Ready, AI cleanup off")
        XCTAssertEqual(EngineSummary.ready(problem: nil, cloudWarning: "Sign in"), "Ready, not using Cloud")
        XCTAssertEqual(EngineSummary.ready(problem: nil, cloudWarning: nil), "Ready")
        // No speech model and no Cloud: it can't dictate, whatever else.
        XCTAssertEqual(EngineSummary.ready(problem: nil, cloudWarning: nil, needsModels: true), "Needs the models")
        XCTAssertEqual(EngineSummary.ready(problem: .didNotStart, cloudWarning: nil, needsModels: true), "Needs the models")
        XCTAssertEqual(EngineSummary.modeLabel("filterOnly"), "AI cleanup off")
    }

    func testADownloadThatIsntAModelIsTurnedAway() throws {
        XCTAssertTrue(CleanupProblem.isModelFile(try whole()))
        XCTAssertFalse(CleanupProblem.isModelFile(try model("page.gguf", magic: "<!DO", bytes: 900)))
        XCTAssertFalse(CleanupProblem.isModelFile(folder.appendingPathComponent("gone.gguf")))
    }

    /// The download and the file it's kept as: existing installs look for
    /// this name, so it doesn't change with the URL.
    func testTheCleanupDownloadComesFromOneURL() {
        XCTAssertEqual(ModelDownloader.Item.cleanup.url, ModelDownloader.cleanupModelURL)
        XCTAssertEqual(ModelDownloader.Item.cleanup.fileName, "fnspeak-cleanup-qwen3-1.7b-Q4_K_M.gguf")
    }
}
