// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import AVFoundation
import XCTest
@testable import FnSpeak

/// The developer build's capture. Compiled only into that build's tests.
final class CaptureRulesTests: XCTestCase {
    private func skip(_ app: String = "com.apple.Terminal", role: String? = "AXTextArea", subrole: String? = nil, paused: Bool = false,
                      dictation: [String] = [], capture: [String] = CaptureRules.defaultExcludedApps, secure: Bool = false) -> CaptureRules.Skip? {
        CaptureRules.skip(appId: app, focusedRole: role, focusedSubrole: subrole, paused: paused,
                          excludedFromDictation: dictation, excludedFromCapture: capture, privateInput: secure)
    }

    func testDictationsDuringSecureInputAreNeverCaptured() {
        // Chrome holds secure input in a password box and may not say it's one.
        XCTAssertEqual(skip("com.google.Chrome", role: "AXTextField", secure: true), .secureInput)
        XCTAssertEqual(skip("com.google.Chrome", role: nil, capture: [], secure: true), .secureInput)
    }

    func testPasswordFieldsAreNeverCaptured() {
        XCTAssertEqual(skip(role: "AXSecureTextField"), .passwordField)
        XCTAssertEqual(skip(role: "AXTextField", subrole: "AXSecureTextField"), .passwordField)
        // Whatever else is set.
        XCTAssertEqual(skip(role: "AXSecureTextField", capture: []), .passwordField)
    }

    func testExcludedAppsAreNeverCaptured() {
        XCTAssertEqual(skip("com.example.secret", dictation: ["com.example.secret"]), .excludedFromDictation)
        XCTAssertEqual(skip("com.example.vault", capture: ["com.example.vault"]), .excludedFromCapture)
        XCTAssertEqual(skip("com.1password.1password"), .excludedFromCapture)
    }

    func testTerminalsAndCodingAgentsAreCapturedByDefault() {
        XCTAssertNil(skip("com.apple.Terminal"))
        XCTAssertNil(skip("com.googlecode.iterm2"))
        XCTAssertNil(skip("com.anthropic.claudefordesktop"))
        XCTAssertEqual(skip(paused: true), .paused)
    }

    func testTheFieldIsDescribedByClassOnly() {
        XCTAssertEqual(CaptureRules.before(nil), "unknown")
        XCTAssertEqual(CaptureRules.before("  "), "empty")
        XCTAssertEqual(CaptureRules.before("Done. "), "ends_sentence")
        XCTAssertEqual(CaptureRules.before("Really?"), "ends_sentence")
        XCTAssertEqual(CaptureRules.before("and then the"), "mid_sentence")
        XCTAssertEqual(CaptureRules.before("a list\n"), "ends_sentence")
    }

