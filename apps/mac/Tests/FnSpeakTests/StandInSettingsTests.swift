// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A stand-in run keeps its settings in its own folder and never reads or
/// writes the real app's defaults, so it can't take over (or remove) real
/// ticked action items, model choices or onboarding. Each stand-in's
/// settings are its own, and none are left in ~/Library/Preferences.
final class StandInSettingsTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = TestData.resolved(FileManager.default.temporaryDirectory.appendingPathComponent("StandInSettings-\(UUID().uuidString)"))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: folder)
    }

    private func flush(_ defaults: UserDefaults) {
        defaults.synchronize()
    }

    func testARealRunUsesTheAppsOwnDefaults() {
        XCTAssertTrue(AppDefaults.make(for: .real) === UserDefaults.standard)
    }

    func testAStandInKeepsItsSettingsInItsFolder() throws {
        let defaults = AppDefaults.make(for: .standIn(folder))
        XCTAssertFalse(defaults === UserDefaults.standard)
        defaults.set(true, forKey: "onboarded")
        defaults.set(["7": ["Send the deck"]], forKey: "meetingActionItemsDone")
        flush(defaults)

        let saved = try XCTUnwrap(NSDictionary(contentsOf: AppDefaults.file(in: folder)) as? [String: Any])
        XCTAssertEqual(saved["onboarded"] as? Bool, true)
        XCTAssertNotNil(saved["meetingActionItemsDone"])
        XCTAssertNil(UserDefaults.standard.object(forKey: "meetingActionItemsDone"))

        // The next run on this folder starts from what was saved.
        let again = AppDefaults.make(for: .standIn(folder))
        XCTAssertEqual(again.bool(forKey: "onboarded"), true)
    }

    func testANewStandInStartsEmpty() {
        let other = AppDefaults.make(for: .standIn(folder))
        other.set(true, forKey: "onboarded")
        flush(other)
        let fresh = folder.appendingPathComponent("fresh", isDirectory: true)
        try? FileManager.default.createDirectory(at: fresh, withIntermediateDirectories: true)
        XCTAssertNil(AppDefaults.make(for: .standIn(fresh)).object(forKey: "onboarded"))
    }

    /// Two stand-ins never share settings: each domain is its own file.
    func testEachStandInHasItsOwnDomain() throws {
        let a = folder.appendingPathComponent("a", isDirectory: true)
        let b = folder.appendingPathComponent("b", isDirectory: true)
        for dir in [a, b] { try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true) }
        XCTAssertNotEqual(AppDefaults.domain(for: .standIn(a)), AppDefaults.domain(for: .standIn(b)))
        let da = AppDefaults.make(for: .standIn(a)), db = AppDefaults.make(for: .standIn(b))
        da.set("A", forKey: "who"); db.set("B", forKey: "who")
        flush(da); flush(db)
        XCTAssertEqual(AppDefaults.make(for: .standIn(a)).string(forKey: "who"), "A")
        XCTAssertEqual(AppDefaults.make(for: .standIn(b)).string(forKey: "who"), "B")
        XCTAssertEqual((NSDictionary(contentsOf: AppDefaults.file(in: a)) as? [String: Any])?["who"] as? String, "A")
    }

    /// The domain is the stand-in's own file, never the app's bundle id and
    /// never anything in ~/Library/Preferences.
    func testTheDomainIsAFileInTheStandIn() throws {
        let domain = try XCTUnwrap(AppDefaults.domain(for: .standIn(folder)))
        XCTAssertEqual(domain + ".plist", AppDefaults.file(in: folder).path)
        XCTAssertNotEqual(domain, Bundle.main.bundleIdentifier)
        XCTAssertFalse(domain.contains("Library/Preferences"))
        let mine = try XCTUnwrap(TestData.standIn)
        XCTAssertTrue(TestData.isSameOrInside(URL(fileURLWithPath: try XCTUnwrap(AppDefaults.domainName)), mine))
    }
}
