// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// FnSpeak Cloud with no models on this Mac: what the engine loads, when a
/// dictation is stopped, what the pill says, the one install, and the move
/// off Parakeet. See docs/cloud-only.md.
final class OfflineModelsTests: XCTestCase {
    private let whisper = URL(fileURLWithPath: "/models/ggml-large-v3-turbo-q5_0.bin")

    func testCloudStartsWithNoSpeechModel() throws {
        guard case .cloudOnly = OfflineModels.speech(whisper: nil, usesCloud: true) else {
            return XCTFail("Cloud with nothing downloaded should start with no speech model")
        }
    }

    func testWhisperIsUsedWheneverItIsHere() throws {
        for cloud in [true, false] {
            guard case .whisper(let path) = OfflineModels.speech(whisper: whisper, usesCloud: cloud) else {
                return XCTFail("Whisper on disk should be loaded")
            }
            XCTAssertEqual(path, whisper.path)
        }
    }

    /// Local with no speech model still starts, so notes, history and
    /// settings work; dictation is refused until the models are here.
    func testLocalWithoutWhisperStartsWithNoSpeechModel() throws {
        guard case .cloudOnly = OfflineModels.speech(whisper: nil, usesCloud: false) else {
            return XCTFail("Local with nothing downloaded should start with no speech model")
        }
    }

