// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Answers every request itself: a status code with a short page, or a
/// connection error.
private final class StubAnswer: URLProtocol {
    static var status = 404
    static var error: URLError.Code?

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        if let code = Self.error {
            client?.urlProtocol(self, didFailWithError: URLError(code))
            return
        }
        let response = HTTPURLResponse(url: request.url!, statusCode: Self.status, httpVersion: "HTTP/1.1",
                                       headerFields: ["Content-Type": "text/html"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data("<!DOCTYPE html><p>Not Found</p>".utf8))
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}
}

/// The cleanup model's release isn't reachable (a private repo answers
/// 404): the download says so calmly, leaves nothing on disk, stays on
/// offer, and nothing else waits on it.
final class ModelDownloadFailureTests: XCTestCase {
    private var downloader: ModelDownloader!

    override func setUp() {
        StubAnswer.status = 404
        StubAnswer.error = nil
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [StubAnswer.self]
        downloader = ModelDownloader(configuration: configuration)
    }

    private func waitForFailure(of item: ModelDownloader.Item) -> String? {
        let done = expectation(description: "download ends")
        var message: String?
        func poll() {
            if case .failed(let text) = downloader.state(item) { message = text; return done.fulfill() }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.02, execute: poll)
        }
        poll()
        wait(for: [done], timeout: 10)
        return message
    }

    private var cleanupFile: URL { ModelLocator.modelsDirectory.appendingPathComponent(ModelDownloader.Item.cleanup.fileName) }

    func testA404SaysTheCleanupModelIsntAvailableYet() throws {
        try? FileManager.default.removeItem(at: cleanupFile)
        downloader.download(.cleanup)
        let message = try XCTUnwrap(waitForFailure(of: .cleanup))
        XCTAssertEqual(message, "The cleanup model isn't available right now. Try again later.")
        XCTAssertFalse(message.contains("404"))
        XCTAssertFalse(message.contains("http"))
        XCTAssertFalse(message.lowercased().contains("failed"))
        // Nothing half-made on disk, and the download is still on offer.
        XCTAssertFalse(FileManager.default.fileExists(atPath: cleanupFile.path))
        XCTAssertEqual(ModelDownloader.progress([(.cleanup, downloader.state(.cleanup), false)]), .failed(message))
        XCTAssertFalse(downloader.isBusy)
    }

    func testTryingAgainLaterStartsTheDownloadAgain() throws {
        downloader.download(.cleanup)
        _ = waitForFailure(of: .cleanup)
        downloader.download(.cleanup)
        if case .failed = downloader.state(.cleanup) { XCTFail("a new try should be under way") }
        _ = waitForFailure(of: .cleanup)
    }

    func testNoConnectionSaysTheSameWithoutTheSystemsWords() throws {
        StubAnswer.error = .notConnectedToInternet
        downloader.download(.cleanup)
        XCTAssertEqual(waitForFailure(of: .cleanup), ModelDownloader.Item.cleanup.unavailable)
    }

    /// The speech model is a separate download: a cleanup model that isn't
    /// there doesn't fail it or hide its progress, and Local onboarding only
    /// waits for speech.
    func testTheCleanupModelDoesntHoldUpSpeechOrOnboarding() {
        let parts: [(item: ModelDownloader.Item, state: ModelDownloader.State, present: Bool)] =
            [(.whisper, .downloading(0.5), false), (.cleanup, .failed(ModelDownloader.Item.cleanup.unavailable), false)]
        XCTAssertEqual(ModelDownloader.progress(parts), .running(0.5))
        XCTAssertEqual(ModelDownloader.progress([(.whisper, .idle, true), parts[1]]), .failed(ModelDownloader.Item.cleanup.unavailable))
        XCTAssertTrue(OnboardingModels.canContinue(from: .models, micGranted: true, choice: "local", speechModelReady: true))
        XCTAssertTrue(OnboardingModels.canContinue(from: .models, micGranted: true, choice: "cloud", speechModelReady: false))
    }
}
