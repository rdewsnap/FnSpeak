// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The audio kept for dictations that didn't come through.
final class KeptAudioTests: XCTestCase {
    private var root: URL!
    private let start = Date(timeIntervalSince1970: 1_790_000_000)

    override func setUp() {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("KeptAudioTests-\(UUID().uuidString)", isDirectory: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
    }

    private func store() -> KeptAudio { KeptAudio(root: root) }
    private func files() -> [String] { ((try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []).filter { $0.hasSuffix(".wav") } }
    private let second = [Float](repeating: 0.25, count: 16_000)

    private func mode(_ url: URL) -> Int? {
        (try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? NSNumber)?.intValue
    }

    func testTheAudioComesBackAfterARelaunch() throws {
        let audio: [Float] = (0..<16_000).map { sin(Float($0) / 20) * 0.5 } + [2, -2]
        let id = KeptAudio.newId(at: start)
        try store().keep(audio, id: id)
        // A new store is what the next launch has.
        let back = try XCTUnwrap(store().audio(id))
        XCTAssertEqual(back.count, audio.count)
        XCTAssertEqual(back[1000], audio[1000], accuracy: 0.001)
        XCTAssertEqual(back.suffix(2).map { $0 }, [1, -1], "clipped, not wrapped round")
        let item = try XCTUnwrap(store().items().first)
        XCTAssertEqual(item.id, id)
        XCTAssertEqual(item.date.timeIntervalSince1970, start.timeIntervalSince1970, accuracy: 0.01)
        XCTAssertEqual(item.seconds, 1, accuracy: 0.01)
    }

    func testOnlyTheOwnerCanReadIt() throws {
        let id = KeptAudio.newId(at: start)
        try store().keep(second, id: id)
        XCTAssertEqual(mode(root), 0o700)
        XCTAssertEqual(mode(root.appendingPathComponent(try XCTUnwrap(files().first))), 0o600)
        // A folder left open to others is closed again.
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: root.path)
        try store().keep(second, id: KeptAudio.newId(at: start))
        XCTAssertEqual(mode(root), 0o700)
    }

    func testItsGoneOnceTheTextIsThere() throws {
        let id = KeptAudio.newId(at: start)
        try store().keep(second, id: id)
        store().remove(id)
        XCTAssertEqual(files(), [])
        XCTAssertNil(store().audio(id))
    }

    func testOnlyTheLastFiveStay() throws {
        let ids = (0..<7).map { KeptAudio.newId(at: start.addingTimeInterval(Double($0))) }
        for id in ids { try store().keep(second, id: id) }
        store().sweep(now: start.addingTimeInterval(10))
        XCTAssertEqual(store().items().map(\.id), Array(ids.suffix(5).reversed()))
    }

    /// The one being worked on isn't a failure yet, so it costs nobody a place.
    func testTheOneInProgressIsLeftAlone() throws {
        let ids = (0..<6).map { KeptAudio.newId(at: start.addingTimeInterval(Double($0))) }
        for id in ids { try store().keep(second, id: id) }
        store().sweep(now: start.addingTimeInterval(10), sparing: [ids[5]])
        XCTAssertEqual(Set(store().items().map(\.id)), Set(ids))
    }

    func testNothingIsKeptPastADay() throws {
        let old = KeptAudio.newId(at: start)
        let newer = KeptAudio.newId(at: start.addingTimeInterval(60))
        try store().keep(second, id: old)
        try store().keep(second, id: newer)
        store().sweep(now: start.addingTimeInterval(24 * 3600 - 1))
        XCTAssertEqual(store().items().map(\.id), [newer, old])
        store().sweep(now: start.addingTimeInterval(24 * 3600 + 1))
        XCTAssertEqual(store().items().map(\.id), [newer])
        // The clock was wrong when it was recorded: no telling how old it is.
        store().sweep(now: start.addingTimeInterval(-25 * 3600))
        XCTAssertEqual(files(), [])
    }

    func testAHalfWrittenFileIsSweptUp() throws {
        try store().keep(second, id: KeptAudio.newId(at: start))
        let stray = root.appendingPathComponent(".half.tmp")
        try Data([1]).write(to: stray)
        store().sweep(now: start)
        XCTAssertFalse(FileManager.default.fileExists(atPath: stray.path))
        XCTAssertEqual(store().items().count, 1)
    }

    func testALeftoverIsOfferedOnceAcrossLaunches() throws {
        XCTAssertNil(store().takeUnoffered())
        let ids = (0..<2).map { KeptAudio.newId(at: start.addingTimeInterval(Double($0))) }
        for id in ids { try store().keep(second, id: id) }
        XCTAssertEqual(store().takeUnoffered()?.id, ids[1])
        XCTAssertNil(store().takeUnoffered())
        // Still there to try from the menu, and to remove.
        XCTAssertEqual(store().items().map(\.id), [ids[1], ids[0]])
        XCTAssertNotNil(store().audio(ids[0]))
        store().remove(ids[0])
        store().remove(ids[1])
        XCTAssertEqual(files(), [])
    }

    func testAFolderThatCantBeWrittenSaysSo() throws {
        try Data().write(to: root)
        XCTAssertThrowsError(try store().keep(second, id: KeptAudio.newId(at: start)))
    }
}

/// What the user is offered after a dictation goes wrong.
final class SafetyNetOfferTests: XCTestCase {
    private typealias Net = DictationSafetyNet

