// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A dictation into a password box is typed and kept nowhere.
final class PrivateDictationTests: XCTestCase {
    func testSecureInputOrAKnownPasswordFieldMakesItPrivate() {
        XCTAssertTrue(PrivateDictation.isPrivate(secureInput: true, passwordFocus: false))
        XCTAssertTrue(PrivateDictation.isPrivate(secureInput: true, passwordFocus: nil))
        XCTAssertTrue(PrivateDictation.isPrivate(secureInput: false, passwordFocus: true))
        XCTAssertFalse(PrivateDictation.isPrivate(secureInput: false, passwordFocus: false))
        // An app too slow to say is taken for a password box, as everywhere.
        XCTAssertTrue(PrivateDictation.isPrivate(secureInput: false, passwordFocus: nil))
    }

    func testAPrivateDictationIsNotInTheRecents() {
        let recents = RecentDictations()
        var context = Context(appId: "com.google.Chrome", appName: "Chrome", windowTitle: "", url: nil, textBefore: "", style: nil)
        context.secure = true
        PrivateDictation.remember("hunter two", context: context, in: recents)
        XCTAssertTrue(recents.items.isEmpty)
        context.secure = false
        PrivateDictation.remember("See you at noon.", context: context, in: recents)
        XCTAssertEqual(recents.items.map(\.text), ["See you at noon."])
    }

    func testTheLogLineSaysNothingOfTheText() {
        XCTAssertEqual(PrivateDictation.logLine, "Dictation in a secure field, not kept")
    }

    func testAPasswordWithNoModelHereSaysWhy() {
        XCTAssertTrue(OfflineModels.message(for: OfflineModels.secureFieldCode).contains("Password fields"))
        XCTAssertFalse(PrivateDictation.notTyped.isEmpty)
    }
}
