// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A log line below the chosen level costs nothing: its message isn't built.
final class LogTests: XCTestCase {
    func testMessagesBelowTheLevelAreNotBuilt() {
        let prefs = Preferences.shared
        let before = prefs.logLevel
        defer { prefs.logLevel = before }
        prefs.logLevel = "error"

        var built = false
        func message() -> String {
            built = true
            return "debug detail"
        }
        Log.debug(message())
        Log.info(message())
        XCTAssertFalse(built)
    }

    func testAStandInDataFolderKeepsItsOwnLog() {
        let real = Log.directory(mode: .real)
        XCTAssertTrue(real.path.hasSuffix("Library/Logs/FnSpeak"))
        XCTAssertEqual(Log.directory(mode: .standIn(URL(fileURLWithPath: "/tmp/stand-in"))).path, "/tmp/stand-in/Logs")
    }

    /// The tests never write into the real log beside a running copy's.
    func testTheTestsKeepTheirOwnLog() {
        XCTAssertFalse(Log.directory.path.hasSuffix("Library/Logs/FnSpeak"))
        XCTAssertTrue(Log.directory(mode: .real, testing: true).path.hasPrefix(FileManager.default.temporaryDirectory.path))
    }
}
