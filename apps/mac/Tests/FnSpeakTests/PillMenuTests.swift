// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// The idle pill's buttons, and a button whose choices take their place.
final class PillMenuTests: XCTestCase {
    private var ran: [String] = []
    private let start = Date(timeIntervalSince1970: 1_000)

    private func action(_ id: String, choices: [Overlay.PillAction] = []) -> Overlay.PillAction {
        .init(id: id, symbol: "flag", label: id, hint: id, choices: choices) { self.ran.append(id) }
    }

    private var actions: [Overlay.PillAction] {
        [action("dictate"), action("flag", choices: [action("good"), action("bad"), action("comment")])]
    }

    private func click(_ menu: inout Overlay.PillMenu, _ id: String, after seconds: TimeInterval) -> Overlay.PillMenu.Click {
        let shown = menu.shown(actions)
        return menu.click(shown.first { $0.id == id } ?? shown[0], at: start.addingTimeInterval(seconds))
    }

    func testAPlainButtonRuns() {
        var menu = Overlay.PillMenu()
        XCTAssertEqual(click(&menu, "dictate", after: 0), .run)
    }

    func testFlagOffersItsChoicesInPlace() {
        var menu = Overlay.PillMenu()
        XCTAssertEqual(click(&menu, "flag", after: 0), .stay)
        XCTAssertEqual(menu.shown(actions).map(\.id), ["good", "bad", "comment"])
        XCTAssertEqual(click(&menu, "bad", after: 1.5), .run)
        XCTAssertEqual(menu.shown(actions).map(\.id), ["dictate", "flag"], "back to the start once chosen")
    }

    /// The second click of a double click lands on whatever choice came up
    /// under the pointer. It mustn't mark the dictation or shut the choices.
    func testADoubleClickOnFlagPicksNothing() {
        var menu = Overlay.PillMenu()
        _ = click(&menu, "flag", after: 0)
        XCTAssertEqual(click(&menu, "bad", after: 0.2), .stay)
        XCTAssertTrue(menu.isChoosing)
    }

    func testClosingForgetsTheChoices() {
        var menu = Overlay.PillMenu()
        _ = click(&menu, "flag", after: 0)
        menu.close()
        XCTAssertFalse(menu.isChoosing)
        XCTAssertGreaterThan(Overlay.PillMenu.choosingGrace, Overlay.PillMenu.grace)
    }

    func testAClickThatSlipsAFewPointsIsStillAClick() {
        XCTAssertFalse(Overlay.isDrag(from: .zero, to: NSPoint(x: 5, y: 4)))
        XCTAssertTrue(Overlay.isDrag(from: .zero, to: NSPoint(x: 9, y: 0)))
    }

    /// The choices on every edge, drawn to PNGs when FNSPEAK_RENDER_OUT is set.
    func testDrawChoices() throws {
        guard let out = ProcessInfo.processInfo.environment["FNSPEAK_RENDER_OUT"] else { throw XCTSkip("set FNSPEAK_RENDER_OUT") }
        for (alignment, name) in [(SwiftUI.Alignment.bottom, "bottom"), (.leading, "left")] {
            for choosing in [nil, "flag"] as [String?] {
                let view = Overlay.previewView(alignment: alignment, hovering: nil, extra: [actionForPicture], choosing: choosing)
                let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.contentView = view
                RunLoop.main.run(until: Date().addingTimeInterval(0.3))
                let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
                view.cacheDisplay(in: view.bounds, to: rep)
                try rep.representation(using: .png, properties: [:])?
                    .write(to: URL(fileURLWithPath: out).appendingPathComponent("flag-\(name)-\(choosing ?? "closed").png"))
            }
        }
    }

    private var actionForPicture: Overlay.PillAction {
        #if FNSPEAK_CAPTURE
        return CaptureController(notify: { _ in }).pillAction
        #else
        return actions[1]
        #endif
    }
}
