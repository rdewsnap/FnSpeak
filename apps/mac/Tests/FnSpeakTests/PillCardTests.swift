// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// The card the pill opens into when a dictation had nowhere to go.
final class PillCardTests: XCTestCase {
    private let long = String(repeating: "We went through the launch checklist and the pricing page copy. ", count: 8)

    /// The longest text at the largest size still fits the pill's window on
    /// every edge, so the buttons are never cut off.
    func testTheCardFitsThePanelOnEveryEdge() {
        for alignment in [Alignment.bottom, .top, .leading, .trailing] {
            let view = Overlay.previewView(card: long, alignment: alignment, scale: Overlay.scale("large"))
            let fits = view.fittingSize, panel = Overlay.panelSize(for: alignment)
            XCTAssertLessThanOrEqual(fits.height, panel.height, "\(alignment) height")
            XCTAssertLessThanOrEqual(fits.width, panel.width, "\(alignment) width")
        }
    }

    /// A short dictation makes a short card, not one padded out to the
    /// longest.
    func testAShortDictationMakesASmallerCard() {
        let short = Overlay.previewView(card: "Book it for Tuesday.", alignment: .bottom, scale: 1).fittingSize
        let full = Overlay.previewView(card: long, alignment: .bottom, scale: 1).fittingSize
        XCTAssertLessThan(short.height, full.height)
    }

    /// "Pasted" with its Copy button is still one pill, a little wider.
    func testPastedWithCopyIsWiderThanPasted() {
        let plain = Overlay.previewView(state: .pasted, scale: 1).fittingSize
        let copy = Overlay.previewView(state: .pasted, pastedCopy: true, scale: 1).fittingSize
        XCTAssertGreaterThan(copy.width, plain.width)
        XCTAssertEqual(copy.height, plain.height, accuracy: 1)
    }
}
