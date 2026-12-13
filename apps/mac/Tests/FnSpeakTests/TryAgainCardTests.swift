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

    /// Another question taking the card's place takes its Esc and
    /// click-away watch with it, so they can't put the new one away.
    func testReplacingTheCardStopsWatchingForEsc() {
        _ = NSApplication.shared
        let overlay = Overlay()
        overlay.confirm(.tryAgain(DictationSafetyNet.Words.failed)) {}
        XCTAssertTrue(overlay.isWatchingForDismissal)
        overlay.confirm(Overlay.Confirmation(heading: "No call detected", question: "Transcribe anyway?", action: "Transcribe")) {}
        XCTAssertFalse(overlay.isWatchingForDismissal)
        overlay.confirm(.tryAgain(DictationSafetyNet.Words.failed)) {}
        overlay.endConfirmation()
        XCTAssertFalse(overlay.isWatchingForDismissal)
        overlay.confirm(.tryAgain(DictationSafetyNet.Words.failed)) {}
        overlay.confirm(.tryAgain(DictationSafetyNet.Words.lastTime)) {}
        XCTAssertTrue(overlay.isWatchingForDismissal, "the new card watches for itself")
        overlay.endConfirmation()
    }

    /// A click meant for one card does nothing once another has taken its
    /// place: it can't try a different recording again.
    func testAButtonOnlyAnswersItsOwnCard() {
        let model = Overlay.Model()
        var ran: [String] = []
        let first = Overlay.Confirmation.tryAgain(DictationSafetyNet.Words.failed)
        model.confirmation = first
        model.confirmAction = { ran.append("first") }
        let second = Overlay.Confirmation.tryAgain(DictationSafetyNet.Words.failed)
        XCTAssertNotEqual(first, second, "two cards with the same words are still two cards")
        model.confirmation = second
        model.confirmAction = { ran.append("second") }
        model.cancelConfirmation = { ran.append("cancel second") }
        model.answer(first.id, go: true)
        model.answer(first.id, go: false)
        XCTAssertEqual(ran, [])
        model.answer(second.id, go: true)
        model.answer(second.id, go: false)
        XCTAssertEqual(ran, ["second", "cancel second"])
    }

    /// Pressed on one card and let go once another has taken its place, on
    /// the same spot: the click goes nowhere. On the same card it goes
    /// through to the button as before.
    func testAPressOnOneCardIsntAClickOnTheNext() throws {
        _ = NSApplication.shared
        let first = UUID(), second = UUID()
        XCTAssertEqual(try press(cards: [first, first]), 1, "same card: handed on")
        XCTAssertEqual(try press(cards: [first, second]), 0, "replaced: dropped")
        XCTAssertEqual(try press(cards: [nil, nil]), 1, "no card: handed on")
    }

    /// Press and release on the pill's window through its own mouse
    /// handling; `cards` is the card shown at the press, then at the release.
    /// How many presses were handed on to the buttons.
    private func press(cards: [UUID?]) throws -> Int {
        let host = ClickThroughHostingView(rootView: Color.black.frame(width: 200, height: 40))
        host.frame = NSRect(x: 0, y: 0, width: 200, height: 40)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.orderOut(nil) }
        host.dragFrame = { CGRect(x: 0, y: 0, width: 200, height: 40) }
        var shown = cards
        host.shownCard = { shown.count > 1 ? shown.removeFirst() : shown[0] }
        func mouse(_ type: NSEvent.EventType) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(with: type, location: NSPoint(x: 100, y: 20), modifierFlags: [], timestamp: 0,
                                             windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        }
        NSApp.postEvent(try mouse(.leftMouseUp), atStart: false)
        host.mouseDown(with: try mouse(.leftMouseDown))
        // A release handed on is put back on the queue: take it off again.
        while NSApp.nextEvent(matching: .any, until: Date(), inMode: .default, dequeue: true) != nil {}
        return host.forwardedPresses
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
