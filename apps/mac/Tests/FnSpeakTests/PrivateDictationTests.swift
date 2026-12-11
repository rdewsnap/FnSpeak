// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A dictation into a password box is typed and kept nowhere.
final class PrivateDictationTests: XCTestCase {
    func testSecureInputOrAKnownPasswordFieldIsKnownPrivate() {
        XCTAssertEqual(PrivateDictation.privacy(secureInput: true, passwordFocus: false), .known)
        XCTAssertEqual(PrivateDictation.privacy(secureInput: true, passwordFocus: nil), .known)
        XCTAssertEqual(PrivateDictation.privacy(secureInput: false, passwordFocus: true), .known)
        XCTAssertEqual(PrivateDictation.privacy(secureInput: false, passwordFocus: false), .none)
    }

    func testAnAppTooSlowToSayIsKeptNowhereButMayUseCloud() {
        XCTAssertEqual(PrivateDictation.privacy(secureInput: false, passwordFocus: nil), .unsure)
        var context = Context(appId: "com.example.slow", appName: "", windowTitle: "", url: nil, textBefore: "", style: nil)
        PrivateDictation.apply(.unsure, to: &context)
        XCTAssertTrue(context.secure, "kept nowhere")
        XCTAssertTrue(context.secureUnsure, "the core may send it to Cloud with no model here")
        PrivateDictation.apply(.known, to: &context)
        XCTAssertTrue(context.secure)
        XCTAssertFalse(context.secureUnsure, "known: this Mac only")
        PrivateDictation.apply(.none, to: &context)
        XCTAssertFalse(context.secure || context.secureUnsure)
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
