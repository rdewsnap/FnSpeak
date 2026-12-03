// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class ConnectorStateTests: XCTestCase {
    private let google = CalendarAccount(id: "g", service: .google, label: "sam@example.com", calendars: 3)
    private let work = CalendarAccount(id: "o", service: .outlook, label: "sam@work.example", calendars: 1)
    private let icloud = CalendarAccount(id: "i", service: .other, label: "iCloud", calendars: 2)
    private let local = CalendarAccount(id: "l", service: .other, label: "On this Mac", calendars: 1)

    // MARK: Calendars

    func testAppleCalendarFollowsCalendarAccess() {
        XCTAssertEqual(ConnectorStates.appleCalendar(access: .notAsked, accounts: [], ignored: []), .notConnected)
        XCTAssertEqual(ConnectorStates.appleCalendar(access: .refused, accounts: [], ignored: []), .denied)
        XCTAssertEqual(ConnectorStates.appleCalendar(access: .allowed, accounts: [google], ignored: []), .connected([]))
        XCTAssertEqual(ConnectorStates.appleCalendar(access: .allowed, accounts: [google, icloud, local], ignored: []),
                       .connected(["iCloud", "On this Mac"]))
    }

    func testAppleCalendarShowsOnlyTheAccountsInUse() {
        XCTAssertEqual(ConnectorStates.appleCalendar(access: .allowed, accounts: [icloud, local], ignored: ["l"]), .connected(["iCloud"]))
        XCTAssertEqual(ConnectorStates.appleCalendar(access: .allowed, accounts: [icloud, local], ignored: ["i", "l"]),
                       .off(["iCloud", "On this Mac"]))
    }

    func testGoogleAndOutlookNeedAnAccountOfTheirKind() {
        XCTAssertEqual(ConnectorStates.calendarService(.google, access: .allowed, accounts: [icloud], ignored: []), .notConnected)
        XCTAssertEqual(ConnectorStates.calendarService(.google, access: .allowed, accounts: [google, work], ignored: []),
                       .connected(["sam@example.com"]))
        XCTAssertEqual(ConnectorStates.calendarService(.outlook, access: .allowed, accounts: [google, work], ignored: []),
                       .connected(["sam@work.example"]))
        XCTAssertEqual(ConnectorStates.calendarService(.google, access: .allowed, accounts: [google], ignored: ["g"]),
                       .off(["sam@example.com"]))
    }

    func testARefusedCalendarIsDeniedForEveryService() {
        XCTAssertEqual(ConnectorStates.calendarService(.google, access: .refused, accounts: [], ignored: []), .denied)
        XCTAssertEqual(ConnectorStates.calendarService(.outlook, access: .refused, accounts: [], ignored: []), .denied)
        XCTAssertEqual(ConnectorStates.calendarService(.google, access: .notAsked, accounts: [], ignored: []), .notConnected)
    }

    // MARK: Contacts, Apple Notes, AI

    func testContacts() {
        XCTAssertEqual(ConnectorStates.contacts(.notAsked, indexing: true), .notConnected)
        XCTAssertEqual(ConnectorStates.contacts(.refused, indexing: true), .denied)
        XCTAssertEqual(ConnectorStates.contacts(.allowed, indexing: true), .connected([]))
        XCTAssertEqual(ConnectorStates.contacts(.allowed, indexing: false), .notConnected)
    }

    func testAppleNotes() {
        XCTAssertEqual(ConnectorStates.appleNotes(.allowed, folder: "Work"), .connected(["Work"]))
        XCTAssertEqual(ConnectorStates.appleNotes(.allowed, folder: "  "), .connected(["FnSpeak"]))
        XCTAssertEqual(ConnectorStates.appleNotes(.refused, folder: "Work"), .denied)
        XCTAssertEqual(ConnectorStates.appleNotes(.unknown, folder: "Work"), .notConnected)
    }

    func testAIAssistants() {
        XCTAssertEqual(ConnectorStates.aiAssistants(connected: true), .connected([]))
        XCTAssertEqual(ConnectorStates.aiAssistants(connected: false), .notConnected)
    }

    // MARK: The folder

    private func folder(notes: String = "", meetings: String = "/Users/sam/Documents", chosen: Bool = false,
                        sendNotes: Bool = true, sendMeetings: Bool = false) -> FolderConnection {
        FolderConnection(notesFolder: notes, meetingsFolder: meetings, meetingsFolderChosen: chosen,
                         sendNotes: sendNotes, sendMeetings: sendMeetings)
    }

    func testTheFolderIsConnectedWhileNotesOrMeetingsUseIt() {
        XCTAssertEqual(ConnectorStates.folder(folder()) { _ in .ok }, .notConnected)
        XCTAssertEqual(ConnectorStates.folder(folder(notes: "/Users/sam/Vault")) { _ in .ok }, .connected(["Vault"]))
        // Saving meetings as before, with no notes folder, still counts.
        XCTAssertEqual(ConnectorStates.folder(folder(sendMeetings: true)) { _ in .ok }, .connected(["Documents"]))
        XCTAssertEqual(ConnectorStates.folder(folder(notes: "/Users/sam/Vault", meetings: "/Users/sam/Meetings", chosen: true,
                                                     sendMeetings: true)) { _ in .ok },
                       .connected(["Vault", "Meetings"]))
    }

    func testAMissingFolderIsAProblemNotSilence() {
        let state = ConnectorStates.folder(folder(notes: "/Volumes/Gone/Vault")) { _ in .missing }
        guard case .problem(let names, let message) = state else { return XCTFail("expected a problem, got \(state)") }
        XCTAssertEqual(names, ["Vault"])
        XCTAssertEqual(message, FolderHealth.missing.message)
        XCTAssertTrue(state.isConnected)
    }

    func testStateTags() {
        XCTAssertEqual(ConnectorState.off(["a"]).tags, ["a"])
        XCTAssertEqual(ConnectorState.denied.tags, [])
        XCTAssertFalse(ConnectorState.off(["a"]).isConnected)
        XCTAssertFalse(ConnectorState.denied.isConnected)
    }
}
