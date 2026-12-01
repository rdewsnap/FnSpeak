// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The history dropdown: stored days to the choice shown, and back.
final class HistoryKeepTests: XCTestCase {
    func testEveryPresetShowsAsItself() {
        for days in [1, 7, 30, 90, 365] {
            XCTAssertEqual(HistoryKeep.choice(for: days), .days(days))
        }
    }

    func testAnyOtherNumberShowsAsCustom() {
        for days in [2, 14, 31, 100, 364] {
            XCTAssertEqual(HistoryKeep.choice(for: days), .custom, "\(days)")
        }
    }

    func testPickingAPresetStoresItsDays() {
        XCTAssertEqual(HistoryKeep.days(for: .days(7), current: 45), 7)
        XCTAssertEqual(HistoryKeep.days(for: .days(365), current: 1), 365)
    }

    func testPickingCustomKeepsTheStoredNumber() {
        XCTAssertEqual(HistoryKeep.days(for: .custom, current: 30), 30)
        XCTAssertEqual(HistoryKeep.days(for: .custom, current: 45), 45)
    }

    func testCustomStaysInTheRangeTheEntryAllows() {
        XCTAssertEqual(HistoryKeep.days(for: .custom, current: 0), 1)
        XCTAssertEqual(HistoryKeep.days(for: .custom, current: 1000), 365)
    }

    func testRoundTripLeavesTheStoredValueAlone() {
        for days in HistoryKeep.range {
            XCTAssertEqual(HistoryKeep.days(for: HistoryKeep.choice(for: days), current: days), days)
        }
    }

    func testTheDefaultIsAPreset() {
        // Preferences starts history at 30 days.
        XCTAssertEqual(HistoryKeep.choice(for: 30), .days(30))
    }

    func testLabels() {
        XCTAssertEqual(HistoryKeep.label(days: 1), "1 day")
        XCTAssertEqual(HistoryKeep.label(days: 30), "30 days")
        XCTAssertEqual(HistoryKeep.label(days: 365), "1 year")
    }
}
