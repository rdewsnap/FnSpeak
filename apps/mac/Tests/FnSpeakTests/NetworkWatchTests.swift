// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Only a Mac with no network at all skips FnSpeak Cloud straight away.
final class NetworkWatchTests: XCTestCase {
    func testOnlyAnUnusablePathCountsAsNoNetwork() {
        XCTAssertTrue(NetworkWatch.isDown(.unsatisfied))
        XCTAssertFalse(NetworkWatch.isDown(.satisfied))
        XCTAssertFalse(NetworkWatch.isDown(.requiresConnection))
    }
}
