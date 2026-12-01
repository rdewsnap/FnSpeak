// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class WordPackLabelTests: XCTestCase {
    func testTheShippedListSaysWhatItIs() {
        XCTAssertEqual(WordPackLabel.title(id: "phone-apps", title: "Phone apps"), "Fix app and service names")
    }

    func testOtherPacksKeepTheirOwnTitle() {
        XCTAssertEqual(WordPackLabel.title(id: "medical", title: "Medical terms"), "Fix names from the Medical terms list")
    }
}
