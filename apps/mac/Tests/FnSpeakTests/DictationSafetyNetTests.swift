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
    private func files() -> [String] { ((try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []).filter { $0.hasSuffix(".kept") } }
    private let second = [Float](repeating: 0.25, count: 16_000)
    private let here = KeptAudio.Origin(place: .onThisMac)

    private func mode(_ url: URL) -> Int? {
        (try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? NSNumber)?.intValue
    }

    func testTheAudioComesBackAfterARelaunch() throws {
        let audio: [Float] = (0..<16_000).map { sin(Float($0) / 20) * 0.5 } + [2, -2]
        let id = KeptAudio.newId(at: start)
        try store().keep(audio, id: id, origin: here)
        // A new store is what the next launch has.
        let back = try XCTUnwrap(store().read(id)).audio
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
        try store().keep(second, id: id, origin: here)
        XCTAssertEqual(mode(root), 0o700)
        XCTAssertEqual(mode(root.appendingPathComponent(try XCTUnwrap(files().first))), 0o600)
        // A folder left open to others is closed again.
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: root.path)
        try store().keep(second, id: KeptAudio.newId(at: start), origin: here)
        XCTAssertEqual(mode(root), 0o700)
    }

    func testItsGoneOnceTheTextIsThere() throws {
        let id = KeptAudio.newId(at: start)
        try store().keep(second, id: id, origin: here)
        store().remove(id)
        XCTAssertEqual(files(), [])
        XCTAssertNil(store().read(id))
    }

    func testOnlyTheLastFiveStay() throws {
        let ids = (0..<7).map { KeptAudio.newId(at: start.addingTimeInterval(Double($0))) }
        for id in ids { try store().keep(second, id: id, origin: here) }
        store().sweep(now: start.addingTimeInterval(10))
        XCTAssertEqual(store().items().map(\.id), Array(ids.suffix(5).reversed()))
    }

    /// The one being worked on isn't a failure yet, so it costs nobody a place.
    func testTheOneInProgressIsLeftAlone() throws {
        let ids = (0..<6).map { KeptAudio.newId(at: start.addingTimeInterval(Double($0))) }
        for id in ids { try store().keep(second, id: id, origin: here) }
        store().sweep(now: start.addingTimeInterval(10), sparing: [ids[5]])
        XCTAssertEqual(Set(store().items().map(\.id)), Set(ids))
    }

    func testNothingIsKeptPastADay() throws {
        let old = KeptAudio.newId(at: start)
        let newer = KeptAudio.newId(at: start.addingTimeInterval(60))
        try store().keep(second, id: old, origin: here)
        try store().keep(second, id: newer, origin: here)
        store().sweep(now: start.addingTimeInterval(24 * 3600 - 1))
        XCTAssertEqual(store().items().map(\.id), [newer, old])
        store().sweep(now: start.addingTimeInterval(24 * 3600 + 1))
        XCTAssertEqual(store().items().map(\.id), [newer])
        // The clock was wrong when it was recorded: no telling how old it is.
        store().sweep(now: start.addingTimeInterval(-25 * 3600))
        XCTAssertEqual(files(), [])
    }

    func testAHalfWrittenFileIsSweptUp() throws {
        try store().keep(second, id: KeptAudio.newId(at: start), origin: here)
        let stray = root.appendingPathComponent(".half.tmp")
        try Data([1]).write(to: stray)
        store().sweep(now: start)
        XCTAssertFalse(FileManager.default.fileExists(atPath: stray.path))
        XCTAssertEqual(store().items().count, 1)
    }

    func testALeftoverIsOfferedOnceAcrossLaunches() throws {
        XCTAssertNil(store().takeUnoffered())
        let ids = (0..<2).map { KeptAudio.newId(at: start.addingTimeInterval(Double($0))) }
        for id in ids { try store().keep(second, id: id, origin: here) }
        XCTAssertEqual(store().takeUnoffered()?.id, ids[1])
        XCTAssertNil(store().takeUnoffered())
        // Still there to try from the menu, and to remove.
        XCTAssertEqual(store().items().map(\.id), [ids[1], ids[0]])
        XCTAssertNotNil(store().read(ids[0]))
        store().remove(ids[0])
        store().remove(ids[1])
        XCTAssertEqual(files(), [])
    }

    func testItRemembersHowAndWhereItWasMade() throws {
        for origin in [KeptAudio.Origin(place: .cloud, appId: "com.example.mail"), .init(place: .onThisMac), .init(place: .ownModel, appId: "x")] {
            let id = KeptAudio.newId(at: start)
            try store().keep(second, id: id, origin: origin)
            XCTAssertEqual(store().read(id)?.origin, origin)
        }
    }

    func testOneAlreadyAskedAboutIsntOfferedAgain() throws {
        let id = KeptAudio.newId(at: start)
        try store().keep(second, id: id, origin: here)
        store().markOffered(id)
        XCTAssertNil(store().takeUnoffered())
        XCTAssertEqual(store().items().map(\.offered), [true])
        XCTAssertNotNil(store().read(id))
    }

    // MARK: - Files that aren't right

    private func damaged(_ change: (inout Data) -> Void) throws -> String {
        let id = KeptAudio.newId(at: start)
        try store().keep(second, id: id, origin: here)
        let url = root.appendingPathComponent("\(id).kept")
        var data = try Data(contentsOf: url)
        change(&data)
        try data.write(to: url)
        return id
    }

    func testOnlyAWholeFileOfOursIsRead() throws {
        let changes: [(String, (inout Data) -> Void)] = [
            ("cut short", { $0.removeLast(10) }),
            ("cut short by an odd byte", { $0.removeLast(1) }),
            ("too long", { $0.append(Data(count: 500)) }),
            ("not ours", { $0[0] = 0x58 }),
            ("a later version", { $0[4] = 9 }),
            ("wrong number of samples", { $0[8] ^= 1 }),
            ("a note longer than the file", { $0[15] = 0x7F }),
            ("a note that isn't one", { $0[16] = 0x58 }),
            ("only the header", { $0 = $0.prefix(16) }),
            ("nothing", { $0 = Data() }),
            ("noise", { $0 = Data(repeating: 0x41, count: 50_000) }),
        ]
        for (what, change) in changes {
            let id = try damaged(change)
            XCTAssertNil(store().read(id), what)
            XCTAssertFalse(store().items().contains { $0.id == id }, what)
            store().sweep(now: start)
            XCTAssertEqual(files(), [], what)
        }
    }

    func testAFileWithNoDateInItsNameIsSweptUp() throws {
        let id = try damaged { _ in }
        try FileManager.default.moveItem(at: root.appendingPathComponent("\(id).kept"), to: root.appendingPathComponent("holiday.kept"))
        store().sweep(now: start)
        XCTAssertEqual(files(), [])
    }

    func testAFolderThatCantBeWrittenSaysSo() throws {
        try Data().write(to: root)
        XCTAssertThrowsError(try store().keep(second, id: KeptAudio.newId(at: start), origin: here))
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
        // No words again: not asked about a second time, but not thrown away.
        XCTAssertEqual(offer(.nothingBack, retry: true), .noWords)
    }

    func testALongSilenceIsSaidSoAndNotKept() {
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: quiet, seconds: 60), .silent)
    }

    /// A key held by accident isn't a lost dictation.
    func testAShortPressWithNoWordsSaysNothing() {
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: heard, seconds: 0.9), .cameThrough)
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: quiet, seconds: 2), .cameThrough)
    }

    func testAnySecondOfTalkingWithNothingBackIsKept() {
        for seconds in [1, 2, 2.9, 3] {
            XCTAssertEqual(Net.outcome(raw: "", soundCheck: heard, seconds: seconds), .nothingBack)
        }
        // Nobody measured it, so it might be speech.
        XCTAssertEqual(Net.outcome(raw: "", soundCheck: "", seconds: 2), .nothingBack)
    }

    func testOneMadeHereSaysPlainlyWhatItNeeds() {
        XCTAssertEqual(offer(.needsModel(OfflineModels.keptHereCode), retry: true), .models(OfflineModels.keptHereCode))
        XCTAssertEqual(OfflineModels.message(for: OfflineModels.keptHereCode), "That one stays on this Mac. Download the models to try it again.")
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
    private var said: [Overlay.State] = []
    private var cards: [String] = []
    private var remembered: [String] = []
    private var around = DictationSafetyNet.Surroundings()
    private let origin = KeptAudio.Origin(place: .onThisMac, appId: "com.example.notes")

    override func setUp() {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("SafetyNetTests-\(UUID().uuidString)", isDirectory: true)
        ready = true
        asked = []
        models = []
        said = []
        cards = []
        remembered = []
        around = .init()
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
    }

    private func net(queue: DispatchQueue? = nil) -> DictationSafetyNet {
        let net = queue.map { DictationSafetyNet(store: KeptAudio(root: root), queue: $0) } ?? DictationSafetyNet(store: KeptAudio(root: root))
        net.ask = { [unowned self] heading, _ in asked.append(heading) }
        net.say = { [unowned self] in said.append($0) }
        net.showText = { [unowned self] in cards.append($0) }
        net.remember = { [unowned self] in remembered.append($0) }
        net.surroundings = { [unowned self] in around }
        net.showModels = { [unowned self] in models.append($0) }
        net.isFree = { [unowned self] in ready }
        return net
    }

    private let audio = [Float](repeating: 0.25, count: 16_000)
    /// A dictation recorded from start to stop.
    private func keep(_ net: DictationSafetyNet) -> DictationSafetyNet.Kept {
        net.dictationStarted(origin)
        return net.keep(audio)!
    }

    private var onDisk: Int { KeptAudio(root: root).items().count }

    func testItsOnDiskBeforeAnythingElseHappensAndGoneOnSuccess() {
        let net = net()
        let kept = keep(net)
        net.flush()
        XCTAssertEqual(onDisk, 1)
        XCTAssertTrue(net.waiting.isEmpty, "still being worked on, not failed")
        net.cameThrough(kept)
        net.flush()
        XCTAssertEqual(onDisk, 0)
    }

    func testAFailureKeepsItAndAsks() {
        let net = net()
        let kept = keep(net)
        net.failed(kept, .failed)
        net.flush()
        XCTAssertEqual(onDisk, 1)
        XCTAssertEqual(net.waiting.map(\.id), [kept.id])
        XCTAssertEqual(asked, [DictationSafetyNet.Words.failed])
    }

    func testAnAccountProblemKeepsItAndShowsTheModels() {
        let net = net()
        net.failed(keep(net), .needsModel("not_on_plan"))
        XCTAssertEqual(models, ["not_on_plan"])
        XCTAssertEqual(asked, [])
        XCTAssertEqual(net.waiting.count, 1)
    }

    func testTryingAgainRunsTheSameAudioAndCleansUp() {
        let net = net()
        net.failed(keep(net), .failed)
        let back = expectation(description: "handed back")
        var again: DictationSafetyNet.Kept?
        net.run = { again = $0; back.fulfill() }
        net.tryAgain(net.waiting[0])
        wait(for: [back], timeout: 5)
        XCTAssertEqual(again?.audio.count, audio.count)
        XCTAssertEqual(again?.isRetry, true)
        XCTAssertEqual(again?.origin, origin)
        XCTAssertTrue(net.waiting.isEmpty, "can't be started twice")
        net.cameThrough(again!)
        net.flush()
        XCTAssertEqual(onDisk, 0)
    }

    func testASecondTryThatFailsKeepsItInTheMenu() {
        let net = net()
        net.failed(keep(net), .failed)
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
        net.failed(keep(net), .failed)
        let back = expectation(description: "handed back")
        net.run = { XCTAssertEqual($0.audio.count, 16_000); back.fulfill() }
        net.tryAgain(net.waiting[0])
        wait(for: [back], timeout: 5)
    }

    func testOnlyFiveWait() {
        let net = net()
        var kept: [DictationSafetyNet.Kept] = []
        for _ in 0..<7 {
            kept.append(keep(net))
            net.failed(kept.last!, .failed)
            usleep(3_000)
        }
        net.flush()
        XCTAssertEqual(net.waiting.map(\.id), kept.suffix(5).reversed().map(\.id))
        XCTAssertEqual(onDisk, 5)
    }

    func testDiscardTakesTheFilesToo() {
        let net = net()
        net.failed(keep(net), .failed)
        let inProgress = keep(net)
        net.discardAll()
        net.flush()
        XCTAssertTrue(net.waiting.isEmpty)
        XCTAssertEqual(KeptAudio(root: root).items().map(\.id), [inProgress.id], "the one being worked on isn't discarded")
    }

    /// The app crashed or was quit before the text was there.
    func testTheNextLaunchOffersItOnce() {
        let before = net()
        _ = keep(before)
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
        net.dictationStarted(origin)
        net.quitting(with: audio)
        XCTAssertEqual(onDisk, 1)
        net.dictationStarted(origin)
        net.quitting(with: [0, 0, 0])
        XCTAssertEqual(onDisk, 1)
    }

    /// A new dictation is never interrupted by a question about the last.
    func testItWaitsUntilNobodyIsTalking() {
        ready = false
        let net = net()
        net.askAgainAfter = 0.05
        net.failed(keep(net), .failed)
        XCTAssertEqual(asked, [])
        ready = true
        spin(0.3)
        XCTAssertEqual(asked.count, 1)
    }

    func testItDoesntAskAboutOneThatsBeenDiscarded() {
        ready = false
        let net = net()
        net.askAgainAfter = 0.05
        net.failed(keep(net), .failed)
        net.discardAll()
        ready = true
        spin(0.3)
        XCTAssertEqual(asked, [])
    }

    // MARK: - The text of one tried again

    private let sound = "90/100 frames over 0.0040, 60 voiced (room 0.0010, loudest 0.2000), sound"

    /// Fail one, try it again and answer with `heard`.
    private func retry(_ net: DictationSafetyNet, _ heard: Result<DictationSafetyNet.Heard, Error>, during: () -> Void = {}) -> DictationSafetyNet.Kept {
        let kept = keep(net)
        net.failed(kept, .failed)
        var again: DictationSafetyNet.Kept?
        let back = expectation(description: "handed back")
        net.run = { again = $0; back.fulfill() }
        net.tryAgain(net.waiting[0])
        wait(for: [back], timeout: 5)
        said = []
        during()
        net.retried(again!, heard)
        net.flush()
        return again!
    }

    private func words(_ text: String) -> Result<DictationSafetyNet.Heard, Error> {
        .success(.init(raw: text, soundCheck: sound, text: text, insert: " \(text) "))
    }

    func testOneTriedAgainGoesOnTheCardAndInTheRecentsOnly() {
        let net = net()
        _ = retry(net, words("Hello there."))
        XCTAssertEqual(cards, ["Hello there."])
        XCTAssertEqual(remembered, ["Hello there."])
        XCTAssertEqual(onDisk, 0)
    }

    /// The card takes over the clipboard and the pill, so it waits.
    func testTheCardWaitsForANewDictationToEnd() {
        let net = net()
        net.askAgainAfter = 0.05
        _ = retry(net, words("Hello there.")) { ready = false }
        spin(0.3)
        XCTAssertEqual(cards, [])
        XCTAssertEqual(said, [])
        XCTAssertEqual(remembered, ["Hello there."], "safe in the list meanwhile")
        ready = true
        spin(0.5)
        XCTAssertEqual(cards, ["Hello there."])
    }

    func testOneTriedAgainThatFailsSaysNothingOverANewDictation() {
        let net = net()
        net.askAgainAfter = 0.05
        _ = retry(net, .failure(FnSpeakError.Dictation("no"))) { ready = false }
        spin(0.3)
        XCTAssertEqual(said, [])
        XCTAssertEqual(net.waiting.count, 1)
        ready = true
        spin(0.5)
        XCTAssertEqual(said, [.error(DictationSafetyNet.Words.stillFailed)])
    }

    func testOnlySendItShowsNoCard() {
        let net = net()
        _ = retry(net, .success(.init(raw: "send it", soundCheck: sound, text: "", insert: "")))
        XCTAssertEqual(cards, [])
        XCTAssertEqual(said, [.hidden])
        XCTAssertEqual(onDisk, 0)
    }

    func testANeutralPlaceKnowsOnlyTheFirstApp() {
        let place = DictationSafetyNet.neutralContext(.init(place: .cloud, appId: "com.example.unheard-of"))
        XCTAssertEqual(place, Context(appId: "com.example.unheard-of", appName: "", windowTitle: "", url: nil, textBefore: ""))
        XCTAssertEqual(DictationSafetyNet.neutralContext(.init(place: .cloud)).appId, "")
        // The style picked for the app it was made in.
        let mail = DictationSafetyNet.neutralContext(.init(place: .cloud, appId: "com.apple.mail"))
        XCTAssertEqual(mail.style, Preferences.shared.writingStyle(forApp: "com.apple.mail"))
    }

    // MARK: - Not while dictating

    func testItCantBeTriedAgainWhileDictating() {
        let net = net()
        net.failed(keep(net), .failed)
        ready = false
        net.run = { _ in XCTFail("started") }
        net.tryAgain(net.waiting[0])
        net.flush()
        ready = true
        spin(0.3)
        XCTAssertEqual(net.waiting.count, 1, "nothing queued up for later either")
    }

    func testADictationStartedMeanwhileWins() {
        let net = net()
        net.failed(keep(net), .failed)
        net.run = { _ in XCTFail("started") }
        net.tryAgain(net.waiting[0])
        ready = false
        spin(0.3)
        XCTAssertEqual(net.waiting.count, 1)
        XCTAssertEqual(onDisk, 1)
    }

    func testTheMenuCantStartOneWhileDictating() {
        let net = net()
        net.failed(keep(net), .failed)
        func entry() -> NSMenuItem {
            let menu = NSMenu()
            net.addMenuItems(to: menu)
            return menu.items[0].submenu!.items[0]
        }
        XCTAssertNotNil(entry().action)
        ready = false
        XCTAssertNil(entry().action)
    }

    // MARK: - Audio that's never kept

    func testNothingPrivateIsWritten() {
        let places: [DictationSafetyNet.Surroundings] = [
            .init(secureInput: true), .init(passwordField: true), .init(excludedApp: true), .init(meetingMic: true),
        ]
        for place in places {
            for atStart in [true, false] {
                let net = net()
                around = atStart ? place : .init()
                net.dictationStarted(origin)
                around = atStart ? .init() : place
                XCTAssertNil(net.keep(audio), "\(place)")
                net.flush()
                // Quitting part-way through, too.
                around = atStart ? place : .init()
                net.dictationStarted(origin)
                around = atStart ? .init() : place
                net.quitting(with: audio)
                XCTAssertFalse(FileManager.default.fileExists(atPath: root.path), "\(place)")
            }
        }
    }

    func testTheAppsWordOnPasswordsIsTaken() {
        let net = net()
        net.dictationStarted(origin, secure: true)
        XCTAssertNil(net.keep(audio), "private from the start")
        net.dictationStarted(origin)
        net.dictationIsPrivate()
        XCTAssertNil(net.keep(audio), "found private while talking")
        net.dictationStarted(origin)
        net.dictationIsPrivate()
        net.quitting(with: audio)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
    }

    func testAnUnsureStartFoundOrdinaryIsKeptForATry() {
        let net = net()
        net.dictationStarted(origin, secure: true)
        net.dictationIsOrdinary()
        XCTAssertNotNil(net.keep(audio))
    }

    func testARecordingNobodySawStartIsntKept() {
        let net = net()
        XCTAssertNil(net.keep(audio))
        _ = keep(net)
        XCTAssertNil(net.keep(audio), "one start, one recording")
    }

    func testAPasswordFieldIsKnownByEitherName() {
        XCTAssertTrue(ContextReader.isPassword(role: "AXSecureTextField", subrole: nil))
        XCTAssertTrue(ContextReader.isPassword(role: "AXTextField", subrole: "AXSecureTextField"))
        XCTAssertFalse(ContextReader.isPassword(role: "AXTextField", subrole: "AXSearchField"))
        XCTAssertFalse(ContextReader.isPassword(role: nil, subrole: nil))
    }

    // MARK: - A day, at most

    /// One that was tried again and is past its day by the time that ends.
    func testADayIsUpWhenTheTryEnds() throws {
        let net = net()
        let old = KeptAudio.newId(at: Date().addingTimeInterval(-KeptAudio.maxAge - 1))
        try KeptAudio(root: root).keep(audio, id: old, origin: origin)
        net.failed(.init(id: old, audio: audio, origin: origin, isRetry: true), .failed)
        net.flush()
        XCTAssertEqual(net.waiting.count, 0)
        XCTAssertEqual(onDisk, 0)
        XCTAssertEqual(said, [.error(DictationSafetyNet.Words.failed)], "it isn't in the menu any more")
    }

    func testADayIsUpWhenATryIsPutBack() throws {
        let net = net()
        let old = KeptAudio.newId(at: Date().addingTimeInterval(-KeptAudio.maxAge - 1))
        try KeptAudio(root: root).keep(audio, id: old, origin: origin)
        net.putBack(.init(id: old, audio: audio, origin: origin, isRetry: true))
        net.flush()
        XCTAssertEqual(onDisk, 0)
    }

    func testOneThatCantBeReadIsDeletedAtOnce() throws {
        let net = net()
        let kept = keep(net)
        net.failed(kept, .failed)
        net.flush()
        let url = root.appendingPathComponent("\(kept.id).kept")
        let file = try FileManager.default.contentsOfDirectory(atPath: root.path).first { $0.hasSuffix(".kept") }
        try Data([1, 2, 3]).write(to: root.appendingPathComponent(try XCTUnwrap(file)))
        net.tryAgain(net.waiting[0])
        net.flush()
        spin()
        XCTAssertEqual(said, [.message(DictationSafetyNet.Words.gone)])
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: root.path).filter { $0.hasSuffix(".kept") }, [])
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    // MARK: - No words

    func testTwoSecondsOfTalkingWithNothingBackIsKept() {
        let net = net()
        net.dictationStarted(origin)
        let kept = net.keep(audio + audio)!
        XCTAssertFalse(net.finished(kept, raw: "", soundCheck: sound))
        net.flush()
        XCTAssertEqual(onDisk, 1)
        XCTAssertEqual(asked, [DictationSafetyNet.Words.failed])
    }

    func testNoWordsASecondTimeKeepsItWithoutAsking() {
        var first = net()
        _ = retry(first, words(""))
        XCTAssertEqual(onDisk, 1)
        XCTAssertEqual(first.waiting.count, 1)
        XCTAssertEqual(said, [.message(DictationSafetyNet.Words.noWords)])
        XCTAssertEqual(asked.count, 1)
        first.modelsArrived()
        XCTAssertEqual(asked.count, 1)
        // Nor does the next launch.
        first = net()
        first.start()
        first.flush()
        spin()
        XCTAssertEqual(asked.count, 1)
        XCTAssertEqual(first.waiting.count, 1, "still in the menu")
        first.discardAll()
        first.flush()
        XCTAssertEqual(onDisk, 0)
    }

    /// Asked while the app was running, and not answered.
    func testTheNextLaunchDoesntAskASecondTime() {
        let before = net()
        before.failed(keep(before), .failed)
        before.flush()
        XCTAssertEqual(asked.count, 1)
        let launched = net()
        launched.start()
        launched.flush()
        spin()
        XCTAssertEqual(asked.count, 1)
        XCTAssertEqual(launched.waiting.count, 1)
    }

    func testTheModelsArrivingAsksAboutOneThatNeededThem() {
        let net = net()
        net.failed(keep(net), .needsModel("no_cloud"))
        XCTAssertEqual(asked, [])
        net.modelsArrived()
        XCTAssertEqual(asked, [DictationSafetyNet.Words.lastTime])
    }

    // MARK: - Text that beats the disk

    func testSuccessBeforeTheWriteLeavesNothingBehind() {
        let queue = DispatchQueue(label: "test")
        let net = net(queue: queue)
        queue.suspend()
        let kept = keep(net)
        net.cameThrough(kept)
        queue.resume()
        net.flush()
        XCTAssertEqual(onDisk, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path), "the write was called off")
    }

    func testSuccessDuringTheWriteLeavesNothingBehind() {
        let queue = DispatchQueue(label: "test")
        let net = net(queue: queue)
        // The write has begun: it can't be called off, so the delete follows it.
        let kept = keep(net)
        queue.sync {}
        queue.suspend()
        net.cameThrough(kept)
        XCTAssertEqual(onDisk, 1)
        queue.resume()
        net.flush()
        XCTAssertEqual(onDisk, 0)
    }

    private func spin(_ seconds: TimeInterval = 0.2) {
        RunLoop.main.run(until: Date().addingTimeInterval(seconds))
    }
}

