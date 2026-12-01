// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The Self-hosting page and the iPhone link that sits in it until the
/// iPhone app is out.
final class SelfHostingTests: XCTestCase {
    func testSelfHostingIsASettingsPageAndIPhoneIsNot() {
        XCTAssertTrue(SettingsTab.settings.contains(.selfHosting))
        XCTAssertFalse(SettingsTab.settings.contains(.phone))
        XCTAssertEqual(SettingsTab.selfHosting.title, "Self-hosting")
    }

    func testTheIPhoneLinkIsComingSoonForEveryoneElse() {
        XCTAssertFalse(PhoneLinkSections.isAvailable(developer: false, linkOn: false))
    }

    func testTheDeveloperBuildKeepsTheWorkingLink() {
        XCTAssertTrue(PhoneLinkSections.isAvailable(developer: true, linkOn: false))
    }

    func testSomeoneWhoAlreadyTurnedItOnKeepsIt() {
        XCTAssertTrue(PhoneLinkSections.isAvailable(developer: false, linkOn: true))
    }
}
