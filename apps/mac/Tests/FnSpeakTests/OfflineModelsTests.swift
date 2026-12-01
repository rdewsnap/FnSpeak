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
        guard case .cloudOnly = try OfflineModels.speech(whisper: nil, usesCloud: true) else {
            return XCTFail("Cloud with nothing downloaded should start with no speech model")
        }
    }

    func testWhisperIsUsedWheneverItIsHere() throws {
        for cloud in [true, false] {
            guard case .whisper(let path) = try OfflineModels.speech(whisper: whisper, usesCloud: cloud) else {
                return XCTFail("Whisper on disk should be loaded")
            }
            XCTAssertEqual(path, whisper.path)
        }
    }

    func testLocalWithoutWhisperStillSaysItIsMissing() {
        XCTAssertThrowsError(try OfflineModels.speech(whisper: nil, usesCloud: false)) { error in
            XCTAssertEqual(error.localizedDescription, "The Whisper speech model isn't downloaded yet.")
        }
    }

    func testOnlyAMacWithNeitherModelNorAccountIsStoppedAtKeyDown() {
        XCTAssertEqual(OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: false), "no_cloud")
        XCTAssertNil(OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: true))
        XCTAssertNil(OfflineModels.blocked(hasLocalSpeech: true, cloudSignedIn: false))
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

    func testParakeetMovesToWhisperAndDownloadsItWhenMissing() {
        let move = OfflineModels.moveOffParakeet(stored: "parakeet", isPresent: { _ in false })
        XCTAssertEqual(move?.engine, "whisper")
        XCTAssertEqual(move?.install, [.whisper, .cleanup])
    }

    func testParakeetMovesToWhisperWithNoDownloadWhenItIsHere() {
        let move = OfflineModels.moveOffParakeet(stored: "parakeet", isPresent: { $0 == .whisper })
        XCTAssertEqual(move?.engine, "whisper")
        XCTAssertEqual(move?.install, [])
    }

    func testWhisperUsersAreLeftAlone() {
        XCTAssertNil(OfflineModels.moveOffParakeet(stored: "whisper", isPresent: { _ in false }))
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
        XCTAssertEqual(ModelDownloader.progress([(.whisper, .failed("No connection."), false), (.cleanup, .downloading(0.5), false)]),
                       .failed("No connection."))
        // Weighted by size: Whisper done (550) and cleanup half way (550 of 1,100).
        guard case .running(let fraction) = ModelDownloader.progress([(.whisper, .idle, true), (.cleanup, .downloading(0.5), false)]) else {
            return XCTFail("should be running")
        }
        XCTAssertEqual(fraction, 1_100.0 / 1_650.0, accuracy: 0.001)
    }

    func testSizesReadAsBefore() {
        XCTAssertEqual(ModelDownloader.Item.whisper.size, "550 MB")
        XCTAssertEqual(ModelDownloader.Item.cleanup.size, "1.1 GB")
        XCTAssertEqual(ModelDownloader.Item.label(megabytes: 1_700), "1.7 GB")
    }
}