    func testOnlyAMacWithNeitherModelNorAccountIsStoppedAtKeyDown() {
        XCTAssertEqual(OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: false), "no_cloud")
        XCTAssertNil(OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: true))
        XCTAssertNil(OfflineModels.blocked(hasLocalSpeech: true, cloudSignedIn: false))
    }

    /// Off FnSpeak Cloud the pill only asks for the models, not a sign-in.
    func testLocalWithNoModelIsToldToDownloadThem() {
        let code = OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: false, usesCloud: false)
        XCTAssertEqual(code, OfflineModels.noModelCode)
        XCTAssertEqual(OfflineModels.message(for: OfflineModels.noModelCode), "Download the models to dictate on this Mac.")
        XCTAssertNil(OfflineModels.blocked(hasLocalSpeech: true, cloudSignedIn: false, usesCloud: false))
    }

    /// Settings, the menu and the pill offer what Home offers on Local, and
    /// the offline backup on Cloud.
    func testDownloadButtonsOfferWhatTheSetupNeeds() {
        let none: (ModelDownloader.Item) -> Bool = { _ in false }
        for mode in ["local", "filterOnly", "raw", "ownModel"] {
            XCTAssertEqual(OfflineModels.forThisSetup(usesCloud: false, mode: mode, stored: "whisper", isPresent: none),
                           OfflineModels.setupNeeds(usesCloud: false, mode: mode, stored: "whisper", isPresent: none), mode)
        }
        XCTAssertEqual(OfflineModels.forThisSetup(usesCloud: true, mode: "local", stored: "whisper", isPresent: none), OfflineModels.backup)
    }

    func testOnlyLocalWithNoModelNeedsTheModels() {
        XCTAssertTrue(OfflineModels.needsModels(hasLocalSpeech: false, usesCloud: false))
        XCTAssertFalse(OfflineModels.needsModels(hasLocalSpeech: false, usesCloud: true))
        XCTAssertFalse(OfflineModels.needsModels(hasLocalSpeech: true, usesCloud: false))
    }

    func testThePillSaysWhyAndOffersTheModels() {
        XCTAssertEqual(OfflineModels.message(for: "offline"), "You're offline. Download the models to dictate offline.")
        XCTAssertEqual(OfflineModels.message(for: "timeout"), "FnSpeak Cloud didn't answer. Download the models to dictate offline.")
        XCTAssertEqual(OfflineModels.message(for: "meeting"), "Meetings need the models on this Mac.")
        XCTAssertTrue(OfflineModels.message(for: "no_cloud").hasPrefix("Sign in"))
        XCTAssertTrue(OfflineModels.message(for: "not_on_plan").contains("plan"))
    }

    func testThePillNeverNamesInternals() {
        for code in ["offline", "timeout", "no_host", "host_error", "bad_answer", "pass_refused", "not_on_plan",
                     "sign_in_expired", "signed_out", "no_cloud", "meeting", "something_new"] {
            let text = OfflineModels.message(for: code)
            XCTAssertFalse(text.contains("http") || text.contains("/v1") || text.contains("_") || text.contains("\u{2014}"), text)
        }
    }

    func testAccountReasonsStayOnHome() {
        XCTAssertTrue(OfflineModels.lasts("not_on_plan"))
        XCTAssertTrue(OfflineModels.lasts("sign_in_expired"))
        XCTAssertFalse(OfflineModels.lasts("offline"))
        XCTAssertFalse(OfflineModels.lasts("timeout"))
        XCTAssertTrue(OfflineModels.lastingMessages.contains(OfflineModels.message(for: "not_on_plan")))
    }

    func testTheInstallIsAlwaysBothModels() {
        XCTAssertEqual(OfflineModels.toInstall(isPresent: { _ in false }), [.whisper, .cleanup])
        XCTAssertEqual(OfflineModels.toInstall(after: "offline", isPresent: { _ in false }), [.whisper, .cleanup])
        XCTAssertEqual(OfflineModels.toInstall(after: "meeting", isPresent: { _ in false }), [.whisper, .cleanup, .speakers])
        XCTAssertEqual(OfflineModels.toInstall(isPresent: { $0 == .whisper }), [.cleanup])
    }

    // MARK: - Moving off Parakeet

    private let parakeet = URL(fileURLWithPath: "/models/parakeet-tdt-0.6b-v2", isDirectory: true)

    func testParakeetKeepsWorkingUntilWhisperIsHere() throws {
        for cloud in [false, true] {
            guard case .parakeet(let dir) = OfflineModels.speech(whisper: nil, parakeet: parakeet, stored: "parakeet", usesCloud: cloud) else {
                return XCTFail("Parakeet should stay in use until Whisper is downloaded (cloud: \(cloud))")
            }
            XCTAssertEqual(dir, parakeet.path)
        }
    }

    func testWhisperTakesOverOnceItIsHere() throws {
        guard case .whisper = OfflineModels.speech(whisper: whisper, parakeet: parakeet, stored: "parakeet", usesCloud: false) else {
            return XCTFail("Whisper on disk should be loaded")
        }
    }

    func testANewcomerIsNeverPutOnParakeet() throws {
        guard case .cloudOnly = OfflineModels.speech(whisper: nil, parakeet: parakeet, stored: "whisper", usesCloud: true) else {
            return XCTFail("Parakeet is only for someone who had it chosen")
        }
        guard case .cloudOnly = OfflineModels.speech(whisper: nil, parakeet: parakeet, stored: "whisper", usesCloud: false) else {
            return XCTFail("Parakeet is only for someone who had it chosen")
        }
    }

    func testParakeetGoneFromDiskBehavesLikeNoModel() throws {
        guard case .cloudOnly = OfflineModels.speech(whisper: nil, parakeet: nil, stored: "parakeet", usesCloud: false) else {
            return XCTFail("No model on disk starts with no speech model")
        }
        guard case .cloudOnly = OfflineModels.speech(whisper: nil, parakeet: nil, stored: "parakeet", usesCloud: true) else {
            return XCTFail("Cloud starts with no speech model")
        }
    }

    /// The setting only changes once Whisper has loaded; a missing or broken
    /// download leaves it, and the next launch tries again.
    func testTheSettingMovesOnlyWhenWhisperLoads() {
        XCTAssertEqual(OfflineModels.storedEngine(after: .whisper(modelPath: whisper.path), stored: "parakeet"), "whisper")
        XCTAssertEqual(OfflineModels.storedEngine(after: .parakeet(modelDir: parakeet.path), stored: "parakeet"), "parakeet")
        XCTAssertEqual(OfflineModels.storedEngine(after: .cloudOnly, stored: "parakeet"), "parakeet")
        XCTAssertEqual(OfflineModels.storedEngine(after: .cloudOnly, stored: "whisper"), "whisper")
    }

    /// Someone on Parakeet is offered Whisper alone, never a cleanup model
    /// they never had, and nothing is started for them.
    func testAParakeetUserIsOfferedOnlyWhisper() {
        let has: (ModelDownloader.Item) -> Bool = { $0 == .parakeet }
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: false, mode: "filterOnly", stored: "parakeet", isPresent: has), [.whisper])
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: true, mode: "filterOnly", stored: "parakeet", isPresent: has), [.whisper])
        // Unless their own setup runs cleanup on this Mac.
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: false, mode: "local", stored: "parakeet", isPresent: has), [.whisper, .cleanup])
    }

    // MARK: - What a setup is offered

    func testLocalWithoutCleanupIsNeverOfferedTheCleanupModel() {
        let has: (ModelDownloader.Item) -> Bool = { $0 == .whisper }
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: false, mode: "filterOnly", stored: "whisper", isPresent: has), [])
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: false, mode: "raw", stored: "whisper", isPresent: has), [])
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: false, mode: "local", stored: "whisper", isPresent: has), [.cleanup])
    }

    func testCloudIsOfferedTheWholeBackupOnlyWithNoSpeechModel() {
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: true, mode: "local", stored: "whisper", isPresent: { _ in false }), [.whisper, .cleanup])
        XCTAssertEqual(OfflineModels.setupNeeds(usesCloud: true, mode: "local", stored: "whisper", isPresent: { $0 == .whisper }), [])
    }

    func testFinishedRowsStayTickedAndUnwantedOnesGo() {
        // Whisper landed and is no longer needed: it stays, ticked. Cleanup
        // is no longer wanted and isn't here: it goes. Speakers is new.
        let rows = OfflineModels.rows(shown: [.whisper, .cleanup], needed: [.speakers], isPresent: { $0 == .whisper })
        XCTAssertEqual(rows, [.whisper, .speakers])
    }

    // MARK: - A broken download

    func testABrokenModelSaysSoAndOffersItAgain() {
        XCTAssertEqual(OfflineModels.message(for: OfflineModels.brokenModelCode),
                       "The speech model on this Mac didn't load. Download it again to dictate offline.")
    }

    func testSmallMacsAreToldTheseAreTheSmallestModels() {
        XCTAssertNotNil(OfflineModels.sizeNote(recommended: .cloud, installing: [.whisper, .cleanup]))
        XCTAssertNil(OfflineModels.sizeNote(recommended: .local, installing: [.whisper, .cleanup]))
        XCTAssertNil(OfflineModels.sizeNote(recommended: .cloud, installing: []))
    }

    // MARK: - One progress bar

    func testOneBarForTheWholeInstall() {
        XCTAssertEqual(ModelDownloader.progress([(.whisper, .idle, false), (.cleanup, .idle, false)]), .idle)
        XCTAssertEqual(ModelDownloader.progress([(.whisper, .idle, true), (.cleanup, .idle, true)]), .done)
        XCTAssertEqual(ModelDownloader.progress([(.whisper, .failed("No connection."), false), (.cleanup, .idle, false)]),
                       .failed("No connection."))
        // A model that isn't available doesn't hide the one still coming.
        XCTAssertEqual(ModelDownloader.progress([(.whisper, .downloading(0.5), false), (.cleanup, .failed("Later."), false)]),
                       .running(0.5))
        XCTAssertEqual(ModelDownloader.failure([(.whisper, .downloading(0.5), false), (.cleanup, .failed("Later."), false)]), "Later.")
        // Weighted by size: Whisper done (550) and cleanup half way (550 of 1,100).
        guard case .running(let fraction) = ModelDownloader.progress([(.whisper, .idle, true), (.cleanup, .downloading(0.5), false)]) else {
            return XCTFail("should be running")
        }
        XCTAssertEqual(fraction, 1_100.0 / 1_650.0, accuracy: 0.001)
    }

    /// Key down just after launch, before the engine is up: blocked already
    /// when there's no speech model on disk, not after the user has talked.
    func testNoModelIsKnownWhileTheEngineStarts() {
        let parakeet = URL(fileURLWithPath: "/models/parakeet")
        XCTAssertTrue(OfflineModels.speechOnDisk(whisper: whisper, parakeet: nil, stored: "whisper"))
        XCTAssertTrue(OfflineModels.speechOnDisk(whisper: nil, parakeet: parakeet, stored: "parakeet"))
        XCTAssertFalse(OfflineModels.speechOnDisk(whisper: nil, parakeet: parakeet, stored: "whisper"))
        XCTAssertFalse(OfflineModels.speechOnDisk(whisper: nil, parakeet: nil, stored: "whisper"))

        XCTAssertTrue(EngineController.lacksLocalSpeech(status: .loading, loaded: true, onDisk: { false }))
        XCTAssertFalse(EngineController.lacksLocalSpeech(status: .loading, loaded: true, onDisk: { true }))
        XCTAssertTrue(EngineController.lacksLocalSpeech(status: .ready, loaded: false, onDisk: { true }))
        XCTAssertFalse(EngineController.lacksLocalSpeech(status: .ready, loaded: true, onDisk: { false }))
        XCTAssertFalse(EngineController.lacksLocalSpeech(status: .failed("x"), loaded: false, onDisk: { false }))
    }

    /// The menu never says Ready when a key press would be refused.
    func testTheMenuSaysWhatWouldLetItDictate() {
        XCTAssertEqual(OfflineModels.menuStatus(blocked: nil, toggle: false, key: "fn"), "Ready — hold fn to dictate")
        XCTAssertEqual(OfflineModels.menuStatus(blocked: nil, toggle: true, key: "fn"), "Ready — press fn to dictate")
        XCTAssertEqual(OfflineModels.menuStatus(blocked: OfflineModels.noModelCode, toggle: false, key: "fn"), "Download the models to dictate")
        // Cloud chosen, signed out, no models here.
        let signedOut = OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: false, usesCloud: true)
        XCTAssertEqual(OfflineModels.menuStatus(blocked: signedOut, toggle: false, key: "fn"), "Sign in, or download the models, to dictate")
    }
}
