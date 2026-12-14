// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class AppVersionTests: XCTestCase {
    func testABetaShowsAsBeta() {
        XCTAssertEqual(AppInfo.display("1.0.0-beta.1"), "1.0.0 beta")
        XCTAssertEqual(AppInfo.display("1.0.0-beta.2+7"), "1.0.0 beta")
        XCTAssertEqual(AppInfo.display("1.1.0-rc.2"), "1.1.0 rc")
    }

    func testAReleaseShowsAsItIs() {
        XCTAssertEqual(AppInfo.display("1.0.0"), "1.0.0")
        XCTAssertEqual(AppInfo.display("1.0.0+11"), "1.0.0")
        XCTAssertEqual(AppInfo.display("1.0.0-1"), "1.0.0")
    }

    /// The compiled-in version is the one in Cargo.toml, which the release
    /// workflow checks against the tag.
    func testTheVersionComesFromCargoToml() throws {
        let cargo = URL(fileURLWithPath: #filePath)
            .appendingPathComponent("../../../../../Cargo.toml").standardized
        let text = try String(contentsOf: cargo, encoding: .utf8)
        let section = try XCTUnwrap(text.components(separatedBy: "[workspace.package]").dropFirst().first)
        let line = try XCTUnwrap(section.split(separator: "\n").first { $0.hasPrefix("version = ") })
        XCTAssertEqual(line, "version = \"\(AppInfo.version)\"")
        XCTAssertNotNil(UpdateChecker.version(AppInfo.version))
    }
}
