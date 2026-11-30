// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Which words read off the screen go to the core as possible names.
final class ScreenNamesTests: XCTestCase {
    func testCapitalisedWordsNearestFirstAndOnce() {
        let texts = ["Did Karpathy post the video?", "Sure. Karpathy and Sutskever both spoke.", "ok"]
        XCTAssertEqual(ScreenNames.words(in: texts), ["Did", "Karpathy", "Sure", "Sutskever"])
    }

    func testShortAndLowercaseWordsAreLeftOut() {
        XCTAssertEqual(ScreenNames.words(in: ["an AI by Bo", "lowercase only"]), [])
    }

    func testTheListIsCapped() {
        let letters = Array("abcdefghijklmnopqrstuvwxyz")
        var names: [String] = []
        for i in 0..<200 {
            names.append("Name\(letters[i % 26])\(letters[i / 26])")
        }
        let many = names.joined(separator: " ")
        XCTAssertEqual(ScreenNames.words(in: [many]).count, ScreenNames.maxWords)
    }
}
