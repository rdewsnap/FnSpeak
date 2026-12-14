// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Every Calendar and Contacts reader asks PersonalAccess first, and on a
/// stand-in (this test run is one) it says refused, so no real event or name
/// can reach a test run or a snapshot.
final class PersonalAccessTests: XCTestCase {
    private var sources: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FnSpeak")
    }

    func testRefusedWhenNotAllowed() {
        XCTAssertEqual(PersonalAccess.calendarStatus(allowed: false), .denied)
        XCTAssertEqual(PersonalAccess.contactsStatus(allowed: false), .denied)
        XCTAssertFalse(PersonalAccess.readsProjects(allowed: false))
        XCTAssertTrue(PersonalAccess.readsProjects(allowed: true))
    }

    func testEveryReaderSeesNoAccessOnThisStandIn() throws {
        guard ProcessInfo.processInfo.environment["FNSPEAK_STANDIN_PERSONAL_DATA"] != "1" else {
            throw XCTSkip("FNSPEAK_STANDIN_PERSONAL_DATA=1 asks for the real Calendar and Contacts")
        }
        XCTAssertEqual(PersonalAccess.calendarStatus(), .denied)
        XCTAssertEqual(PersonalAccess.contactsStatus(), .denied)
        XCTAssertFalse(MeetingCalendar.hasAccess)
        XCTAssertFalse(CalendarNotes.hasAccess)
        XCTAssertNil(MeetingCalendar.current())
        XCTAssertTrue(MeetingCalendar.upcoming().isEmpty)
        XCTAssertTrue(CalendarAccounts.all().isEmpty)
        XCTAssertEqual(ContactsAccess.current, .refused)
        XCTAssertFalse(PersonalAccess.readsProjects())
        guard case .noAccess = MeetingCalendar.lookup(open: []).outcome else {
            return XCTFail("meeting naming should find no calendar access")
        }
    }

    /// No code asks EventKit or Contacts for access itself: only through
    /// PersonalAccess (the problem report shows the system's own answer,
    /// and reads nothing).
    func testNothingChecksAccessAroundTheSharedPoint() throws {
        let walk = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        var offenders: [String] = []
        for case let file as URL in walk where file.pathExtension == "swift" {
            guard !["PersonalAccess.swift", "ReportGatherers.swift"].contains(file.lastPathComponent) else { continue }
            let text = try String(contentsOf: file, encoding: .utf8)
            for needle in ["EKEventStore.authorizationStatus", "CNContactStore.authorizationStatus"] where text.contains(needle) {
                offenders.append("\(file.lastPathComponent): \(needle)")
            }
            // The projects scan only starts behind the shared gate.
            if file.lastPathComponent == "PersonalIndexer.swift",
               !text.contains("func indexProjects() {\n        guard PersonalAccess.readsProjects() else { return }") {
                offenders.append("PersonalIndexer.swift: indexProjects without PersonalAccess")
            }
            if text.contains("scanProjects(root:"), !["PersonalIndexer.swift", "fnspeak_ffi.swift"].contains(file.lastPathComponent) {
                offenders.append("\(file.lastPathComponent): scanProjects outside the indexer")
            }
        }
        XCTAssertEqual(offenders, [])
    }
}

/// A real run (no FNSPEAK_DATA_DIR) keeps reading and writing the app's own
/// defaults under the same keys as before, so an upgrade keeps every setting.
final class RealRunSettingsTests: XCTestCase {
    private var sources: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FnSpeak")
    }

    func testARealRunIsTheStandardDefaults() {
        XCTAssertTrue(AppDefaults.make(for: .real) === UserDefaults.standard)
        XCTAssertTrue(AppDefaults.make(for: .real, suiteName: "anything") === UserDefaults.standard)
    }

    /// The six @AppStorage settings keep their keys, and every one is stored
    /// through AppDefaults (the standard defaults on a real run).
    func testTheAppStorageKeysAreUnchanged() throws {
        XCTAssertEqual(ModelLocator.cleanupModelKey, "cleanupModel")
        XCTAssertEqual(ModelLocator.fastModelKey, "fastCleanupModel")
        XCTAssertEqual(AutomaticLists.key, "automaticLists")
        var found: [String] = []
        let walk = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        for case let file as URL in walk where file.pathExtension == "swift" {
            for line in try String(contentsOf: file, encoding: .utf8).split(separator: "\n") where line.contains("@AppStorage(") {
                XCTAssertTrue(line.contains("store: AppDefaults.shared"), "\(file.lastPathComponent): \(line)")
                let key = line.components(separatedBy: "@AppStorage(")[1].components(separatedBy: ",")[0]
                found.append(key.trimmingCharacters(in: .whitespaces))
            }
        }
        XCTAssertEqual(Set(found), ["ModelLocator.cleanupModelKey", "AutomaticLists.key", "ModelLocator.fastModelKey",
                                    "\"notesPreview\"", "\"setupChecklistHidden\"", "\"calendarPromptHidden\""])
    }

    /// Nothing reads or writes the app's settings around AppDefaults, so a
    /// real run's domain is the only one in play. The tooltip delay is
    /// AppKit's own key and the FnSpeak move never runs on a stand-in.
    func testSettingsOnlyGoThroughAppDefaults() throws {
        let walk = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        var offenders: [String] = []
        for case let file as URL in walk where file.pathExtension == "swift" {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n")
            for line in lines where line.contains("UserDefaults.standard") || line.contains("UserDefaults = .standard") {
                let allowed = line.contains("NSInitialToolTipDelay") || file.lastPathComponent == "LegacyMigration.swift"
                    || line.contains("com.apple.keyboard.fnState") || file.lastPathComponent == "TestData.swift"
                if !allowed { offenders.append("\(file.lastPathComponent): \(line.trimmingCharacters(in: .whitespaces))") }
            }
        }
        XCTAssertEqual(offenders, [])
    }
}