    private func offer(_ failure: Net.Failure, retry: Bool = false) -> Net.Offer { Net.offer(after: failure, wasRetry: retry) }

    func testTheSpeechEngineFailingOffersAnotherTry() {
        XCTAssertEqual(Net.failure(for: FnSpeakError.Dictation("whisper returned -7")), .failed)
        XCTAssertEqual(offer(.failed), .tryAgain)
        XCTAssertEqual(offer(.notReady), .tryAgain)
    }

    func testCloudNotAnsweringOffersAnotherTry() {
        for code in ["offline", "timeout", "host_error", "bad_answer", "pass_refused"] {
            XCTAssertEqual(Net.failure(for: FnSpeakError.NeedsSpeechModel(code)), .needsModel(code))
            XCTAssertEqual(offer(.needsModel(code)), .tryAgain, code)
        }
    }

    /// Trying again can't help until the account or the models change.
    func testAnAccountProblemOffersTheModels() {
        for code in ["not_on_plan", "sign_in_expired", "signed_out", "no_cloud", "no_host"] {
            XCTAssertEqual(offer(.needsModel(code)), .models(code), code)
        }
    }

    func testASecondFailureDoesntAskForever() {
        XCTAssertEqual(offer(.needsModel("offline"), retry: true), .models("offline"))
        XCTAssertEqual(offer(.failed, retry: true), .keptInMenu)
        XCTAssertEqual(offer(.notReady, retry: true), .keptInMenu)
    }

    private let heard = "90/100 frames over 0.0040, 60 voiced (room 0.0010, loudest 0.2000), sound"
    private let quiet = "0/100 frames over 0.0040, 0 voiced (room 0.0001, loudest 0.0002), silent"

    func testTextIsASuccess() {
        XCTAssertEqual(Net.outcome(raw: "Hello.", soundCheck: heard, seconds: 60), .cameThrough)
        // "Scratch that" leaves nothing to type on purpose.
        XCTAssertEqual(Net.outcome(raw: "scratch that", soundCheck: heard, seconds: 60), .cameThrough)
    }

    func testAMinuteOfTalkingWithNothingBackOffersAnotherTry() {
        XCTAssertEqual(Net.outcome(raw: " ", soundCheck: heard, seconds: 60), .nothingBack)
        XCTAssertEqual(offer(.nothingBack), .tryAgain)
        XCTAssertEqual(offer(.nothingBack, retry: true), .noWords)
    }

    func testALongSilenceIsSaidSoAndNotKept() {
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: quiet, seconds: 60), .silent)
    }

    /// A key held by accident isn't a lost dictation.
    func testAShortPressWithNoWordsSaysNothing() {
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: heard, seconds: 1), .cameThrough)
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: quiet, seconds: 1), .cameThrough)
    }

    func testTheWordsOnScreenArePlain() {
        for text in Net.Words.all {
            XCTAssertLessThanOrEqual(text.count, 70, text)
            for jargon in ["error", "engine", "audio", "transcri", "retry", "server", "model"] {
                XCTAssertFalse(text.lowercased().contains(jargon), text)
            }
        }
    }
}

/// Keeping, failing, trying again and discarding, as the app calls them.
final class DictationSafetyNetTests: XCTestCase {
    private var root: URL!
    private var ready = true
    private var asked: [String] = []
    private var models: [String] = []

    override func setUp() {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("SafetyNetTests-\(UUID().uuidString)", isDirectory: true)
        ready = true
        asked = []
        models = []
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
    }

    private func net() -> DictationSafetyNet {
        let net = DictationSafetyNet(store: KeptAudio(root: root))
        net.ask = { [unowned self] heading, _ in asked.append(heading) }
        net.say = { _ in }
        net.showModels = { [unowned self] in models.append($0) }
        net.isFree = { [unowned self] in ready }
        return net
    }

    private let audio = [Float](repeating: 0.25, count: 16_000)
    private var onDisk: Int { KeptAudio(root: root).items().count }

    func testItsOnDiskBeforeAnythingElseHappensAndGoneOnSuccess() {
        let net = net()
        let kept = net.keep(audio)
        net.flush()
        XCTAssertEqual(onDisk, 1)
        XCTAssertTrue(net.waiting.isEmpty, "still being worked on, not failed")
        net.cameThrough(kept)
        net.flush()
        XCTAssertEqual(onDisk, 0)
    }

