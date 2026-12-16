// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// While Cloud checkouts are switched off on the server, pressing "Get Cloud"
/// says so calmly instead of showing an error.
final class PurchasesPausedTests: XCTestCase {
    private func body(_ code: String?, _ message: String?) -> Data {
        var error: [String: String] = [:]
        if let code { error["code"] = code }
        if let message { error["message"] = message }
        return try! JSONSerialization.data(withJSONObject: ["error": error])
    }

    func testThePausedCodeIsReadAsPaused() {
        let error = ServerError.from(status: 409, data: body("purchases_paused", "Cloud purchases are paused for now."))
        XCTAssertEqual(error, .purchasesPaused(message: "Cloud purchases are paused for now."))
    }

    func testAPausedCheckoutIsANoticeNotAnError() {
        let paused = ServerError.from(status: 409, data: body("purchases_paused", "Cloud purchases are paused until spring."))
        XCTAssertEqual(AccountController.purchaseNotice(for: paused), "Cloud purchases are paused until spring.")
        let noMessage = ServerError.from(status: 409, data: body("purchases_paused", nil))
        XCTAssertEqual(AccountController.purchaseNotice(for: noMessage), AccountController.purchasesPaused)
    }

    func testAnyCheckoutRefusalReadsAsPaused() {
        // However the server words it, a checkout it won't open right now
        // shouldn't look like something broke.
        for status in [403, 409, 410, 503] {
            let error = ServerError.from(status: status, data: body("conflict", "checkout is disabled"))
            XCTAssertEqual(AccountController.purchaseNotice(for: error), AccountController.purchasesPaused, "\(status)")
        }
        XCTAssertEqual(AccountController.purchaseNotice(for: ServerError.from(status: 503, data: Data())), AccountController.purchasesPaused)
    }

    func testOtherProblemsStillShowAsErrors() {
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.signedOut))
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.rateLimited))
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.network(URLError(.notConnectedToInternet))))
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.from(status: 500, data: Data())))
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.from(status: 400, data: body("bad_request", "unknown action"))))
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.unexpectedResponse))
    }

    func testThePausedTextIsCalm() {
        XCTAssertEqual(AccountController.purchasesPaused, "Cloud purchases are paused for now. Everything you already have keeps working.")
    }
}
