// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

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
}
