// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Contacts
import XCTest
@testable import FnSpeak

/// The redesigned onboarding's decisions: which mode is recommended, what
/// the Cloud card says about plans, and how each connector row reads.
final class OnboardingChoicesTests: XCTestCase {
    // MARK: - Recommended mode

    /// The core's rule, the one the diagnostics report prints: Local on
    /// Apple silicon with 16 GB or more, Cloud otherwise.
    func testLocalOnAppleSiliconWithSixteenGigabytes() {
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 16, appleSilicon: true), "local")
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 24, appleSilicon: true), "local")
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 128, appleSilicon: true), "local")
    }

    /// A 16 GB Mac can report a little under 16; 8 GB never gets close.
    func testTheMemoryEdge() {
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 15.6, appleSilicon: true), "local")
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 15.4, appleSilicon: true), "cloud")
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 8, appleSilicon: true), "cloud")
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 0, appleSilicon: true), "cloud")
    }

    /// Intel Macs get Cloud however much memory they have.
    func testIntelGetsCloud() {
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 64, appleSilicon: false), "cloud")
        XCTAssertEqual(ModeRecommendation.choice(memoryGb: 8, appleSilicon: false), "cloud")
    }

    /// The card reads the hardware check's own answer, not a second rule.
    func testTheCardUsesTheHardwareCheck() {
        let local = Hardware(totalMemoryGb: 4, appleSilicon: false, gpuMemoryGb: nil, recommendedMode: .local)
        XCTAssertEqual(ModeRecommendation.choice(for: local), "local")
        let cloud = Hardware(totalMemoryGb: 64, appleSilicon: true, gpuMemoryGb: nil, recommendedMode: .cloud)
        XCTAssertEqual(ModeRecommendation.choice(for: cloud), "cloud")
    }

    func testTheReasonNamesTheMemoryOrTheChip() {
        let big = ModeRecommendation.reason(memoryGb: 32, appleSilicon: true, recommended: "local")
        XCTAssertTrue(big.contains("32 GB"), big)
        let small = ModeRecommendation.reason(memoryGb: 8, appleSilicon: true, recommended: "cloud")
        XCTAssertTrue(small.contains("8 GB"), small)
        let intel = ModeRecommendation.reason(memoryGb: 16, appleSilicon: false, recommended: "cloud")
        XCTAssertTrue(intel.contains("Intel"), intel)
    }

    // MARK: - The Cloud card's plan

    func testSignedOutIsAskedToSignIn() {
        XCTAssertEqual(CloudPlanState.of(signedIn: false, email: nil, plan: nil), .signedOut)
        // A plan left over from before sign-out isn't shown.
        let plan = ServerClient.Plan(summary: "Something", detail: nil, progress: nil, actions: nil)
        XCTAssertEqual(CloudPlanState.of(signedIn: false, email: nil, plan: plan), .signedOut)
    }

    /// The words and buttons are the server's; nothing is made up here.
    func testThePlanIsTheServers() {
        let actions = [ServerClient.Plan.Action(id: "a", title: "Start FnSpeak Cloud")]
        let plan = ServerClient.Plan(summary: "Server wording", detail: nil, progress: nil, actions: actions)
        XCTAssertEqual(CloudPlanState.of(signedIn: true, email: "a@b.co", plan: plan),
                       .plan(summary: "Server wording", actions: actions))
    }

    func testAServerWithoutPlansJustSaysSignedIn() {
        XCTAssertEqual(CloudPlanState.of(signedIn: true, email: "a@b.co", plan: nil), .signedIn(email: "a@b.co"))
        let empty = ServerClient.Plan(summary: nil, detail: nil, progress: nil, actions: nil)
        XCTAssertEqual(CloudPlanState.of(signedIn: true, email: nil, plan: empty), .signedIn(email: nil))
    }

    // MARK: - Connectors

    func testCalendarsAndMeetingServicesOnlyWithMeetings() {
        XCTAssertEqual(OnboardingConnector.shown(meetings: false), [.contacts, .notesFolder, .appleNotes])
        XCTAssertEqual(OnboardingConnector.shown(meetings: true),
                       [.appleCalendar, .google, .outlook, .contacts, .notesFolder, .appleNotes])
    }

    private let google = CalendarAccount(id: "g", service: .google, label: "sam@example.com", calendars: 2)

    func testAppleCalendarIsConnectedOnceCalendarsAreAllowed() {
        XCTAssertEqual(OnboardingConnector.appleCalendar.calendarState(access: .notAsked, accounts: [], guiding: false), .off)
        XCTAssertEqual(OnboardingConnector.appleCalendar.calendarState(access: .allowed, accounts: [], guiding: false), .connected(nil))
        XCTAssertEqual(OnboardingConnector.appleCalendar.calendarState(access: .refused, accounts: [], guiding: false), .denied)
    }

    func testGoogleIsConnectedWhenItsAccountIsThere() {
        let connected = OnboardingConnector.google.calendarState(access: .allowed, accounts: [google], guiding: false)
        XCTAssertEqual(connected, .connected("sam@example.com"))
        // Allowed, no Google account yet.
        XCTAssertEqual(OnboardingConnector.google.calendarState(access: .allowed, accounts: [], guiding: false), .off)
        // Connect was pressed: waiting for the account in System Settings.
        XCTAssertEqual(OnboardingConnector.google.calendarState(access: .allowed, accounts: [], guiding: true), .waiting)
        XCTAssertEqual(OnboardingConnector.google.calendarState(access: .refused, accounts: [], guiding: true), .denied)
        // Someone else's account doesn't count.
        XCTAssertEqual(OnboardingConnector.outlook.calendarState(access: .allowed, accounts: [google], guiding: false), .off)
    }

    func testContactsFollowWhatMacOSSays() {
        XCTAssertEqual(OnboardingConnector.contactsState(.notDetermined), .off)
        XCTAssertEqual(OnboardingConnector.contactsState(.authorized), .connected(nil))
        XCTAssertEqual(OnboardingConnector.contactsState(.denied), .denied)
        XCTAssertEqual(OnboardingConnector.contactsState(.restricted), .denied)
    }

    func testTheNotesFolderShowsWhereItIs() {
        XCTAssertEqual(OnboardingConnector.folderState(path: ""), .off)
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        XCTAssertEqual(OnboardingConnector.folderState(path: home + "/Vault"), .connected("~/Vault"))
    }

    func testAppleNotes() {
        XCTAssertEqual(OnboardingConnector.notesState(.unknown), .off)
        XCTAssertEqual(OnboardingConnector.notesState(.allowed), .connected(nil))
        XCTAssertEqual(OnboardingConnector.notesState(.refused), .denied)
    }

    // MARK: - The step

    func testTheConnectorsStepNeverBlocks() {
        XCTAssertTrue(OnboardingModels.canContinue(from: .connectors, micGranted: true, choice: "local", speechModelReady: false))
        XCTAssertEqual(OnboardingModels.continueTitle(on: .connectors, connectedAny: false), "Skip")
        XCTAssertEqual(OnboardingModels.continueTitle(on: .connectors, connectedAny: true), "Continue")
        XCTAssertEqual(OnboardingModels.continueTitle(on: .cleanup, connectedAny: false), "Continue")
    }
}
