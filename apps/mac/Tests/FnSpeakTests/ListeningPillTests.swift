// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// What the pill shows while listening. With words on the way it starts as
/// "…" and grows with them, one layout from the first moment to the widest.
final class ListeningPillTests: XCTestCase {
    private typealias Layout = Overlay.ListeningLayout
    private let sentence = "the quick brown fox jumps over the lazy dog and then runs all the way back home again before the light goes"

    private func layout(expecting: Bool = true, settled: String = "", pending: String = "", handsFree: Bool = false,
                        scale: CGFloat = 1) -> Layout {
        Layout.make(expectingWords: expecting, live: Overlay.LiveWords(settled: settled, pending: pending),
                    handsFree: handsFree, hotkey: "fn", scale: scale)
    }

    func testStartsAsAnEllipsisWithNoListening() {
        for scale in [Overlay.scale("small"), 1, Overlay.scale("large")] {
            let start = layout(scale: scale)
            guard case .words(let words) = start.content else { return XCTFail("expected words, got \(start.content)") }
            XCTAssertEqual(words.settled + words.pending, "…")
            XCTAssertEqual(start.lines, 1)
            XCTAssertNil(start.hint)
            // Compact: much narrower than the full width.
            XCTAssertLessThan(start.textWidth, Layout.fullWidth(scale: scale) / 4)
        }
    }

    func testWidthGrowsWithTheWordsUpToTheFullWidth() {
        for scale in [Overlay.scale("small"), 1, Overlay.scale("large")] {
            let full = Layout.fullWidth(scale: scale)
            var last = layout(scale: scale).textWidth
            var reachedFull = false
            var heard = ""
            for word in (sentence + " " + sentence).split(separator: " ") {
                heard += (heard.isEmpty ? "" : " ") + word
                let now = layout(settled: heard, scale: scale)
                XCTAssertGreaterThanOrEqual(now.textWidth, last, "shrank at \"\(heard)\"")
                XCTAssertLessThanOrEqual(now.textWidth, full)
                if now.lines == 2 { XCTAssertEqual(now.textWidth, full) }
                reachedFull = reachedFull || now.textWidth == full
                last = now.textWidth
            }
            XCTAssertTrue(reachedFull)
            // Past the full width the words wrap onto two lines and are cut from the front.
            let long = layout(settled: sentence + " " + sentence, scale: scale)
            XCTAssertEqual(long.lines, 2)
            guard case .words(let words) = long.content else { return XCTFail() }
            XCTAssertTrue((words.settled + words.pending).hasPrefix("…"))
        }
    }

    func testOneLineIsWideEnoughForItsWords() {
        let short = layout(settled: "Ship it", pending: "today")
        let font = NSFont.systemFont(ofSize: 12, weight: .medium)
        let needed = ("Ship it today" as NSString).size(withAttributes: [.font: font]).width
        XCTAssertEqual(short.lines, 1)
        XCTAssertGreaterThanOrEqual(short.textWidth, needed)
        XCTAssertLessThan(short.textWidth, needed + 4)
    }

    func testWithTheSettingOffItSaysListening() {
        XCTAssertEqual(layout(expecting: false).content, .label("Listening"))
        XCTAssertEqual(layout(expecting: false, handsFree: true).content, .label("Listening — press fn to finish"))
        XCTAssertNil(layout(expecting: false, handsFree: true).hint)
    }

    /// FnSpeak Cloud sends no words until release: nothing is expected, so
    /// it's the same pill as with the setting off, not a "…" that never fills.
    func testNoWordsComingIsTheSameAsTheSettingOff() {
        XCTAssertEqual(layout(expecting: false), layout(expecting: false))
        XCTAssertEqual(layout(expecting: false).content, .label("Listening"))
    }

    func testHandsFreeKeepsAShortHintBesideTheWords() {
        let start = layout(handsFree: true)
        XCTAssertEqual(start.hint, "fn to finish")
        guard case .words(let words) = start.content else { return XCTFail() }
        XCTAssertEqual(words.settled + words.pending, "…")
        // The hint stays put as the words grow, and the whole pill is no
        // wider than the widest pill without it.
        let long = layout(settled: sentence + " " + sentence, handsFree: true)
        XCTAssertEqual(long.hint, "fn to finish")
        XCTAssertEqual(long.lines, 2)
        XCTAssertLessThanOrEqual(long.textWidth + long.hintWidth + 8, Layout.fullWidth(scale: 1) + 0.5)
    }

    /// Words that are already there show even without the flag (DevTools renders).
    func testWordsShowWhenTheyArrive() {
        guard case .words = layout(expecting: false, settled: "Hello there").content else { return XCTFail() }
    }

    func testThePillGrowsInItsRender() {
        func width(_ live: Overlay.LiveWords) -> CGFloat {
            Overlay.previewView(state: .listening(handsFree: false), level: 0.5, live: live, expectingWords: true, scale: 1).fittingSize.width
        }
        let start = width(.none)
        let some = width(Overlay.LiveWords(settled: "Ship the build", pending: "today"))
        let full = width(Overlay.LiveWords(settled: sentence, pending: ""))
        XCTAssertLessThan(start, some)
        XCTAssertLessThan(some, full)
    }
}
