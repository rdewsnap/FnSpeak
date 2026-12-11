// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// "Paste last again" from the main window types only into the app that was
/// in front before FnSpeak, and only into a text field; anything else gets
/// the copy card.
final class PasteLastTests: XCTestCase {
    private let own: pid_t = 100
    private let mail: pid_t = 200
    private let other: pid_t = 300

    func testThatAppInFrontWithAFieldIsTypedInto() {
        XCTAssertEqual(PasteLast.delivery(to: .only(mail), target: .field, frontmost: mail, own: own), .paste)
    }

    func testAnotherAppInFrontGetsTheCard() {
        XCTAssertEqual(PasteLast.delivery(to: .only(mail), target: .field, frontmost: other, own: own), .card)
    }

    func testFnSpeakItselfNeverGetsIt() {
        XCTAssertEqual(PasteLast.delivery(to: .only(mail), target: .field, frontmost: own, own: own), .card)
        XCTAssertEqual(PasteLast.delivery(to: .only(own), target: .field, frontmost: own, own: own), .card)
    }

    func testNoFieldOrNoAppGetsTheCard() {
        for target: TextInserter.Target in [.nothing, .unknown, .unreadable] {
            XCTAssertEqual(PasteLast.delivery(to: .only(mail), target: target, frontmost: mail, own: own), .card)
        }
        XCTAssertEqual(PasteLast.delivery(to: .only(nil), target: .field, frontmost: mail, own: own), .card)
    }

    func testTheMenuBarItemStillPastesWhereverTheCursorIs() {
        XCTAssertEqual(PasteLast.delivery(to: .frontmost, target: .field, frontmost: other, own: own), .paste)
        XCTAssertEqual(PasteLast.delivery(to: .frontmost, target: .unknown, frontmost: other, own: own), .pasteOfferingCopy)
    }

    func testThePreviousAppIsTheFirstOrdinaryWindowThatIsNotOurs() {
        let windows: [(pid: pid_t, layer: Int)] = [(own, 0), (999, 25), (other, 0), (mail, 0)]
        let regular: Set<pid_t> = [own, mail, other]
        XCTAssertEqual(PasteLastFromWindow.previousApp(in: windows, own: own, isRegular: { regular.contains($0) }), other)
        // A helper with a window (not a regular app) is skipped.
        XCTAssertEqual(PasteLastFromWindow.previousApp(in: windows, own: own, isRegular: { $0 == mail }), mail)
        XCTAssertNil(PasteLastFromWindow.previousApp(in: [(own, 0)], own: own, isRegular: { _ in true }))
    }
}
