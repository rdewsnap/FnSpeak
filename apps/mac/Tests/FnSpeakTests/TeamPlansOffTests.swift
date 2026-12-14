// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Team plans aren't on sale yet: whatever the server lists, the app offers
/// no way to buy or start one, and no way to create a team on FnSpeak
/// Cloud. Teams someone is already on still show.
final class TeamPlansOffTests: XCTestCase {
    private let personal = ServerClient.Plan.Action(id: "upgrade_yearly", title: "Upgrade to yearly")
    private let teamsById = ServerClient.Plan.Action(id: "teams_checkout", title: "Start a plan for your company")
    private let teamsByTitle = ServerClient.Plan.Action(id: "b2", title: "Start a Teams plan")

    private var plan: ServerClient.Plan {
        ServerClient.Plan(summary: "Free", detail: nil, progress: nil, actions: [personal, teamsById, teamsByTitle])
    }

    func testTeamPlansAreOff() {
        XCTAssertFalse(ServerClient.Plan.offersTeamPlans)
    }

    func testTheAccountPageShowsNoTeamPlan() {
        XCTAssertEqual(plan.offeredActions, [personal])
    }

    func testOnboardingShowsNoTeamPlan() {
        XCTAssertEqual(CloudPlanState.of(signedIn: true, email: "a@example.com", plan: plan),
                       .plan(summary: "Free", actions: [personal]))
    }

    func testNoNewTeamOnCloud() {
        XCTAssertFalse(TeamsSection.offersNewTeams(onCloud: true))
        // A self-hosted server manages its own teams.
        XCTAssertTrue(TeamsSection.offersNewTeams(onCloud: false))
    }

    func testCloudStaysWhereItIs() {
        XCTAssertEqual(ServerClient.cloudURL, "https://cloud.fnspeak.com")
    }
}