    func testAFailureKeepsItAndAsks() {
        let net = net()
        let kept = net.keep(audio)
        net.failed(kept, .failed)
        net.flush()
        XCTAssertEqual(onDisk, 1)
        XCTAssertEqual(net.waiting.map(\.id), [kept.id])
        XCTAssertEqual(asked, [DictationSafetyNet.Words.failed])
    }

    func testAnAccountProblemKeepsItAndShowsTheModels() {
        let net = net()
        net.failed(net.keep(audio), .needsModel("not_on_plan"))
        XCTAssertEqual(models, ["not_on_plan"])
        XCTAssertEqual(asked, [])
        XCTAssertEqual(net.waiting.count, 1)
    }

    func testTryingAgainRunsTheSameAudioAndCleansUp() {
        let net = net()
        net.failed(net.keep(audio), .failed)
        let back = expectation(description: "handed back")
        var again: DictationSafetyNet.Kept?
        net.run = { again = $0; back.fulfill() }
        net.tryAgain(net.waiting[0])
        wait(for: [back], timeout: 5)
        XCTAssertEqual(again?.audio.count, audio.count)
        XCTAssertEqual(again?.isRetry, true)
        XCTAssertTrue(net.waiting.isEmpty, "can't be started twice")
        net.cameThrough(again!)
        net.flush()
        XCTAssertEqual(onDisk, 0)
    }

    func testASecondTryThatFailsKeepsItInTheMenu() {
        let net = net()
        net.failed(net.keep(audio), .failed)
        let back = expectation(description: "handed back")
        net.run = { kept in net.failed(kept, .failed); back.fulfill() }
        net.tryAgain(net.waiting[0])
        wait(for: [back], timeout: 5)
        net.flush()
        XCTAssertEqual(asked.count, 1)
        XCTAssertEqual(net.waiting.count, 1)
        XCTAssertEqual(onDisk, 1)
    }

    /// The disk is full, or the folder is broken: the app still has it.
    func testItCanBeTriedAgainWithoutTheFile() throws {
        try Data().write(to: root)
        let net = net()
        net.failed(net.keep(audio), .failed)
        let back = expectation(description: "handed back")
        net.run = { XCTAssertEqual($0.audio.count, 16_000); back.fulfill() }
        net.tryAgain(net.waiting[0])
        wait(for: [back], timeout: 5)
    }

    func testOnlyFiveWait() {
        let net = net()
        var kept: [DictationSafetyNet.Kept] = []
        for _ in 0..<7 {
            kept.append(net.keep(audio))
            net.failed(kept.last!, .failed)
            usleep(3_000)
        }
        net.flush()
        XCTAssertEqual(net.waiting.map(\.id), kept.suffix(5).reversed().map(\.id))
        XCTAssertEqual(onDisk, 5)
    }

    func testDiscardTakesTheFilesToo() {
        let net = net()
        net.failed(net.keep(audio), .failed)
        let inProgress = net.keep(audio)
        net.discardAll()
        net.flush()
        XCTAssertTrue(net.waiting.isEmpty)
        XCTAssertEqual(KeptAudio(root: root).items().map(\.id), [inProgress.id], "the one being worked on isn't discarded")
    }

    /// The app crashed or was quit before the text was there.
    func testTheNextLaunchOffersItOnce() {
        let before = net()
        _ = before.keep(audio)
        before.flush()
        for expected in [1, 0] {
            asked = []
            let launched = net()
            launched.start()
            launched.flush()
            spin()
            XCTAssertEqual(launched.waiting.count, 1)
            XCTAssertEqual(asked.count, expected)
        }
    }

    func testQuittingWhileTalkingKeepsWhatWasSaid() {
        let net = net()
        net.quitting(with: audio)
        XCTAssertEqual(onDisk, 1)
        net.quitting(with: [0, 0, 0])
        XCTAssertEqual(onDisk, 1)
    }

    /// A new dictation is never interrupted by a question about the last.
    func testItWaitsUntilNobodyIsTalking() {
        ready = false
        let net = net()
        net.askAgainAfter = 0.05
        net.failed(net.keep(audio), .failed)
        XCTAssertEqual(asked, [])
        ready = true
        spin(0.3)
        XCTAssertEqual(asked.count, 1)
    }

    func testItDoesntAskAboutOneThatsBeenDiscarded() {
        ready = false
        let net = net()
        net.askAgainAfter = 0.05
        net.failed(net.keep(audio), .failed)
        net.discardAll()
        ready = true
        spin(0.3)
        XCTAssertEqual(asked, [])
    }

    private func spin(_ seconds: TimeInterval = 0.2) {
        RunLoop.main.run(until: Date().addingTimeInterval(seconds))
    }
}