    func testCleanupOutcomes() {
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "local", cleaner: "qwen", skipped: false, fallbackReason: nil).outcome, "used")
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "local", cleaner: nil, skipped: true, fallbackReason: nil).outcome, "skipped")
        let rejected = CaptureRules.cleanupOutcome(mode: "local", cleaner: nil, skipped: false, fallbackReason: "cleanup output rejected: output much longer than the dictation")
        XCTAssertEqual(rejected.outcome, "rejected")
        XCTAssertEqual(rejected.reason, "output much longer than the dictation")
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "local", cleaner: nil, skipped: false, fallbackReason: "cleanup changed a snippet trigger").outcome, "rejected")
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "cloud", cleaner: nil, skipped: false, fallbackReason: "cleanup request failed: operation timed out").outcome, "timeout")
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "local", cleaner: nil, skipped: false, fallbackReason: "no cleanup model configured").outcome, "no_model")
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "local", cleaner: nil, skipped: false, fallbackReason: "cleanup request failed: 500").outcome, "failed")
        XCTAssertEqual(CaptureRules.cleanupOutcome(mode: "filterOnly", cleaner: nil, skipped: false, fallbackReason: nil).outcome, "not_used")
    }

    private func edit(_ before: String, _ after: String, inserted: String = " So the build is green.") -> CaptureRecord.Edit {
        CaptureRules.edit(inserted: inserted, before: before, after: after, secondsAfter: 3, at: Date())
    }

    func testEdits() {
        let typed = "So the build is green."
        XCTAssertEqual(edit(typed, typed).state, "unchanged")
        XCTAssertEqual(edit(typed, typed).corrected, typed)

        let fixed = edit(typed, "So the build is red.")
        XCTAssertEqual(fixed.state, "edited")
        XCTAssertEqual(fixed.corrected, "So the build is red.")
        XCTAssertFalse(fixed.spill)

        // Sent or cleared.
        XCTAssertEqual(edit(typed, "").state, "gone")
        // Carried on writing after it.
        let more = edit(typed, typed + " And the tests pass.")
        XCTAssertEqual(more.state, "continued")
        XCTAssertEqual(more.corrected, typed)
    }

    func testSomethingElseInItsPlaceIsNotAFix() {
        // Sent, then a new message typed in the same field.
        let other = edit("So the build is green.", "thanks")
        XCTAssertEqual(other.state, "replaced")
        XCTAssertEqual(other.after, "", "the user's own writing isn't kept")
        // A fix with a lot written after it can't be told apart from new writing.
        let long = edit("So the build is green.", "So the build is red. Also I need to go and pick up the kids from school at four today")
        XCTAssertEqual(long.state, "edited")
        XCTAssertTrue(long.spill)
        // Only an edit keeps what the field holds now.
        XCTAssertEqual(edit("So the build is green.", "So the build is green. And more.").after, "")
    }

    func testAnEditReachingPastTheDictation() {
        // The region grew to take in a word before the dictation, which is
        // still there as it was: only the dictation's part is kept.
        let kept = edit("hello So the build is green.", "hello So the build is red.")
        XCTAssertEqual(kept.corrected, "So the build is red.")
        XCTAssertFalse(kept.spill)
        // The word before was changed too: flagged, so it's not used for training.
        let spilled = edit("hello So the build is green.", "Hi so the build is red.")
        XCTAssertTrue(spilled.spill)
        XCTAssertEqual(spilled.state, "edited")
    }

    func testRetentionKeepsRecentDays() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let now = calendar.date(from: DateComponents(year: 2026, month: 11, day: 29, hour: 12))!
        let names = ["2026-08-01", "2026-08-31", "2026-09-01", "2026-11-29", "notes.txt"]
        XCTAssertEqual(CaptureRules.expiredDays(names, keepDays: 90, now: now, calendar: calendar), ["2026-08-01", "2026-08-31"])
        XCTAssertEqual(CaptureRules.expiredDays(names, keepDays: 0, now: now, calendar: calendar), [])
    }

    func testIdsAreFileNameSafeAndDistinct() {
        let date = Date()
        let a = CaptureRules.newId(at: date), b = CaptureRules.newId(at: date)
        XCTAssertNotEqual(a, b)
        XCTAssertNotNil(a.range(of: #"^\d{8}-\d{6}-[0-9a-f]{6}$"#, options: .regularExpression))
    }
}

final class CaptureStoreTests: XCTestCase {
    private var root: URL!

    override func setUp() {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("capture-tests-\(UUID().uuidString)", isDirectory: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
    }

    static func record(_ id: String) -> CaptureRecord {
        CaptureRecord(id: id, createdAt: Date(timeIntervalSince1970: 1_800_000_000), audio: nil, audioMs: 1000,
                      app: .init(bundleId: "com.apple.TextEdit"), style: "professional", styleSource: "auto",
                      cleanupMode: "local", runsOn: "mac",
                      build: .init(version: "1.0.5", build: "10", commit: "abc1234", flavor: "developer"),
                      field: .init(before: "empty", endsWithSpace: false, textAfter: false, target: "field"),
                      text: .init(raw: "hello", final: "Hello.", inserted: "Hello."),
                      cleanup: .init(outcome: "used", reason: nil, cleaner: "local", cloudFallback: nil, partsReused: 0, expandedSnippets: 0, skipped: false),
                      timings: .init(sttMs: 1, sttLiveMs: 2, cleanupMs: 3, totalMs: 4, releaseToTextMs: 5),
                      delivery: "typed")
    }

    private func permissions(_ url: URL) -> Int {
        (try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? NSNumber)?.intValue ?? -1
    }

    func testRecordsAreWrittenUserOnly() throws {
        let store = CaptureStore(root: root)
        try store.append(Self.record("a"), day: "2026-11-29")
        XCTAssertEqual(permissions(root), 0o700)
        XCTAssertEqual(permissions(root.appendingPathComponent("2026-11-29")), 0o700)
        XCTAssertEqual(permissions(root.appendingPathComponent("2026-11-29/index.jsonl")), 0o600)
        XCTAssertTrue(FileManager.default.fileExists(atPath: root.appendingPathComponent(".metadata_never_index").path))
        XCTAssertEqual(try root.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)

        // Still user-only after an update rewrites the index.
        try store.update(id: "a", day: "2026-11-29") { $0.flag = "bad" }
        XCTAssertEqual(permissions(root.appendingPathComponent("2026-11-29/index.jsonl")), 0o600)
    }

    func testUpdatesChangeOnlyTheirRecord() throws {
        let store = CaptureStore(root: root)
        try store.append(Self.record("a"), day: "2026-11-29")
        try store.append(Self.record("b"), day: "2026-11-29")
        XCTAssertTrue(try store.update(id: "b", day: "2026-11-29") { $0.flag = "good"; $0.note = "fine" })
        XCTAssertFalse(try store.update(id: "zzz", day: "2026-11-29") { $0.flag = "bad" })
        let records = store.records(day: "2026-11-29")
        XCTAssertEqual(records.map(\.id), ["a", "b"])
        XCTAssertEqual(records.map(\.flag), ["unreviewed", "good"])
        XCTAssertEqual(records[1].note, "fine")
    }

    func testTheIndexIsSnakeCaseJSONLines() throws {
        let store = CaptureStore(root: root)
        try store.append(Self.record("a"), day: "2026-11-29")
        let text = try String(contentsOf: root.appendingPathComponent("2026-11-29/index.jsonl"), encoding: .utf8)
        XCTAssertEqual(text.split(separator: "\n").count, 1)
        let object = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]
        XCTAssertEqual(object?["schema"] as? Int, 1)
        XCTAssertEqual(object?["flag"] as? String, "unreviewed")
        XCTAssertNotNil(object?["audio_ms"])
        XCTAssertEqual((object?["app"] as? [String: Any])?["bundle_id"] as? String, "com.apple.TextEdit")
        XCTAssertNotNil((object?["timings"] as? [String: Any])?["release_to_text_ms"])
    }

    func testAudioIsLosslessFLAC() throws {
        let store = CaptureStore(root: root)
        // A minute of a voice-like signal: a few harmonics with a wobble and some noise.
        var samples = [Float](repeating: 0, count: 16_000 * 60)
        var seed: UInt32 = 1
        for i in samples.indices {
            let t = Float(i) / 16_000
            seed = seed &* 1_664_525 &+ 1_013_904_223
            let noise = (Float(seed >> 8) / Float(1 << 24) - 0.5) * 0.01
            let pitch = 140 + 30 * sin(2 * .pi * 0.7 * t)
            let envelope = 0.5 + 0.5 * sin(2 * .pi * 2.5 * t)
            samples[i] = envelope * 0.3 * (sin(2 * .pi * pitch * t) + 0.5 * sin(4 * .pi * pitch * t) + 0.25 * sin(6 * .pi * pitch * t)) / 1.75 + noise
        }
        let name = try store.saveAudio(samples, id: "a", day: "2026-11-29")
        let url = root.appendingPathComponent("2026-11-29").appendingPathComponent(name)
        XCTAssertEqual(url.pathExtension, "flac")
        XCTAssertEqual(permissions(url), 0o600)

        let file = try AVAudioFile(forReading: url)
        XCTAssertEqual(file.fileFormat.sampleRate, 16_000)
        XCTAssertEqual(file.fileFormat.channelCount, 1)
        XCTAssertEqual(file.length, AVAudioFramePosition(samples.count))
        let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length))!
        try file.read(into: buffer)
        let back = UnsafeBufferPointer(start: buffer.floatChannelData![0], count: Int(buffer.frameLength))
        // 16-bit: nothing lost beyond the rounding to 16 bits.
        let worst = zip(samples, back).map { abs($0 - $1) }.max() ?? 1
        XCTAssertLessThan(worst, 2.0 / 32_768)
        let size = (try FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.intValue ?? 0
        print("capture: one minute of test audio as FLAC is \(size) bytes (raw 16-bit PCM is 1920000)")
        XCTAssertLessThan(size, 1_920_000)
    }

    func testPurgeAndDeleteAll() throws {
        let store = CaptureStore(root: root)
        try store.append(Self.record("old"), day: "2020-01-01")
        try store.append(Self.record("new"), day: CaptureRules.dayName(Date()))
        XCTAssertEqual(store.purge(keepDays: 30), 1)
        XCTAssertEqual(store.dayNames(), [CaptureRules.dayName(Date())])
        try store.deleteAll()
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
    }
}

