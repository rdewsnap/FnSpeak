// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// What a call is shown with: the service's own logo when it's bundled, else
/// the icon of the native app the call is in, else a plain camera. Never the
/// browser a web call happens to be in.
final class ServiceLogoTests: XCTestCase {
    func testBundledLogoForAKnownService() {
        XCTAssertEqual(ServiceLogo.choose(service: "Google Meet", bundled: ["service-google-meet"], app: nil),
                       .logo("service-google-meet"))
    }

    func testBundledLogoBeatsTheApp() {
        XCTAssertEqual(ServiceLogo.choose(service: "Zoom", bundled: ["service-zoom"], app: "us.zoom.xos"),
                       .logo("service-zoom"))
    }

    func testAppNamesFindTheirService() {
        XCTAssertEqual(ServiceLogo.choose(service: "zoom.us", bundled: ["service-zoom"], app: nil), .logo("service-zoom"))
        XCTAssertEqual(ServiceLogo.service(named: "zoom.us"), "Zoom")
        XCTAssertEqual(ServiceLogo.service(named: "Zoom"), "Zoom")
        XCTAssertEqual(ServiceLogo.service(named: "Microsoft Teams"), "Teams")
        XCTAssertEqual(ServiceLogo.service(named: "Microsoft Teams (work or school)"), "Teams")
        XCTAssertEqual(ServiceLogo.service(named: "Teams"), "Teams")
        XCTAssertEqual(ServiceLogo.service(named: "Cisco Webex Meetings"), "Webex")
        XCTAssertEqual(ServiceLogo.service(named: "Webex"), "Webex")
        XCTAssertEqual(ServiceLogo.service(named: "FaceTime"), "FaceTime")
        XCTAssertEqual(ServiceLogo.service(named: "Google Meet"), "Google Meet")
    }

    func testServicesWithoutALogoAreNotGuessed() {
        XCTAssertNil(ServiceLogo.service(named: "Whereby"))
        XCTAssertNil(ServiceLogo.service(named: "Google Chrome"))
        XCTAssertNil(ServiceLogo.service(named: ""))
    }

    func testNativeAppWhenNoLogoIsBundled() {
        XCTAssertEqual(ServiceLogo.choose(service: "Zoom", bundled: [], app: "us.zoom.xos"), .app("us.zoom.xos"))
        XCTAssertEqual(ServiceLogo.choose(service: "Teams", bundled: [], app: "com.microsoft.teams2"), .app("com.microsoft.teams2"))
        XCTAssertEqual(ServiceLogo.choose(service: "Slack", bundled: [], app: "com.tinyspeck.slackmacgap"),
                       .app("com.tinyspeck.slackmacgap"))
    }

    func testABrowserIsNeverTheIcon() {
        for browser in ["com.google.Chrome", "com.apple.Safari", "company.thebrowser.Browser", "org.mozilla.firefox"] {
            XCTAssertEqual(ServiceLogo.choose(service: "Google Meet", bundled: [], app: browser), .glyph, browser)
            XCTAssertEqual(ServiceLogo.choose(service: nil, bundled: [], app: browser), .glyph, browser)
        }
    }

    func testUnknownServiceGetsTheCamera() {
        XCTAssertEqual(ServiceLogo.choose(service: "Whereby", bundled: [], app: nil), .glyph)
        XCTAssertEqual(ServiceLogo.choose(service: nil, bundled: [], app: nil), .glyph)
    }

    /// A fork without the logos folder: every known service falls back.
    func testNoLogosFolder() {
        XCTAssertEqual(ServiceLogo.choose(service: "Google Meet", bundled: [], app: nil), .glyph)
        XCTAssertEqual(ServiceLogo.choose(service: "FaceTime", bundled: [], app: "com.apple.FaceTime"), .app("com.apple.FaceTime"))
    }

    /// A logo file for one service is never used for another.
    func testLogoOnlyForItsOwnService() {
        XCTAssertEqual(ServiceLogo.choose(service: "Teams", bundled: ["service-zoom"], app: nil), .glyph)
    }
}
