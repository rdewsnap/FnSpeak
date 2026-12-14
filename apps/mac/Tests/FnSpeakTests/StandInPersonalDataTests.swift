// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A stand-in run never reads the Mac's real Contacts and Calendar into its
/// vocabulary, unless it's asked to.
final class StandInPersonalDataTests: XCTestCase {
    private let standIn = TestData.Mode.standIn(URL(fileURLWithPath: "/tmp/standin"))

    func testOnlyTheRealRunReadsContactsAndCalendar() {
        XCTAssertTrue(TestData.readsPersonalData(mode: .real, environment: [:]))
        XCTAssertFalse(TestData.readsPersonalData(mode: standIn, environment: [:]))
        XCTAssertFalse(TestData.readsPersonalData(mode: standIn, environment: ["FNSPEAK_STANDIN_PERSONAL_DATA": "yes"]))
        XCTAssertTrue(TestData.readsPersonalData(mode: standIn, environment: ["FNSPEAK_STANDIN_PERSONAL_DATA": "1"]))
        XCTAssertFalse(TestData.readsPersonalData(mode: .refused("no"), environment: ["FNSPEAK_STANDIN_PERSONAL_DATA": "1"]))
    }

    /// This test run is a stand-in (TestHostStandInTests), so the indexer
    /// adds nothing even with both switched on.
    func testTheIndexerAddsNoRealNamesOnAStandIn() throws {
        guard ProcessInfo.processInfo.environment["FNSPEAK_STANDIN_PERSONAL_DATA"] != "1" else {
            throw XCTSkip("FNSPEAK_STANDIN_PERSONAL_DATA=1 asks for the real names")
        }
        XCTAssertFalse(TestData.readsPersonalData())
    }
}
