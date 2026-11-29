// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// The meetings that open off the pill's meeting button.
final class PillAgendaTests: XCTestCase {
    private func item(_ id: String, link: URL? = nil, day: String? = nil) -> Overlay.AgendaItem {
        Overlay.AgendaItem(id: id, title: "Meeting \(id)", when: "2:30 PM", hasLink: link != nil, link: link, day: day) { _ in }
    }

    /// The fullest list (six of today's, then the next day's) at the largest
    /// pill size still fits its window on every edge, so nothing is cut off.
    func testAFullAgendaFitsThePanel() {
        let today = (0..<6).map { item("\($0)", link: URL(string: "https://meet.google.com/abc-defg-hij")) }
        let later = item("later", link: URL(string: "https://zoom.us/j/1"), day: "Tomorrow")
        for alignment in [Alignment.bottom, .top, .leading, .trailing] {
            let view = Overlay.previewView(alignment: alignment, hovering: "meeting", agenda: today, later: later,
                                           scale: Overlay.scale("large"))
            let fits = view.fittingSize, panel = Overlay.panelSize(for: alignment)
            XCTAssertLessThanOrEqual(fits.height, panel.height, "\(alignment) height")
            XCTAssertLessThanOrEqual(fits.width, panel.width, "\(alignment) width")
        }
    }

    func testARowIsRedrawnWhenItsCallLinkArrives() {
        let before = item("a")
        let after = item("a", link: URL(string: "https://meet.google.com/abc-defg-hij"))
        XCTAssertFalse(Overlay.AgendaItem.sameRow(before, after))
    }

    func testARowIsRedrawnWhenItsCallLinkChanges() {
        let zoom = item("a", link: URL(string: "https://zoom.us/j/1"))
        let meet = item("a", link: URL(string: "https://meet.google.com/abc-defg-hij"))
        XCTAssertFalse(Overlay.AgendaItem.sameRow(zoom, meet))
    }

    func testARowIsRedrawnWhenItsIconArrives() {
        let link = URL(string: "https://zoom.us/j/1")
        var withIcon = item("a", link: link)
        withIcon.icon = NSImage(size: NSSize(width: 14, height: 14))
        XCTAssertFalse(Overlay.AgendaItem.sameRow(item("a", link: link), withIcon))
    }

    /// Its transcribe button turns off while a meeting is being recorded.
    func testARowIsRedrawnWhenRecordingStarts() {
        let link = URL(string: "https://zoom.us/j/1")
        var recording = item("a", link: link)
        recording.recording = true
        XCTAssertFalse(Overlay.AgendaItem.sameRow(item("a", link: link), recording))
        XCTAssertFalse(recording.actions.canTranscribe)
    }

    /// The meeting after today offers joining its call, never transcribing.
    func testTheLaterRowOnlyJoins() {
        let later = item("later", link: URL(string: "https://zoom.us/j/1"), day: "Tomorrow")
        XCTAssertTrue(later.actions.join)
        XCTAssertFalse(later.actions.transcribe)
    }

    func testAnUnchangedRowIsLeftAlone() {
        let link = URL(string: "https://zoom.us/j/1")
        XCTAssertTrue(Overlay.AgendaItem.sameRow(item("a", link: link), item("a", link: link)))
    }
}
