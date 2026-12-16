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

    func testOnlyThePausedCodeReadsAsPaused() {
        // A subscriber sent to Manage billing, or a portal that failed, keeps
        // the server's own words.
        for status in [403, 409, 410, 503] {
            let error = ServerError.from(status: status, data: body("conflict", "Use Manage billing to change your plan."))
            XCTAssertNil(AccountController.purchaseNotice(for: error), "\(status)")
        }
        // The code only counts on the status the server sends it with.
        XCTAssertEqual(ServerError.from(status: 401, data: body("purchases_paused", "x")), .signedOut)
        XCTAssertNil(AccountController.purchaseNotice(for: ServerError.from(status: 500, data: body("purchases_paused", "x"))))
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
