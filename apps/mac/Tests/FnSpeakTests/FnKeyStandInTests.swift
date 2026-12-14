// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A run on stand-in data must not hold the Mac's Globe key setting: it is
/// a system setting, not test data, and what it would put back is kept in
/// the stand-in's settings, out of the real app's reach.
final class FnKeyStandInTests: XCTestCase {
    func testOnlyARealRunHoldsTheGlobeKeySetting() {
        XCTAssertTrue(FnKeySetting.changesSystemSetting(.real))
        XCTAssertFalse(FnKeySetting.changesSystemSetting(.standIn(URL(fileURLWithPath: "/tmp/standin"))))
        XCTAssertFalse(FnKeySetting.changesSystemSetting(.refused("no")))
    }

    /// The test host itself runs on a stand-in, so syncing here must leave
    /// the setting as it was.
    func testSyncOnTheTestHostLeavesTheSettingAlone() {
        XCTAssertFalse(FnKeySetting.changesSystemSetting())
        let before = FnKeySetting.current
        FnKeySetting.sync()
        XCTAssertEqual(FnKeySetting.current, before)
        XCTAssertFalse(FnKeySetting.isHeld)
    }
}
