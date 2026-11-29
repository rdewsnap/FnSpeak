// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Styles are stored by name, and each kind of app has a default style.
final class WritingStyleTests: XCTestCase {
    func testOldProseSettingReadsAsProfessional() {
        XCTAssertEqual(WritingStyle(rawValue: "prose"), .professional)
        XCTAssertEqual(WritingStyle.professional.rawValue, "professional")
    }

    func testEveryStyleRoundTripsByName() {
        XCTAssertEqual(WritingStyle.allCases.count, 5)
        for style in WritingStyle.allCases {
            XCTAssertEqual(WritingStyle(rawValue: style.rawValue), style)
        }
    }

    func testAppsFallIntoTheirKind() {
        XCTAssertEqual(AppCategory.of("com.apple.mail"), .email)
        XCTAssertEqual(AppCategory.of("com.apple.Notes"), .notes)
        XCTAssertEqual(AppCategory.of("com.fnspeak.FnSpeak"), .notes)
        XCTAssertEqual(AppCategory.of("notion.id"), .documents)
    }

    func testEachKindHasItsOwnDefault() {
        XCTAssertEqual(AppCategory.allCases.count, 5)
        XCTAssertEqual(AppCategory.email.defaultStyle, .email)
        XCTAssertEqual(AppCategory.chat.defaultStyle, .casual)
        XCTAssertEqual(AppCategory.documents.defaultStyle, .professional)
        XCTAssertEqual(AppCategory.code.defaultStyle, .code)
        XCTAssertEqual(AppCategory.notes.defaultStyle, .notes)
    }
}