/// The controller end to end, with the field and focus faked.
final class CaptureControllerTests: XCTestCase {
    private var root: URL!
    private var defaults: UserDefaults!
    private var suite: String!

    override func setUp() {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("capture-tests-\(UUID().uuidString)", isDirectory: true)
        suite = "capture-tests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
        CaptureController.readField = { .init(before: "mid_sentence", endsWithSpace: true, textAfter: false, target: "field") }
        CaptureController.readFocusedRoles = { ("AXTextArea", nil) }
        CaptureController.readFrontmostApp = { nil }
        // A locked screen holds secure input, which would drop every capture.
        CaptureController.readSecureInput = { false }
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
        defaults.removePersistentDomain(forName: suite)
        CaptureController.readSecureInput = { SecureInput.isOn }
    }

    func testSecureInputHeldElsewhereDropsTheCapture() {
        CaptureController.readSecureInput = { true }
        let (c, _) = controller()
        dictate(c, app: "com.apple.Terminal")
        XCTAssertEqual(all.count, 0)
    }

    private func controller() -> (CaptureController, CaptureStore) {
        let store = CaptureStore(root: root)
        return (CaptureController(store: store, settings: CaptureSettings(defaults: defaults)) { _ in }, store)
    }

    private func context(_ app: String) -> Context {
        Context(appId: app, appName: "", windowTitle: "", url: nil, textBefore: "", style: nil, screenNames: ["Brian", "Lowe"])
    }

