// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import AppKit
import XCTest
@testable import FnSpeak

/// The problem report says whether macOS shows the icon as drawn or boxes it.
final class IconCheckTests: XCTestCase {
    /// A dark rounded tile with a transparent margin, like the app's icon.
    private func tile(margin: CGFloat, plate: NSColor? = nil) -> NSImage {
        NSImage(size: NSSize(width: 256, height: 256), flipped: false) { rect in
            if let plate {
                plate.setFill()
                NSBezierPath(roundedRect: rect.insetBy(dx: 10, dy: 10), xRadius: 50, yRadius: 50).fill()
            }
            NSColor(calibratedRed: 0.25, green: 0.25, blue: 0.24, alpha: 1).setFill()
            NSBezierPath(roundedRect: rect.insetBy(dx: margin, dy: margin), xRadius: 40, yRadius: 40).fill()
            return true
        }
    }

    func testTheSameIconMatches() throws {
        let a = try XCTUnwrap(IconCheck.profile(of: tile(margin: 25)))
        let b = try XCTUnwrap(IconCheck.profile(of: tile(margin: 25)))
        XCTAssertTrue(IconCheck.same(a, b))
        XCTAssertEqual(a.opaqueFrom ?? 0, 25.0 / 256, accuracy: 0.01)
        XCTAssertEqual(a.at5[3], 0)
        XCTAssertGreaterThan(a.at12[3], 200)
    }

    func testABoxedIconDoesNot() throws {
        // macOS 26 puts icons it doesn't take as its shape on a light plate
        // and shrinks them inside it.
        let drawn = try XCTUnwrap(IconCheck.profile(of: tile(margin: 25)))
        let boxed = try XCTUnwrap(IconCheck.profile(of: tile(margin: 45, plate: .white)))
        XCTAssertFalse(IconCheck.same(drawn, boxed))
        XCTAssertTrue(IconCheck.describe(boxed).hasPrefix("opaque from 3.9% in"), IconCheck.describe(boxed))
    }
}
#endif
