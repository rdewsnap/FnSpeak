// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// "Help improve FnSpeak": what goes to the server, what comes back, and
/// when the switch is shown at all.
final class ImprovementSharingTests: XCTestCase {
    private let client = ServerClient(baseURL: URL(string: "https://cloud.fnspeak.com")!, token: "fst_test")

    private func me(_ json: String) throws -> ServerClient.Me {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(ServerClient.Me.self, from: Data(json.utf8))
    }

    private let user = #""user":{"id":"u1","email":"sam@example.com"},"teams":[]"#

    func testTurningItOnIsAPatchToMeWithOneField() throws {
        for on in [true, false] {
            let request = try client.shareImprovementRequest(on)
            XCTAssertEqual(request.httpMethod, "PATCH")
            XCTAssertEqual(request.url?.absoluteString, "https://cloud.fnspeak.com/v1/me")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer fst_test")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/json")
            let body = try XCTUnwrap(request.httpBody)
            let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
            XCTAssertEqual(sent.keys.sorted(), ["share_improvement"])
            XCTAssertEqual(sent["share_improvement"] as? Bool, on)
        }
    }

    func testSignedOutThereIsNoRequest() {
        let signedOut = ServerClient(baseURL: URL(string: "https://cloud.fnspeak.com")!, token: nil)
        XCTAssertThrowsError(try signedOut.shareImprovementRequest(true))
    }

    func testMeCarriesTheSettingWhenTheServerHasIt() throws {
        XCTAssertEqual(try me("{\(user),\"share_improvement\":true}").shareImprovement, true)
        XCTAssertEqual(try me("{\(user),\"share_improvement\":false}").shareImprovement, false)
        XCTAssertNil(try me("{\(user)}").shareImprovement, "an older server")
    }

    func testTheAnswerToTheChangeIsReadIfItSaysSo() {
        XCTAssertEqual(ServerClient.shareImprovement(in: Data(#"{"share_improvement":false}"#.utf8)), false)
        XCTAssertEqual(ServerClient.shareImprovement(in: Data("{\(user),\"share_improvement\":true}".utf8)), true)
        XCTAssertNil(ServerClient.shareImprovement(in: Data("{}".utf8)))
        XCTAssertNil(ServerClient.shareImprovement(in: Data()))
    }

    func testTheSwitchIsOnlyForSignedInFnSpeakCloudAccountsOnServersThatKnowIt() throws {
        let knows = try me("{\(user),\"share_improvement\":false}")
        let older = try me("{\(user)}")
        typealias A = AccountController
        XCTAssertTrue(A.showsImprovementSwitch(signedIn: true, onFnSpeakCloud: true, me: knows))
        XCTAssertFalse(A.showsImprovementSwitch(signedIn: false, onFnSpeakCloud: true, me: knows), "signed out")
        XCTAssertFalse(A.showsImprovementSwitch(signedIn: true, onFnSpeakCloud: false, me: knows), "a self-hosted server")
        XCTAssertFalse(A.showsImprovementSwitch(signedIn: true, onFnSpeakCloud: true, me: older), "the server lacks the field")
        XCTAssertFalse(A.showsImprovementSwitch(signedIn: true, onFnSpeakCloud: true, me: nil), "not loaded yet")
    }
}
