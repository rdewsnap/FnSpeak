// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The pill shows the end of what was heard on two lines. The cut has to be
/// one cut, at a word, with nothing missing after it.
final class LiveWordsFitTests: XCTestCase {
    private let settled = String(repeating: "We went through the launch checklist and the pricing page copy. ", count: 4)
    private let pending = "Next we should look at onboarding"

    func testLongWordsAreCutOnceAtAWordAndFitTwoLines() {
        let full = settled.trimmingCharacters(in: .whitespaces) + " " + pending
        for (width, size) in [(CGFloat(330), CGFloat(12)), (360, 24), (360, 48)] {
            let fitted = Overlay.LiveWords(settled: settled, pending: pending).fitting(width: width, fontSize: size)
            let shown = fitted.settled + (fitted.settled.isEmpty || fitted.pending.isEmpty ? "" : " ") + fitted.pending
            XCTAssertTrue(shown.hasPrefix("…"), shown)
            let said = String(shown.dropFirst())
            XCTAssertTrue(full.hasSuffix(said), "not the end of what was said: \(shown)")
            // The cut is at a word: what comes before it in the full text is a space.
            XCTAssertEqual(full.dropLast(said.count).last, " ", shown)
            XCTAssertLessThanOrEqual(Overlay.LiveWords.lines(of: shown, width: width, fontSize: size), 2, shown)
            XCTAssertFalse(said.isEmpty)
        }
    }

    func testShortWordsAreLeftAlone() {
        let live = Overlay.LiveWords(settled: "Ship it", pending: "on Friday")
        XCTAssertEqual(live.fitting(width: 330, fontSize: 12), live)
    }

    func testPendingStaysDimmedAfterTheCut() {
        let fitted = Overlay.LiveWords(settled: settled, pending: pending).fitting(width: 330, fontSize: 12)
        XCTAssertEqual(fitted.pending, pending)
    }
}
