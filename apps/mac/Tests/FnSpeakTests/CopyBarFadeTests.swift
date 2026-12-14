// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI
import XCTest
@testable import FnSpeak

/// The copy card fades its words out at the bottom only while there is
/// more below: short text never fades, and scrolled to the end it stops.
final class CopyBarFadeTests: XCTestCase {
    func testShortTextDoesNotFade() {
        XCTAssertFalse(CopyBarView.fadesBottom(textBottom: 40, scale: 1))
        XCTAssertFalse(CopyBarView.fadesBottom(textBottom: CopyBarView.textHeight(1), scale: 1))
    }

    func testLongTextFadesUntilScrolledToTheEnd() {
        let box = CopyBarView.textHeight(2)
        XCTAssertTrue(CopyBarView.fadesBottom(textBottom: box * 3, scale: 2))
        XCTAssertTrue(CopyBarView.fadesBottom(textBottom: box + 20, scale: 2))
        XCTAssertFalse(CopyBarView.fadesBottom(textBottom: box + 0.5, scale: 2))
    }

    func testTheTopFadesOnlyOnceScrolledDown() {
        XCTAssertFalse(CopyBarView.fadesTop(textTop: 0))
        XCTAssertFalse(CopyBarView.fadesTop(textTop: -0.5))
        XCTAssertTrue(CopyBarView.fadesTop(textTop: -20))
    }

    func testTheMaskFadesOnlyTheEndsWithMorePastThem() {
        func clearAt(_ stops: [Gradient.Stop]) -> [CGFloat] { stops.filter { $0.color == .clear }.map(\.location) }
        XCTAssertEqual(clearAt(CopyBarView.fadeStops(top: false, bottom: false)), [])
        XCTAssertEqual(clearAt(CopyBarView.fadeStops(top: false, bottom: true)), [1])
        XCTAssertEqual(clearAt(CopyBarView.fadeStops(top: true, bottom: false)), [0])
        XCTAssertEqual(clearAt(CopyBarView.fadeStops(top: true, bottom: true)), [0, 1])
        for top in [false, true] {
            for bottom in [false, true] {
                let locations = CopyBarView.fadeStops(top: top, bottom: bottom).map(\.location)
                XCTAssertEqual(locations, locations.sorted())
            }
        }
    }
}
