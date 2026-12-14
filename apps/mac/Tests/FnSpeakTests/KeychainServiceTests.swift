// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A run on a stand-in data folder leaves the real Keychain items alone.
final class KeychainServiceTests: XCTestCase {
    func testRealRunUsesTheRealService() {
        XCTAssertEqual(Keychain.service(environment: [:]), "com.fnspeak.FnSpeak.api-keys")
        XCTAssertEqual(Keychain.service(environment: ["FNSPEAK_DATA_DIR": ""]), "com.fnspeak.FnSpeak.api-keys")
    }

    func testStandInDataFolderUsesItsOwnService() {
        let service = Keychain.service(environment: ["FNSPEAK_DATA_DIR": "/tmp/somewhere"])
        XCTAssertNotEqual(service, "com.fnspeak.FnSpeak.api-keys")
    }
}
