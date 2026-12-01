// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// A dictation with nowhere to go is put on the clipboard as the card opens.
final class CopyBarClipboardTests: XCTestCase {
    func testTextWithNowhereToGoIsOnTheClipboard() {
        let pb = NSPasteboard(name: NSPasteboard.Name("fnspeak-test-\(UUID().uuidString)"))
        defer { pb.releaseGlobally() }
        pb.setString("old", forType: .string)
        CopyBar.putOnClipboard("Meet at noon.", pasteboard: pb)
        XCTAssertEqual(pb.string(forType: .string), "Meet at noon.")
    }
}