    private func dictation(_ raw: String, insert: String) -> Dictation {
        Dictation(raw: raw, text: insert.trimmingCharacters(in: .whitespaces), insert: insert, deleteBefore: 0, pressEnter: false, mode: .local,
                  cleaner: "local", fallbackReason: nil, expandedSnippets: 0, skippedCleanup: false, cloudFallback: nil,
                  sttMs: 10, sttLiveMs: 20, cleanupMs: 30, totalMs: 40, partsReused: 0, soundCheck: "", promptTerms: 0, noSpeech: 0)
    }

    private func dictate(_ c: CaptureController, app: String, raw: String = "the build is green", insert: String = " the build is green.") {
        c.dictationStarting(context: context(app))
        c.dictationFinished(dictation(raw, insert: insert), audio: [Float](repeating: 0.01, count: 16_000), context: context(app), released: Date())
        c.waitForWrites()
    }

    private var all: [CaptureRecord] {
        CaptureStore(root: root).dayNames().flatMap { CaptureStore(root: root).records(day: $0) }
    }

    func testADictationIsCapturedWithItsAudio() throws {
        let (c, _) = controller()
        dictate(c, app: "com.apple.Terminal")
        let records = all
        XCTAssertEqual(records.count, 1)
        let r = try XCTUnwrap(records.first)
        XCTAssertEqual(r.app.bundleId, "com.apple.Terminal")
        XCTAssertEqual(r.text.raw, "the build is green")
        XCTAssertEqual(r.text.inserted, " the build is green.")
        XCTAssertEqual(r.cleanup.outcome, "used")
        XCTAssertEqual(r.field.before, "mid_sentence")
        XCTAssertEqual(r.flag, "unreviewed")
        XCTAssertEqual(r.delivery, "not_typed")
        XCTAssertEqual(r.style, "code")
        XCTAssertEqual(r.audioMs, 1000)
        let audio = try XCTUnwrap(r.audio)
        XCTAssertTrue(FileManager.default.fileExists(atPath: root.appendingPathComponent(CaptureRules.dayName(r.createdAt)).appendingPathComponent(audio).path))
    }

