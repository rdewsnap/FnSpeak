// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Every setting someone could change before the settings were reordered
/// can still be changed, and where. Each stored key is listed with the page
/// it's on, the file that draws it and the name the file uses for it; the
/// test reads the sources to check the page really reaches that file and
/// the file really uses the setting. A key added to Preferences without a
/// line here fails the test, so nothing goes missing quietly.
final class SettingsReachabilityTests: XCTestCase {
    /// Where a setting is changed: the page, the file, and what in that
    /// file reads or writes it.
    struct Place {
        let tab: SettingsTab
        let file: String
        let token: String
    }

    static let places: [String: Place] = [
        // General
        "showInMenuBar": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.showInMenuBar"),
        "showInDock": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.showInDock"),
        "overlayPosition": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.overlayPosition"),
        "overlaySize": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.overlaySize"),
        "showLiveWords": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.showLiveWords"),
        "showPillWhenIdle": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.showPillWhenIdle"),
        "soundsEnabled": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.soundsEnabled"),
        "startSound": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.startSound"),
        "stopSound": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.stopSound"),
        "soundVolume": Place(tab: .general, file: "Settings/GeneralTab.swift", token: "prefs.soundVolume"),
        // Dictation
        "hotkeyPreset": Place(tab: .dictation, file: "Settings/HotkeyChooser.swift", token: "prefs.hotkeyPreset"),
        "customHotkeyKeyCode": Place(tab: .dictation, file: "Settings/HotkeyChooser.swift", token: "useRecordedHotkey"),
        "customHotkeyModifiers": Place(tab: .dictation, file: "Settings/HotkeyChooser.swift", token: "useRecordedHotkey"),
        "fnKeyCode": Place(tab: .dictation, file: "Settings/HotkeyChooser.swift", token: "useRecordedHotkey"),
        "keepFnKey": Place(tab: .dictation, file: "Settings/HotkeyChooser.swift", token: "prefs.keepFnKey"),
        "triggerStyle": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.triggerStyle"),
        "escapeCancels": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.escapeCancels"),
        "autoStopEnabled": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.autoStopEnabled"),
        "autoStopSeconds": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.autoStopSeconds"),
        "allowSendCommand": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.allowSendCommand"),
        "microphoneId": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.microphoneId"),
        "spareHeadsetMic": Place(tab: .dictation, file: "Settings/DictationTab.swift", token: "prefs.spareHeadsetMic"),
        // Speech and cleanup
        "runsOn": Place(tab: .cleanup, file: "Settings/CleanupTab.swift", token: "prefs.runsOn"),
        "mode": Place(tab: .cleanup, file: "Settings/CleanupTab.swift", token: "prefs.mode"),
        "cleanWhileTalking": Place(tab: .cleanup, file: "Settings/CleanupTab.swift", token: "prefs.cleanWhileTalking"),
        "cleanupModel": Place(tab: .cleanup, file: "Settings/CleanupTab.swift", token: "ModelLocator.cleanupModelKey"),
        "cloudProvider": Place(tab: .cleanup, file: "Settings/OwnModelSection.swift", token: "prefs.cloudProvider"),
        "customBaseURL": Place(tab: .cleanup, file: "Settings/OwnModelSection.swift", token: "prefs.customBaseURL"),
        "cloudModel": Place(tab: .cleanup, file: "Settings/OwnModelSection.swift", token: "prefs.cloudModel"),
        "cloudLightModel": Place(tab: .cleanup, file: "Settings/OwnModelSection.swift", token: "prefs.cloudLightModel"),
        "apiKey (Keychain)": Place(tab: .cleanup, file: "Settings/OwnModelSection.swift", token: "prefs.apiKey"),
        // Notes
        "notesHotkeyKeyCode": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.notesHotkey"),
        "notesHotkeyModifiers": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.notesHotkey"),
        "notesBarPosition": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.notesBarPosition"),
        "notesAutoListen": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.notesAutoListen"),
        "notesAutoTitle": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.notesAutoTitle"),
        "saveDictationsAsNotes": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.saveDictationsAsNotes"),
        "dictationNoteMinWords": Place(tab: .notes, file: "Settings/NotesTab.swift", token: "prefs.dictationNoteMinWords"),
        "notesSendToFolder": Place(tab: .notes, file: "Settings/SendTo.swift", token: "prefs.notesSendToFolder"),
        // Meetings
        "meetingsEnabled": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingsEnabled"),
        "meetingNotifyBefore": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingNotifyBefore"),
        "meetingNotifyMinutes": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingNotifyMinutes"),
        "meetingAutoDetect": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingAutoDetect"),
        "meetingAskTitle": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingAskTitle"),
        "meetingAutoEnd": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingAutoEnd"),
        "meetingSystemAudio": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingSystemAudio"),
        "meetingRetentionDays": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingRetentionDays"),
        "meetingExportFolder": Place(tab: .meetings, file: "Settings/MeetingsTab.swift", token: "prefs.meetingExportFolder"),
        "meetingAutoExport": Place(tab: .meetings, file: "Settings/SendTo.swift", token: "prefs.meetingAutoExport"),
        "meetingSendToAppleNotes": Place(tab: .meetings, file: "Settings/SendTo.swift", token: "prefs.meetingSendToAppleNotes"),
        "meetingSendContent": Place(tab: .meetings, file: "Settings/SendTo.swift", token: "prefs.meetingSendContent"),
        "calendarAppendSummary": Place(tab: .meetings, file: "Settings/SendTo.swift", token: "prefs.calendarAppendSummary"),
        // Connectors
        "notesExportFolder": Place(tab: .integrations, file: "Settings/Connectors.swift", token: "chooseFolder"),
        "calendarIgnoredAccounts": Place(tab: .integrations, file: "Settings/Connectors.swift", token: "prefs.calendarIgnoredAccounts"),
        "indexContacts": Place(tab: .integrations, file: "Settings/Connectors.swift", token: "prefs.indexContacts"),
        "appleNotesFolder": Place(tab: .integrations, file: "Settings/ConnectorsTab.swift", token: "prefs.appleNotesFolder"),
        "webhookURL": Place(tab: .integrations, file: "Settings/ConnectorsTab.swift", token: "prefs.webhookURL"),
        "webhookSecret (Keychain)": Place(tab: .integrations, file: "Settings/ConnectorsTab.swift", token: "prefs.webhookSecret"),
        "webhookDisabledEvents": Place(tab: .integrations, file: "Settings/ConnectorsTab.swift", token: "prefs.webhookDisabledEvents"),
        "urlCommandsEnabled": Place(tab: .integrations, file: "Settings/ConnectorsTab.swift", token: "prefs.urlCommandsEnabled"),
        // AI assistants
        "mcpAllowWrite": Place(tab: .mcp, file: "Settings/MCPTab.swift", token: "prefs.mcpAllowWrite"),
        // Apps and context
        "projectsFolder": Place(tab: .context, file: "Settings/ContextTab.swift", token: "prefs.projectsFolder"),
        "indexCalendar": Place(tab: .context, file: "Settings/ContextTab.swift", token: "prefs.indexCalendar"),
        "readFocusedField": Place(tab: .context, file: "Settings/ContextTab.swift", token: "prefs.readFocusedField"),
        "excludedApps": Place(tab: .context, file: "Settings/ContextTab.swift", token: "prefs.excludedApps"),
        "insertionOverrides": Place(tab: .context, file: "Settings/ContextTab.swift", token: "prefs.insertionOverrides"),
        // Account
        "syncEnabled": Place(tab: .account, file: "Sync/SyncSettingsSection.swift", token: "syncEnabled"),
        "syncGlossary": Place(tab: .account, file: "Sync/TeamsSection.swift", token: "syncGlossary"),
        "syncTeamSnippets": Place(tab: .account, file: "Sync/TeamsSection.swift", token: "syncTeamSnippets"),
        // Privacy
        "historyDays": Place(tab: .privacy, file: "Settings/PrivacyTab.swift", token: "prefs.historyDays"),
        // Self-hosting
        "serverURL": Place(tab: .selfHosting, file: "Settings/SelfHostingTab.swift", token: "prefs.serverURL"),
        // Advanced
        "logLevel": Place(tab: .advanced, file: "Settings/AdvancedTab.swift", token: "prefs.logLevel"),
        "fastModel": Place(tab: .advanced, file: "Settings/AdvancedTab.swift", token: "ModelLocator.fastModelKey"),
        // Main window pages
        "categoryStyles": Place(tab: .style, file: "Settings/StyleTab.swift", token: "setCategoryStyle"),
        "styleOverrides": Place(tab: .style, file: "Settings/StyleTab.swift", token: "prefs.styleOverrides"),
        "automaticLists": Place(tab: .style, file: "Settings/StyleTab.swift", token: "AutomaticLists.key"),
        "learnFromCorrections": Place(tab: .vocabulary, file: "Settings/VocabularyTab.swift", token: "prefs.learnFromCorrections"),
    ]

