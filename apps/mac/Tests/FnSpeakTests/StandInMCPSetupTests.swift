// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A test run never writes an AI app's MCP config: the server it would add
/// reads the real data, and the config is the real app's own.
final class StandInMCPSetupTests: XCTestCase {
    func testOnlyARealRunWritesClientConfigs() {
        XCTAssertTrue(MCPSetup.writesClientConfigs(.real))
        XCTAssertFalse(MCPSetup.writesClientConfigs(.standIn(URL(fileURLWithPath: "/tmp/standin"))))
        XCTAssertFalse(MCPSetup.writesClientConfigs(.refused("no")))
    }

    /// A test run never opens an AI app's config: no path, never
    /// connected, nothing primed, and the page suggests the default.
    func testATestRunReadsNoClientConfig() {
        let standIn = TestData.Mode.standIn(URL(fileURLWithPath: "/tmp/standin"))
        for client in MCPSetup.Client.allCases {
            XCTAssertNil(client.configFile(mode: standIn), client.label)
            XCTAssertNil(client.configFile(mode: .refused("no")), client.label)
            // This test process is a stand-in too.
            XCTAssertFalse(client.isConnected, client.label)
            XCTAssertFalse(client.canAddForYou, client.label)
        }
        XCTAssertNotNil(MCPSetup.Client.cursor.configFile(mode: .real))
        XCTAssertNil(MCPSetup.Client.other.configFile(mode: .real))
        MCPSetup.primeConnected()
        XCTAssertFalse(MCPSetup.isConnected)
        XCTAssertFalse(MCPSetup.isConnectedLately)
        XCTAssertEqual(MCPSetup.Client.suggested, .claudeDesktop)
    }

    /// Every client that can be set up for you refuses on a stand-in before
    /// it reads or writes anything; this test run is one.
    func testAddRefusesOnAStandIn() {
        let standIn = TestData.Mode.standIn(URL(fileURLWithPath: "/tmp/standin"))
        for client in MCPSetup.Client.allCases {
            XCTAssertEqual(client.add(allowWrite: true, mode: standIn), MCPSetup.notOnATestRun, client.label)
            XCTAssertEqual(client.add(allowWrite: false), MCPSetup.notOnATestRun, client.label)
        }
    }
}
