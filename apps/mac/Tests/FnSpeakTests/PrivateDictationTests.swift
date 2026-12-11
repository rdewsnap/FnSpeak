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

    func testUnsureBecomesKnownOncePasswordsAreSeen() {
        XCTAssertEqual(PrivateDictation.combine(.unsure, .known, atRelease: false, sawSecureInput: false), .known)
        XCTAssertEqual(PrivateDictation.combine(.unsure, .unsure, atRelease: false, sawSecureInput: true), .known)
        XCTAssertEqual(PrivateDictation.combine(.none, .known, atRelease: true, sawSecureInput: false), .known)
        // Known never goes back.
        XCTAssertEqual(PrivateDictation.combine(.known, .none, atRelease: true, sawSecureInput: false), .known)
    }

    func testAnUnsureStartIsOrdinaryWhenTheAppSaysNoAtRelease() {
        XCTAssertEqual(PrivateDictation.combine(.unsure, .none, atRelease: true, sawSecureInput: false), .none)
        // Not before release, and not once the lock was seen.
        XCTAssertEqual(PrivateDictation.combine(.unsure, .none, atRelease: false, sawSecureInput: false), .unsure)
        XCTAssertEqual(PrivateDictation.combine(.unsure, .none, atRelease: true, sawSecureInput: true), .known)
        XCTAssertEqual(PrivateDictation.combine(.unsure, .unsure, atRelease: true, sawSecureInput: false), .unsure)
    }

    func testTheContextSaysWhichKindAndTheEngineIsToldTheSame() {
        var context = Context(appId: "", appName: "", windowTitle: "", url: nil, textBefore: "")
        XCTAssertEqual(PrivateDictation.of(context), .none)
        PrivateDictation.apply(.unsure, to: &context)
        XCTAssertEqual(PrivateDictation.of(context), .unsure)
        XCTAssertEqual(PrivateDictation.engine(.unsure), .unsure)
        PrivateDictation.apply(.known, to: &context)
        XCTAssertEqual(PrivateDictation.of(context), .known)
        XCTAssertEqual(PrivateDictation.engine(.known), .known)
        XCTAssertEqual(PrivateDictation.engine(.none), .ordinary)
    }

    func testARoleReadThatTimesOutIsUnsure() {
        let ok = AXError.success, slow = AXError.cannotComplete
        XCTAssertEqual(ContextReader.passwordAnswer(role: ("AXTextField" as CFString, ok), subrole: (nil, ok)), false)
        XCTAssertNil(ContextReader.passwordAnswer(role: (nil, slow), subrole: (nil, ok)))
        XCTAssertNil(ContextReader.passwordAnswer(role: ("AXTextField" as CFString, ok), subrole: (nil, slow)))
        // Either read saying password is enough.
        XCTAssertEqual(ContextReader.passwordAnswer(role: (nil, slow), subrole: ("AXSecureTextField" as CFString, ok)), true)
    }

    func testAnotherFieldsNoAtReleaseLeavesAnUnsureStartUnsure() {
        XCTAssertEqual(PrivateDictation.combine(.unsure, .none, atRelease: true, sawSecureInput: false, inStartField: false), .unsure)
        XCTAssertEqual(PrivateDictation.combine(.unsure, .none, atRelease: true, sawSecureInput: false, inStartField: true), .none)
    }
}