    /// Stored keys that no settings control changes, then or now, and why.
    static let notSettings: [String: String] = [
        "onboarded": "set by finishing onboarding",
        "accountEmail": "remembered from signing in",
        "accountTokenId": "kept by the account code",
        "accountUserId": "kept by the account code",
        "resumeFnSpeakCloudOnSignIn": "an old key, read once by the runsOn migration",
        "speechEngine": "follows the model that loaded (OfflineModels.storedEngine)",
        "appearance": "no control before or after; follows the Mac",
    ]

    /// The file each page's view lives in, and the view's name, as
    /// `SettingsView` routes to it.
    static let pages: [SettingsTab: (file: String, view: String)] = [
        .general: ("Settings/GeneralTab.swift", "GeneralTab"),
        .dictation: ("Settings/DictationTab.swift", "DictationTab"),
        .cleanup: ("Settings/CleanupTab.swift", "CleanupTab"),
        .notes: ("Settings/NotesTab.swift", "NotesTab"),
        .meetings: ("Settings/MeetingsTab.swift", "MeetingsTab"),
        .integrations: ("Settings/ConnectorsTab.swift", "ConnectorsTab"),
        .mcp: ("Settings/MCPTab.swift", "MCPTab"),
        .context: ("Settings/ContextTab.swift", "ContextTab"),
        .account: ("Settings/AccountTab.swift", "AccountTab"),
        .privacy: ("Settings/PrivacyTab.swift", "PrivacyTab"),
        .selfHosting: ("Settings/SelfHostingTab.swift", "SelfHostingTab"),
        .advanced: ("Settings/AdvancedTab.swift", "AdvancedTab"),
        .style: ("Settings/StyleTab.swift", "StyleTab"),
        .vocabulary: ("Settings/VocabularyTab.swift", "VocabularyTab"),
    ]