    func testNothingIsWrittenForAPasswordField() {
        let (c, _) = controller()
        CaptureController.readFocusedRoles = { ("AXTextField", "AXSecureTextField") }
        dictate(c, app: "com.apple.Safari", raw: "hunter two", insert: "hunter2")
        XCTAssertTrue(all.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path), "not even an empty folder")
    }

    func testNothingIsWrittenWhenFocusMovesToAPasswordFieldWhileTalking() {
        let (c, _) = controller()
        c.dictationStarting(context: context("com.apple.Safari"))
        CaptureController.readFocusedRoles = { ("AXSecureTextField", nil) }
        c.dictationFinished(dictation("hunter two", insert: "hunter2"), audio: [0.01], context: context("com.apple.Safari"), released: Date())
        c.waitForWrites()
        XCTAssertTrue(all.isEmpty)
    }

    func testNothingIsWrittenWhenAnExcludedAppIsInFrontAtTheEnd() {
        let (c, _) = controller()
        c.dictationStarting(context: context("com.apple.TextEdit"))
        CaptureController.readFrontmostApp = { "com.1password.1password" }
        c.dictationFinished(dictation("a secret", insert: "a secret"), audio: [0.01], context: context("com.apple.TextEdit"), released: Date())
        c.waitForWrites()
        XCTAssertTrue(all.isEmpty)
    }

    func testASkippedDictationTakesFlagsAwayFromTheOneBefore() throws {
        let (c, _) = controller()
        dictate(c, app: "com.apple.TextEdit")
        CaptureController.readFocusedRoles = { ("AXSecureTextField", nil) }
        c.dictationStarting(context: context("com.apple.Safari"))
        c.flag("bad")
        c.dictationTyped(" the build is green.", deleteBefore: 0, delivery: "pasted")
        c.noteEdit(before: "the build is green.", after: "the build is red.", secondsAfter: 2)
        c.waitForWrites()
        let r = try XCTUnwrap(all.first)
        XCTAssertEqual(r.flag, "unreviewed")
        XCTAssertNil(r.edit)
        XCTAssertEqual(r.delivery, "not_typed")
    }

    /// The watcher's tracker decides: a fix that held still and was then
    /// sent (the box empties) is the edit, and capture records it as one.
    func testAFixThenReturnIsCapturedAsAnEdit() throws {
        let (c, _) = controller()
        dictate(c, app: "com.tinyspeck.slackmacgap")
        c.dictationTyped(" the build is green.", deleteBefore: 0, delivery: "pasted")
        let typed = Array("the build is green.".utf16)
        var tracker = EditTracker(original: typed, start: 0, end: typed.count)
        let fixed = Array("the build is red.".utf16)
        XCTAssertNil(tracker.look(fixed, at: 1.0))
        XCTAssertNil(tracker.look(fixed, at: 1.5))
        let sent = try XCTUnwrap(tracker.look([], at: 2.0))
        c.noteEdit(before: sent.inserted, after: sent.edited, secondsAfter: sent.secondsAfter)
        c.waitForWrites()
        let r = try XCTUnwrap(all.first)
        XCTAssertEqual(r.edit?.state, "edited")
        XCTAssertEqual(r.edit?.corrected, "the build is red.")
        XCTAssertEqual(r.edit?.secondsAfter, 1.0)
    }

    func testSentAsTypedIsGone() throws {
        let (c, _) = controller()
        dictate(c, app: "com.tinyspeck.slackmacgap")
        c.dictationTyped(" the build is green.", deleteBefore: 0, delivery: "pasted")
        c.noteNoEdit(gone: true)
        c.waitForWrites()
        let r = try XCTUnwrap(all.first)
        XCTAssertEqual(r.edit?.state, "gone")
        XCTAssertEqual(r.edit?.corrected, "the build is green.")
        XCTAssertEqual(r.edit?.after, "")
    }

    func testDeliveryAndCarryingOnAreRecorded() throws {
        let (c, _) = controller()
        dictate(c, app: "com.apple.TextEdit", insert: ", and the tests pass.")
        c.dictationTyped(", and the tests pass.", deleteBefore: 1, delivery: "paste_offering_copy")
        c.waitForWrites()
        var r = try XCTUnwrap(all.first)
        XCTAssertEqual(r.delivery, "paste_offering_copy")
        XCTAssertEqual(r.deleteBefore, 1)
        XCTAssertTrue(r.carriedOn)
        XCTAssertEqual(r.text.typed, ", and the tests pass.")
        XCTAssertEqual(r.screenNames, 2, "a count, never the names")
        let line = try String(contentsOf: root.appendingPathComponent(CaptureRules.dayName(r.createdAt)).appendingPathComponent("index.jsonl"), encoding: .utf8)
        XCTAssertFalse(line.contains("Brian"))

        dictate(c, app: "com.apple.TextEdit")
        c.dictationDelivered("card")
        c.waitForWrites()
        r = try XCTUnwrap(all.last)
        XCTAssertEqual(r.delivery, "card")
        XCTAssertFalse(r.carriedOn)
    }

    func testPausingStopsTheLooks() throws {
        let settings = CaptureSettings(defaults: defaults)
        let store = CaptureStore(root: root)
        let c = CaptureController(store: store, settings: settings) { _ in }
        dictate(c, app: "com.apple.TextEdit")
        c.dictationTyped(" the build is green.", deleteBefore: 0, delivery: "pasted")
        settings.paused = true
        c.noteEdit(before: "the build is green.", after: "the build is red.", secondsAfter: 2)
        c.waitForWrites()
        XCTAssertNil(try XCTUnwrap(all.first).edit)
    }

    func testNothingIsWrittenForAnExcludedApp() {
        let (c, _) = controller()
        dictate(c, app: "com.1password.1password")
        let settings = CaptureSettings(defaults: defaults)
        settings.excludedApps.append("com.example.private")
        let (c2, _) = controller()
        dictate(c2, app: "com.example.private")
        XCTAssertTrue(all.isEmpty)
    }

    func testNothingIsWrittenWhilePaused() {
        let settings = CaptureSettings(defaults: defaults)
        settings.paused = true
        let (c, _) = controller()
        dictate(c, app: "com.apple.TextEdit")
        XCTAssertTrue(all.isEmpty)
    }

    func testTypingFlagsNotesAndEditsUpdateTheRecord() throws {
        let (c, _) = controller()
        dictate(c, app: "com.apple.TextEdit")
        c.dictationTyped(" the build is green.", deleteBefore: 0, delivery: "pasted")
        c.noteEdit(before: "the build is green.", after: "the build is red.", secondsAfter: 2.04)
        c.flag("bad")
        c.waitForWrites()
        let r = try XCTUnwrap(all.first)
        XCTAssertEqual(r.delivery, "pasted")
        XCTAssertEqual(r.flag, "bad")
        XCTAssertEqual(r.edit?.state, "edited")
        XCTAssertEqual(r.edit?.corrected, "the build is red.")
        XCTAssertEqual(r.edit?.secondsAfter, 2.0)
        // One verdict per dictation: a second report for it is ignored.
        c.noteNoEdit(gone: true)
        c.waitForWrites()
        XCTAssertEqual(all.first?.edit?.state, "edited")
    }
}
#endif
