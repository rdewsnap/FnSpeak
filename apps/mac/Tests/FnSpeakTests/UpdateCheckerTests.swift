// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class UpdateCheckerTests: XCTestCase {
    private func release(_ tag: String, draft: Bool = false, prerelease: Bool = false) -> UpdateChecker.Release {
        .init(tag: tag, page: URL(string: "https://github.com/rdewsnap/FnSpeak/releases/tag/\(tag)")!,
              draft: draft, prerelease: prerelease)
    }

    func testTheModelReleaseOnTopIsSkipped() {
        let list = [release("cleanup-r5"), release("v1.0.1"), release("v1.0.0")]
        XCTAssertEqual(UpdateChecker.newest(in: list)?.version, "1.0.1")
        XCTAssertEqual(UpdateChecker.state(for: list, running: "1.0.0"),
                       .available(version: "1.0.1", page: list[1].page))
    }

    func testOnlyTheModelReleaseMeansNothingToOffer() {
        XCTAssertNil(UpdateChecker.newest(in: [release("cleanup-r5")]))
        XCTAssertEqual(UpdateChecker.state(for: [release("cleanup-r5")], running: "1.0.0"), .current)
    }

    func testDraftsPrereleasesAndOddTagsAreIgnored() {
        let list = [
            release("v2.0.0", draft: true),
            release("v1.9.0", prerelease: true),
            release("v1.8.0-beta.1"),
            release("windows-v1.7.0"),
            release("1.6.0"),
            release("v1.5"),
            release("v1.4.0.1"),
            release("v1.0.2"),
        ]
        XCTAssertEqual(UpdateChecker.newest(in: list)?.version, "1.0.2")
    }

    func testHighestVersionWinsWhateverTheOrder() {
        let list = [release("v1.2.0"), release("v1.10.0"), release("v1.9.3")]
        XCTAssertEqual(UpdateChecker.newest(in: list)?.version, "1.10.0")
    }

    func testRunningTheNewestOrNewerIsCurrent() {
        let list = [release("v1.0.0")]
        XCTAssertEqual(UpdateChecker.state(for: list, running: "1.0.0"), .current)
        XCTAssertEqual(UpdateChecker.state(for: list, running: "1.0.1"), .current)
    }

    func testComparisonIsNumeric() {
        XCTAssertTrue(UpdateChecker.isNewer("1.10.0", than: "1.9.9"))
        XCTAssertTrue(UpdateChecker.isNewer("2.0.0", than: "1.99.99"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.0", than: "1.0.0"))
        XCTAssertFalse(UpdateChecker.isNewer("0.9.0", than: "1.0.0"))
    }

    func testParsesGitHubsReleaseList() throws {
        let json = """
        [{"tag_name": "cleanup-r5", "html_url": "https://github.com/rdewsnap/FnSpeak/releases/tag/cleanup-r5",
          "draft": false, "prerelease": false, "name": "Cleanup model r5"},
         {"tag_name": "v1.0.1", "html_url": "https://github.com/rdewsnap/FnSpeak/releases/tag/v1.0.1",
          "draft": false, "prerelease": false}]
        """
        let list = try XCTUnwrap(UpdateChecker.releases(from: Data(json.utf8)))
        XCTAssertEqual(list.count, 2)
        XCTAssertEqual(UpdateChecker.newest(in: list)?.release.tag, "v1.0.1")
        XCTAssertNil(UpdateChecker.releases(from: Data("{\"message\": \"Not Found\"}".utf8)))
    }
}