/// A dictation made on this Mac is never sent anywhere when it's tried again.
final class RetryStaysHereTests: XCTestCase {
    private typealias Place = KeptAudio.Place

    func testOnlyOneMadeOnCloudGoesToCloud() {
        XCTAssertTrue(EngineController.mayUseCloud(recorded: .cloud))
        XCTAssertFalse(EngineController.mayUseCloud(recorded: .onThisMac))
        XCTAssertFalse(EngineController.mayUseCloud(recorded: .ownModel))
    }

    /// The words go to a server for cleanup only if they'd have gone there anyway.
    func testTheWordsStayHereToo() {
        for recorded in [Place.onThisMac, .ownModel, .cloud] {
            for now in [Place.onThisMac, .ownModel, .cloud] {
                XCTAssertEqual(EngineController.rulesOnly(recorded: recorded, now: now), now != .onThisMac && now != recorded, "\(recorded) \(now)")
            }
        }
    }

    /// A Cloud recording tried again after moving to Local, with no model
    /// here: refused with the Local download, never a sign-in. With Cloud
    /// still on, or a model here, it goes as a new dictation would.
    func testACloudRecordingRetriedOnLocalNeedsTheLocalModels() {
        typealias Place = KeptAudio.Place
        XCTAssertEqual(EngineController.retryRoute(recorded: .cloud, now: .onThisMac, noModel: true, usesCloud: false),
                       .refuse(OfflineModels.noModelCode))
        XCTAssertEqual(EngineController.retryRoute(recorded: .cloud, now: .onThisMac, noModel: true, usesCloud: true),
                       .refuse(OfflineModels.noCloudCode))
        XCTAssertEqual(EngineController.retryRoute(recorded: .cloud, now: .onThisMac, noModel: false, usesCloud: false), .dictate)
        XCTAssertEqual(EngineController.retryRoute(recorded: .cloud, now: .cloud, noModel: true, usesCloud: true), .dictate)
        // Made on this Mac: only here, and with no model it says so.
        XCTAssertEqual(EngineController.retryRoute(recorded: .onThisMac, now: .cloud, noModel: true, usesCloud: true),
                       .refuse(OfflineModels.keptHereCode))
        XCTAssertEqual(EngineController.retryRoute(recorded: .onThisMac, now: .onThisMac, noModel: false, usesCloud: false), .onThisMac)
    }

