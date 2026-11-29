// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// The words heard so far, on the pill while the key is held.
final class LiveWordsTests: XCTestCase {
    func testShortTextIsShownWhole() {
        let tail = Overlay.LiveWords(settled: "Ship the build today.", pending: "Then tell Sam.")
        XCTAssertEqual(tail.settled, "Ship the build today.")
        XCTAssertEqual(tail.pending, "Then tell Sam.")
    }

    /// A long dictation shows only its end, cut at a word, so the pill
    /// doesn't grow without bound.
    func testLongTextShowsItsEnd() {
        let settled = (1...60).map { "word\($0)" }.joined(separator: " ")
        let tail = Overlay.LiveWords(settled: settled, pending: "and the last bit")
        XCTAssertTrue(tail.settled.hasPrefix("…"), tail.settled)
        XCTAssertTrue(tail.settled.hasSuffix("word60"), tail.settled)
        XCTAssertFalse(tail.settled.contains("word1 "), tail.settled)
        XCTAssertEqual(tail.pending, "and the last bit")
        XCTAssertLessThanOrEqual(tail.settled.count + 1 + tail.pending.count, Overlay.LiveWords.limit + 1)
        // Never part of a word.
        let words = tail.settled.dropFirst().split(separator: " ")
        XCTAssertTrue(words.allSatisfy { $0.hasPrefix("word") && Int($0.dropFirst(4)) != nil }, tail.settled)
    }

    func testLongPendingTextPushesSettledTextOut() {
        let pending = (1...60).map { "w\($0)" }.joined(separator: " ")
        let tail = Overlay.LiveWords(settled: "Gone now.", pending: pending)
        XCTAssertEqual(tail.settled, "")
        XCTAssertTrue(tail.pending.hasPrefix("…"))
        XCTAssertTrue(tail.pending.hasSuffix("w60"))
    }

    func testNothingHeardIsEmpty() {
        XCTAssertTrue(Overlay.LiveWords(settled: "", pending: "").isEmpty)
        XCTAssertFalse(Overlay.LiveWords(settled: "", pending: "Hi.").isEmpty)
    }

    /// Two lines at the largest size still fit the pill's window.
    func testTheListeningPillWithWordsFitsThePanel() {
        let words = Overlay.LiveWords(settled: String(repeating: "Ship the build today. ", count: 20), pending: "Then tell Sam.")
        let view = Overlay.previewView(state: .listening(handsFree: false), level: 0.5, live: words, scale: Overlay.scale("large"))
        XCTAssertLessThanOrEqual(view.fittingSize.width, Overlay.panelSize.width)
    }
}
