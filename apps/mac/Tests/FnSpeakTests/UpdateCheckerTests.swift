// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class UpdateCheckerTests: XCTestCase {
    private func release(_ tag: String, draft: Bool = false, prerelease: Bool = false, dmg: Bool = true) -> UpdateChecker.Release {
        .init(tag: tag, page: URL(string: "https://github.com/rdewsnap/FnSpeak/releases/tag/\(tag)")!,
              draft: draft, prerelease: prerelease, hasMacAsset: dmg)
    }

    private func json(_ text: String) -> Data { Data(text.utf8) }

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

    func testAReleaseWithoutADmgIsSkipped() {
        let list = [release("v1.1.0", dmg: false), release("v1.0.1")]
        XCTAssertEqual(UpdateChecker.newest(in: list)?.version, "1.0.1")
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
        XCTAssertTrue(UpdateChecker.isNewer("2.0.0", than: "1.10.0"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.0", than: "1.0.0"))
        XCTAssertFalse(UpdateChecker.isNewer("0.9.0", than: "1.0.0"))
    }

    func testDoubleDigitComponentsAndBuildSuffixes() {
        XCTAssertTrue(UpdateChecker.isNewer("1.0.10", than: "1.0.9"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.9", than: "1.0.10"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.9", than: "1.0.10+11"))
        XCTAssertFalse(UpdateChecker.isNewer("v1.0.9", than: "1.0.10+11"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.10", than: "1.0.10+11"))
        XCTAssertTrue(UpdateChecker.isNewer("1.0.11", than: "1.0.10+11"))
        XCTAssertEqual(UpdateChecker.version("v1.0.10"), [1, 0, 10])
        XCTAssertEqual(UpdateChecker.version("1.0.10-beta.2+7"), [1, 0, 10])
        XCTAssertNil(UpdateChecker.version("1.0.x"))
        let list = [release("v1.0.9"), release("v1.0.10")]
        XCTAssertEqual(UpdateChecker.state(for: list, running: "1.0.10+11"), .current)
        XCTAssertEqual(UpdateChecker.state(for: list, running: "1.0.9"), .available(version: "1.0.10", page: list[1].page))
    }

    func testADevBuildIsOfferedTheNewest() {
        XCTAssertTrue(UpdateChecker.isNewer("1.0.0", than: "dev"))
    }

    func testParsesGitHubsReleaseList() throws {
        let body = json("""
        [{"tag_name": "cleanup-r5", "html_url": "https://github.com/rdewsnap/FnSpeak/releases/tag/cleanup-r5",
          "draft": false, "prerelease": false, "assets": [{"name": "fnspeak-cleanup-r5.gguf"}]},
         {"tag_name": "v1.0.2", "html_url": "https://github.com/rdewsnap/FnSpeak/releases/tag/v1.0.2",
          "draft": false, "prerelease": false, "assets": []},
         {"tag_name": "v1.0.1", "html_url": "https://github.com/rdewsnap/FnSpeak/releases/tag/v1.0.1",
          "draft": false, "prerelease": false, "assets": [{"name": "FnSpeak-1.0.1.DMG"}, {"name": "SHA256SUMS"}]}]
        """)
        let list = try XCTUnwrap(UpdateChecker.releases(from: body))
        XCTAssertEqual(list.count, 3)
        XCTAssertEqual(UpdateChecker.newest(in: list)?.release.tag, "v1.0.1")
    }

    func testMalformedEntriesAreNotOffered() throws {
        let body = json("""
        [{"html_url": "https://example.com/no-tag", "draft": false, "prerelease": false, "assets": [{"name": "a.dmg"}]},
         {"tag_name": "v3.0.0", "draft": "no", "prerelease": false, "assets": [{"name": "a.dmg"}]},
         {"tag_name": "v2.0.0", "draft": false, "prerelease": 0, "assets": [{"name": "a.dmg"}]},
         {"tag_name": "v1.5.0", "prerelease": false, "assets": [{"name": "a.dmg"}]},
         {"tag_name": "v1.0.1", "draft": false, "prerelease": false, "assets": [{"name": "a.dmg"}]}]
        """)
        let list = try XCTUnwrap(UpdateChecker.releases(from: body))
        XCTAssertEqual(list.count, 4)
        XCTAssertEqual(UpdateChecker.newest(in: list)?.version, "1.0.1")
    }

    func testAnAnswerThatIsntAListFails() {
        let now = Date()
        for body in [#"{"message": "Not Found"}"#, "[1, 2]", "not json", ""] {
            XCTAssertEqual(UpdateChecker.outcome(status: 200, resetHeader: nil, data: json(body), running: "1.0.0", now: now),
                           .failed(UpdateChecker.unreadable), body)
        }
        XCTAssertEqual(UpdateChecker.outcome(status: 200, resetHeader: nil, data: nil, running: "1.0.0", now: now),
                       .failed(UpdateChecker.unreadable))
        XCTAssertEqual(UpdateChecker.outcome(status: 200, resetHeader: nil, data: json("[]"), running: "1.0.0", now: now), .current)
    }

    func testRateLimitSaysGitHubIsBusy() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        XCTAssertEqual(UpdateChecker.outcome(status: 403, resetHeader: nil, data: nil, running: "1.0.0", now: now),
                       .failed("GitHub is busy. Try again in a few minutes."))
        XCTAssertEqual(UpdateChecker.outcome(status: 429, resetHeader: "1000600", data: nil, running: "1.0.0", now: now),
                       .failed("GitHub is busy. Try again in 10 minutes."))
        XCTAssertEqual(UpdateChecker.outcome(status: 403, resetHeader: "1000030", data: nil, running: "1.0.0", now: now),
                       .failed("GitHub is busy. Try again in a minute."))
        XCTAssertEqual(UpdateChecker.outcome(status: 500, resetHeader: nil, data: nil, running: "1.0.0", now: now),
                       .failed(UpdateChecker.noAnswer))
    }
}