    /// The real engine, set up for FnSpeak Cloud with nothing listening and
    /// no speech model here: the reason it gives says whether it tried.
    func testTheEngineDoesntTryCloud() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("RetryStaysHere-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let cleanup = CloudConfig(provider: .fnSpeak(baseUrl: "http://127.0.0.1:9/v1"), apiKey: "test", model: "fnspeak", lightModel: nil)
        let engine = try FnSpeakEngine(config: EngineConfig(dataDir: dir.path, speech: .cloudOnly, mode: .cloud, local: nil, cloud: cleanup, speakerModel: nil))
        let host = CloudDictation(serverUrl: "http://127.0.0.1:9", token: "test")
        try engine.setCloudDictation(cloud: host)
        // Bursts over quiet, so the silence check lets it through.
        var audio = [Float](repeating: 0.0001, count: 32_000)
        for i in 0..<32_000 where (i / 4_000) % 2 == 0 { audio[i] = sin(Float(i) / 10) * 0.3 }
        let context = DictationSafetyNet.neutralContext(.init(place: .onThisMac))
        func reason() -> String? {
            do { _ = try engine.dictate(audio: audio, context: context) } catch FnSpeakError.NeedsSpeechModel(let code) { return code } catch { return "\(error)" }
            return nil
        }
        let tried = reason()
        XCTAssertNotNil(tried)
        XCTAssertNotEqual(tried, OfflineModels.noCloudCode, "set up for Cloud, it tries")
        for rulesOnly in [true, false] {
            let here = try EngineController.onThisMac(engine, rulesOnly: rulesOnly, backTo: (.cloud, nil, cleanup, host)) { reason() }
            XCTAssertEqual(here, OfflineModels.noCloudCode, "no Cloud to try")
            XCTAssertEqual(reason(), tried, "put back afterwards")
        }
        engine.shutdown()
    }
}
