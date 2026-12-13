// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Deleting the account: the request that goes out, and what each answer
/// means for the app.
final class DeleteAccountTests: XCTestCase {
    private let client = ServerClient(baseURL: URL(string: "https://cloud.fnspeak.com")!, token: "fst_test")

    private func error(_ code: String, _ message: String) -> Data {
        Data(#"{"error":{"code":"\#(code)","message":"\#(message)"}}"#.utf8)
    }

    func testTheRequestIsADeleteOfMeWithTheConfirmation() throws {
        let request = try client.deleteAccountRequest()
        XCTAssertEqual(request.httpMethod, "DELETE")
        XCTAssertEqual(request.url?.absoluteString, "https://cloud.fnspeak.com/v1/me")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer fst_test")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/json")
        let body = try XCTUnwrap(request.httpBody)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: String])
        XCTAssertEqual(sent, ["confirm": "delete my account"])
    }

    func testSignedOutThereIsNoRequest() {
        let signedOut = ServerClient(baseURL: URL(string: "https://cloud.fnspeak.com")!, token: nil)
        XCTAssertThrowsError(try signedOut.deleteAccountRequest())
    }

    func testNoContentMeansDeleted() {
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 204, data: Data()), .deleted)
    }

    /// The token is already dead, so there is nothing left to stay signed in
    /// to, but the app can't say the account is gone.
    func testUnauthorizedSignsOutWithoutSayingDeleted() {
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 401, data: error("unauthorized", "missing or invalid API token")),
                       .signedOut("You're signed out. We couldn't confirm your account was deleted; sign in and try again if it still exists."))
    }

    /// A captive portal or proxy answering 200 must not sign anyone out.
    func testOnlyNoContentMeansDeleted() {
        for status in [200, 201, 202] {
            XCTAssertEqual(ServerClient.deleteAccountOutcome(status: status, data: Data("<html>Welcome to the hotel wifi</html>".utf8)),
                           .failed(ServerClient.deleteAccountFallback))
        }
    }

    func testPayingForATeamShowsTheServersMessage() {
        let message = "You pay for a team that has other members. Cancel the team plan or have someone else take over billing before deleting your account."
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 409, data: error("team_billing", message)), .failed(message))
    }

    func testATeamWithMembersShowsTheServersMessage() {
        let message = "Remove the other members of your team, or make one of them the owner, before deleting your account."
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 409, data: error("team_has_members", message)), .failed(message))
    }

    func testBillingTroubleShowsTheServersMessage() {
        let message = "We couldn't cancel your subscription just now. Try again in a few minutes."
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 503, data: error("billing_unavailable", message)), .failed(message))
    }

    func testAnOlderServerSaysItCant() {
        for status in [404, 405] {
            XCTAssertEqual(ServerClient.deleteAccountOutcome(status: status, data: Data()),
                           .failed("This server doesn't support deleting accounts yet."))
            XCTAssertEqual(ServerClient.deleteAccountOutcome(status: status, data: error("not_found", "not found")),
                           .failed("This server doesn't support deleting accounts yet."))
        }
    }

    /// No status codes or server internals reach the screen.
    func testAnythingElseGetsAPlainMessage() {
        let plain = ServerClient.deleteAccountOutcome(status: 500, data: error("internal", "internal error"))
        XCTAssertEqual(plain, .failed("Couldn't delete your account. Try again in a few minutes."))
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 502, data: Data("<html>Bad gateway</html>".utf8)), plain)
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 400, data: Data()), plain)
    }

    /// A 400 would mean the app sent the wrong body; its wording is about the API, not for people.
    func testABadRequestGetsThePlainMessage() {
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 400, data: error("bad_request", "to delete this account, send no body")),
                       .failed(ServerClient.deleteAccountFallback))
    }

    func testAServerMessageIsCapitalized() {
        XCTAssertEqual(ServerClient.deleteAccountOutcome(status: 409, data: error("conflict", "remove the others first")), .failed("Remove the others first"))
    }

    func testTheSheetSaysWhatHappens() {
        XCTAssertEqual(DeleteAccountSheet.title, "Delete your FnSpeak account?")
        XCTAssertEqual(DeleteAccountSheet.lines, [
            "This deletes your account, your synced notes and meetings, and your team glossary and snippets on the server. It can't be undone.",
            "If you have a FnSpeak Cloud subscription, it won't renew. You've already paid for this period, so there's no refund, but your account and its data are deleted now.",
            "Dictation history and notes stored on this Mac stay here. You can delete them in Settings.",
        ])
    }
}