    /// A file drawn inside a page, by the name the page uses for it.
    static let parts: [String: String] = [
        "Settings/HotkeyChooser.swift": "HotkeyChooser",
        "Settings/OwnModelSection.swift": "OwnModelSection",
        "Sync/SyncSettingsSection.swift": "SyncSettingsSection",
        "Sync/TeamsSection.swift": "TeamsSection",
        "Settings/Connectors.swift": "ConnectorsModel",
    ]

    /// Every key the app stored before this change, from Preferences and
    /// the pages' own @AppStorage.
    static let keysBefore = [
        "accountEmail", "accountTokenId", "accountUserId", "allowSendCommand", "appearance", "appleNotesFolder",
        "autoStopEnabled", "autoStopSeconds", "calendarAppendSummary", "calendarIgnoredAccounts", "categoryStyles",
        "cleanWhileTalking", "cloudLightModel", "cloudModel", "cloudProvider", "customBaseURL", "customHotkeyKeyCode",
        "customHotkeyModifiers", "dictationNoteMinWords", "escapeCancels", "excludedApps", "fnKeyCode", "historyDays",
        "hotkeyPreset", "indexCalendar", "indexContacts", "insertionOverrides", "keepFnKey", "learnFromCorrections",
        "logLevel", "mcpAllowWrite", "meetingAskTitle", "meetingAutoDetect", "meetingAutoExport", "meetingExportFolder",
        "meetingRetentionDays", "meetingSystemAudio", "microphoneId", "mode", "notesAutoListen", "notesAutoTitle",
        "notesBarPosition", "notesExportFolder", "notesHotkeyKeyCode", "notesHotkeyModifiers", "onboarded",
        "overlayPosition", "overlaySize", "projectsFolder", "readFocusedField", "resumeFnSpeakCloudOnSignIn", "runsOn",
        "saveDictationsAsNotes", "serverURL", "showInDock", "showInMenuBar", "showLiveWords", "showPillWhenIdle",
        "soundVolume", "soundsEnabled", "speechEngine", "startSound", "stopSound", "styleOverrides", "syncEnabled",
        "syncGlossary", "syncTeamSnippets", "triggerStyle", "urlCommandsEnabled", "webhookDisabledEvents", "webhookURL",
        "automaticLists", "cleanupModel", "fastModel", "spareHeadsetMic", "apiKey (Keychain)", "webhookSecret (Keychain)",
    ]

