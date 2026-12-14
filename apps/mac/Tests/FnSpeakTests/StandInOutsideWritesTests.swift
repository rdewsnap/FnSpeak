// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A stand-in data run shares settings with the real app but not its
/// notes, so nothing from settings may write outside its own folder: the
/// export folders, the webhook, Apple Notes and the calendar are all off.
final class StandInOutsideWritesTests: XCTestCase {
    private let standIn = TestData.Mode.standIn(URL(fileURLWithPath: "/tmp/stand-in"))

    func testOnlyTheRealDataWritesOutside() {
        XCTAssertTrue(TestData.allowsOutsideWrites(.real))
        XCTAssertFalse(TestData.allowsOutsideWrites(standIn))
        XCTAssertFalse(TestData.allowsOutsideWrites(.refused("no")))
    }

    func testExportFoldersAreOffOnAStandIn() {
        XCTAssertEqual(NoteExporter.settingsFolder("~/Notes", mode: .real)?.lastPathComponent, "Notes")
        XCTAssertNil(NoteExporter.settingsFolder("~/Notes", mode: standIn))
        XCTAssertNil(NoteExporter.settingsFolder("", mode: .real))
    }

    func testTheWebhookIsOffOnAStandIn() {
        XCTAssertNotNil(Webhook.endpoint("https://example.com/hook", mode: .real))
        XCTAssertNil(Webhook.endpoint("https://example.com/hook", mode: standIn))
    }

    /// This test process has no FNSPEAK_DATA_DIR, so it is the real mode:
    /// the gates above are the ones the app's code paths read.
    func testTheTestProcessIsARealRun() {
        XCTAssertEqual(TestData.current, .real)
    }
}
