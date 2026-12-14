// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A run on a stand-in data folder leaves the real Keychain items alone.
final class KeychainServiceTests: XCTestCase {
    func testRealRunUsesTheRealService() {
        XCTAssertEqual(Keychain.service(mode: .real), "com.fnspeak.FnSpeak.api-keys")
    }

    func testStandInDataFolderUsesItsOwnService() {
        let service = Keychain.service(mode: .standIn(URL(fileURLWithPath: "/tmp/somewhere")))
        XCTAssertNotEqual(service, "com.fnspeak.FnSpeak.api-keys")
        XCTAssertNotEqual(Keychain.service(mode: .refused("no")), "com.fnspeak.FnSpeak.api-keys")
    }
}