    private static let sources = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("Sources/FnSpeak")

    private func source(_ file: String) throws -> String {
        try String(contentsOf: Self.sources.appendingPathComponent(file), encoding: .utf8)
    }

    func testEveryKeyFromBeforeIsStillReachable() {
        for key in Self.keysBefore {
            XCTAssert(Self.places[key] != nil || Self.notSettings[key] != nil, "\(key) has no place in Settings any more")
        }
    }

    func testEveryKeyStoredNowIsAccountedFor() throws {
        let text = try source("Preferences.swift")
        let pattern = try NSRegularExpression(pattern: #"(?:forKey: |stored\(|store\(newValue, )"([A-Za-z]+)""#)
        let keys = Set(pattern.matches(in: text, range: NSRange(text.startIndex..., in: text)).compactMap {
            Range($0.range(at: 1), in: text).map { String(text[$0]) }
        })
        XCTAssertGreaterThan(keys.count, 70, "the key pattern stopped matching Preferences.swift")
        for key in keys.sorted() {
            XCTAssert(Self.places[key] != nil || Self.notSettings[key] != nil, "\(key) is stored but not listed here")
        }
    }

    func testEachPlaceIsOnAPageAndUsesTheSetting() throws {
        let router = try source("SettingsView.swift")
        for (key, place) in Self.places {
            XCTAssert(SettingsTab.settings.contains(place.tab) || SettingsTab.main.contains(place.tab),
                      "\(key) is on \(place.tab), which has no row in either window")
            guard let page = Self.pages[place.tab] else { XCTFail("no page file for \(place.tab)"); continue }
            XCTAssert(router.contains("case .\(place.tab.rawValue): \(page.view)("), "SettingsView doesn't route \(place.tab) to \(page.view)")
            let file = try source(place.file)
            XCTAssert(file.contains(place.token), "\(place.file) doesn't use \(place.token) for \(key)")
            if place.file != page.file {
                let part = Self.parts[place.file] ?? Self.sendToPart(place.file, tab: place.tab)
                XCTAssert(try source(page.file).contains(part), "\(page.file) doesn't draw \(part), where \(key) is")
            }
        }
    }

    /// The send-to sections in SendTo.swift, by page.
    private static func sendToPart(_ file: String, tab: SettingsTab) -> String {
        guard file == "Settings/SendTo.swift" else { return "?" }
        return tab == .notes ? "NotesSendToSection" : "MeetingsSendToSection"
    }

    func testTheSettingsWindowOrder() {
        XCTAssertEqual(SettingsTab.settings, [.general, .dictation, .cleanup, .notes, .meetings, .integrations, .mcp,
                                              .context, .account, .privacy, .selfHosting, .advanced, .about])
    }

    func testPagesKeepTheirStoredNames() {
        // The window remembers the last page by these, so they never change.
        XCTAssertEqual(SettingsTab.cleanup.rawValue, "cleanup")
        XCTAssertEqual(SettingsTab.integrations.rawValue, "integrations")
        XCTAssertEqual(SettingsTab.mcp.rawValue, "mcp")
        XCTAssertEqual(SettingsTab.context.rawValue, "context")
    }
}
