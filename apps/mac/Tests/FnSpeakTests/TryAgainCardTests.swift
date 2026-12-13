// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// The card after a dictation that didn't come through: one line and a
/// small Try again, gone in a few seconds.
final class TryAgainCardTests: XCTestCase {
    func testOneLineWithJustTheButton() {
        let card = Overlay.Confirmation.tryAgain(DictationSafetyNet.Words.failed)
        XCTAssertTrue(card.brief)
        XCTAssertEqual(card.heading, DictationSafetyNet.Words.failed)
        XCTAssertEqual(card.action, "Try again")
        XCTAssertTrue(card.question.isEmpty, "no second line")
        XCTAssertEqual(Overlay.Confirmation.briefLifetime, 4)
    }

    func testOtherQuestionsKeepTheirTwoLines() {
        XCTAssertFalse(Overlay.Confirmation(heading: "No call detected", question: "Transcribe anyway?", action: "Transcribe").brief)
    }

    func testTheCardIsSmallerThanTheOldOne() {
        _ = NSApplication.shared
        let new = pillSize(Overlay.previewView(confirmation: .tryAgain(DictationSafetyNet.Words.failed)))
        let old = pillSize(Overlay.previewView(confirmation: Self.old))
        XCTAssertLessThan(new.height, old.height * 0.7, "new \(new), old \(old)")
        XCTAssertLessThan(new.width * new.height, old.width * old.height * 0.6, "new \(new), old \(old)")
    }

    /// PNGs of the card, new and old, and of the note shown when the audio
    /// wasn't kept. Skipped unless FNSPEAK_RENDER_OUT names a folder.
    func testDrawCards() throws {
        guard let out = ProcessInfo.processInfo.environment["FNSPEAK_RENDER_OUT"] else { throw XCTSkip("set FNSPEAK_RENDER_OUT") }
        _ = NSApplication.shared
        let folder = URL(fileURLWithPath: out, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let shots: [(String, NSView)] = [
            ("card-new-try-again", Overlay.previewView(confirmation: .tryAgain(DictationSafetyNet.Words.failed), scale: 2)),
            ("card-new-try-again-right-edge", Overlay.previewView(confirmation: .tryAgain(DictationSafetyNet.Words.failed),
                                                                  alignment: .trailing, scale: 2)),
            ("card-new-no-audio-kept", Overlay.previewView(state: .error(DictationSafetyNet.Words.failed), scale: 2)),
            ("card-old-try-again", Overlay.previewView(confirmation: Self.old, scale: 2)),
        ]
        for (name, view) in shots {
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: folder.appendingPathComponent("\(name).png"))
        }
    }

    /// The card as it was before: a heading, then "Try again?" with Not now.
    private static let old = Overlay.Confirmation(heading: DictationSafetyNet.Words.failed, question: "Try again?",
                                                  action: "Try again", symbol: "arrow.clockwise", cancel: "Not now")

    /// The drawn card's size, from the pixels that aren't clear.
    private func pillSize(_ view: NSView) -> CGSize {
        guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return .zero }
        view.cacheDisplay(in: view.bounds, to: rep)
        var minX = Int.max, maxX = -1, minY = Int.max, maxY = -1
        for y in 0..<rep.pixelsHigh {
            for x in 0..<rep.pixelsWide where (rep.colorAt(x: x, y: y)?.alphaComponent ?? 0) > 0.5 {
                minX = min(minX, x); maxX = max(maxX, x); minY = min(minY, y); maxY = max(maxY, y)
            }
        }
        guard maxX >= 0 else { return .zero }
        return CGSize(width: maxX - minX + 1, height: maxY - minY + 1)
    }
}
