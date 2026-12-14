// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// Draws the settings pages to PNGs, light and dark, in set states, for
/// looking at a change without clicking through the app. Skipped unless
/// FNSPEAK_RENDER_SETTINGS names a folder:
///
///   FNSPEAK_RENDER_SETTINGS=/tmp/shots FNSPEAK_DATA_DIR=/tmp/data \
///   FNSPEAK_PREVIEW_PLAN=1 FNSPEAK_PREVIEW_CALENDARS=1 \
///   swift test --package-path apps/mac --filter SettingsRenderTests
///
/// FNSPEAK_PREVIEW_PLAN=1 draws Cloud signed in, FNSPEAK_PREVIEW_SIGNIN=1
/// signed out; either keeps the account from reading the Keychain. It runs
/// on a stand-in (FNSPEAK_DATA_DIR, or the test run's own temporary one),
/// so no real models, notes or settings are looked at or written.
final class SettingsRenderTests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    func testDrawSettingsPages() throws {
        guard let folder = env["FNSPEAK_RENDER_SETTINGS"] else {
            throw XCTSkip("Set FNSPEAK_RENDER_SETTINGS to a folder to draw the settings pages.")
        }
        guard env["FNSPEAK_PREVIEW_PLAN"] != nil || env["FNSPEAK_PREVIEW_SIGNIN"] != nil else {
            throw XCTSkip("Set FNSPEAK_PREVIEW_PLAN or FNSPEAK_PREVIEW_SIGNIN, so the account never reads the Keychain.")
        }
        // Draws with stored settings, models and the account: only ever from
        // a stand-in (the test run's own, unless FNSPEAK_DATA_DIR names one).
        guard TestData.standIn != nil, TestData.isScratch(ModelLocator.supportDirectory),
              !(AppDefaults.shared === UserDefaults.standard) else {
            return XCTFail("needs a stand-in data folder and settings, not \(ModelLocator.supportDirectory.path)")
        }
        let out = URL(fileURLWithPath: folder, isDirectory: true)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        _ = NSApplication.shared
        let signedIn = env["FNSPEAK_PREVIEW_PLAN"] != nil
        let prefs = Preferences.shared
        let touched = ["accountEmail", "serverURL", "runsOn", "mode", "cloudProvider", "overlayPosition", "triggerStyle",
                       "notesExportFolder", "notesSendToFolder", "meetingAutoExport", "meetingsEnabled", "meetingNotifyBefore",
                       "meetingNotifyMinutes", "meetingSendToAppleNotes", "meetingSendContent", "indexContacts",
                       "categoryStyles", "styleOverrides", "settingsTab"]
        let saved = touched.map { ($0, AppDefaults.shared.object(forKey: $0)) }
        defer {
            for (key, value) in saved {
                if let value { AppDefaults.shared.set(value, forKey: key) } else { AppDefaults.shared.removeObject(forKey: key) }
            }
        }

        let engine = EngineController()
        let indexer = PersonalIndexer(engine: engine)
        prefs.accountEmail = "sam@example.com"
        prefs.serverURL = ServerClient.cloudURL

        // Speech and cleanup: Cloud, then this Mac, then your own model.
        prefs.runsOn = "cloud"
        prefs.mode = "local"
        shoot(window(.cleanup, engine, indexer), "cleanup-cloud-\(signedIn ? "signed-in" : "signed-out")", out)
        guard signedIn else { return }
        prefs.runsOn = "mac"
        shoot(window(.cleanup, engine, indexer), "cleanup-mac", out)
        prefs.mode = "ownModel"
        prefs.cloudProvider = .custom
        shoot(window(.cleanup, engine, indexer), "cleanup-own-model", out)
        prefs.mode = "local"

        prefs.overlayPosition = "bottom"
        shoot(window(.general, engine, indexer), "general", out)
        // The Dictation page itself starts the microphone level meter, so
        // only its new cards are drawn here.
        prefs.triggerStyle = "both"
        shoot(AnyView(KitForm {
            ChoiceCards(title: "How a press works", options: TriggerChoice.allCases, minWidth: 150) { choice in
                ChoiceCard(title: choice.title, detail: choice.detail(key: "Fn"), symbol: choice.symbol,
                           selected: choice == .both) {}
            }
        }.frame(width: 590, height: 200).background(Theme.page).skinned()), "dictation-press-cards", out)

        // Notes: no folder, then a vault connected.
        prefs.notesExportFolder = ""
        prefs.meetingAutoExport = false
        shoot(window(.notes, engine, indexer), "notes-no-folder", out)
        let vault = out.appendingPathComponent("Vault", isDirectory: true)
        try FileManager.default.createDirectory(at: vault, withIntermediateDirectories: true)
        prefs.notesExportFolder = vault.path
        prefs.notesSendToFolder = true
        shoot(window(.notes, engine, indexer), "notes-folder", out)

        // Meetings: off, on with the download offered, on and ready.
        prefs.meetingsEnabled = false
        shoot(window(.meetings, engine, indexer), "meetings-off", out)
        prefs.meetingsEnabled = true
        prefs.meetingNotifyBefore = true
        prefs.meetingNotifyMinutes = 5
        shoot(window(.meetings, engine, indexer), "meetings-on-download", out)
        try fakeModels()
        prefs.meetingAutoExport = true
        prefs.meetingSendToAppleNotes = true
        prefs.meetingSendContent = "summary"
        shoot(window(.meetings, engine, indexer), "meetings-on-ready", out)

        // Connectors: a calendar connected and a folder in use; then
        // calendars refused and the folder gone missing.
        prefs.indexContacts = true
        shoot(window(.integrations, engine, indexer), "connectors", out)
        setenv("FNSPEAK_PREVIEW_CALENDARS", "refused", 1)
        CalendarAccountList.shared.refresh()
        prefs.notesExportFolder = out.appendingPathComponent("Gone").path
        shoot(window(.integrations, engine, indexer), "connectors-denied", out)
        prefs.notesExportFolder = vault.path

        // At the window's narrowest.
        for tab in [SettingsTab.general, .cleanup, .integrations, .meetings] {
            shoot(window(tab, engine, indexer, width: 760), "\(tab.rawValue)-narrowest", out)
        }

        for tab in [SettingsTab.mcp, .context, .privacy, .advanced, .about] {
            shoot(window(tab, engine, indexer), tab.rawValue, out)
        }

        // Main window pages.
        prefs.categoryStyles = ["chat": "casual"]
        prefs.styleOverrides = ["com.apple.mail": "professional", "com.apple.Terminal": "code"]
        shoot(page(.style) { StyleTab() }, "style", out)
        let snippets = [
            Snippet(id: "1", trigger: "my calendar link", text: "https://cal.example.com/sam", team: false, teamId: nil,
                    teamName: nil, canEdit: true, shadowed: false),
            Snippet(id: "2", trigger: "my sign off", text: "Best,\nSam", team: false, teamId: nil,
                    teamName: nil, canEdit: true, shadowed: false),
            Snippet(id: "3", trigger: "office address", text: "1 Example Street, Springfield", team: false, teamId: nil,
                    teamName: nil, canEdit: true, shadowed: false),
            Snippet(id: "4", trigger: "team wiki link", text: "https://wiki.example.com", team: true, teamId: "t",
                    teamName: "Acme Studio", canEdit: false, shadowed: false),
        ]
        shoot(page(.snippets) { SnippetsTab(engine: engine, preview: snippets) }, "snippets", out)
        shoot(page(.vocabulary) { VocabularyTab(engine: engine) }, "vocabulary", out)
    }

    // MARK: - Drawing

    private func window(_ tab: SettingsTab, _ engine: EngineController, _ indexer: PersonalIndexer, width: CGFloat = 820) -> AnyView {
        SettingsRouter.shared.tab = tab
        return AnyView(SettingsWindowView(engine: engine, indexer: indexer).frame(width: width, height: 1500))
    }

    private func page<Content: View>(_ tab: SettingsTab, @ViewBuilder _ content: () -> Content) -> AnyView {
        AnyView(Page(title: tab.title, subtitle: tab.subtitle) { content() }
            .frame(width: 680, height: 1100)
            .background(Theme.page)
            .skinned())
    }

    private func shoot(_ view: AnyView, _ name: String, _ out: URL) {
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            let host = NSHostingView(rootView: view)
            let size = host.fittingSize
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: appearance)
            window.backgroundColor = Theme.pageNSColor
            window.contentView = host
            window.orderFrontRegardless()
            RunLoop.main.run(until: Date().addingTimeInterval(0.8))
            if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
                host.cacheDisplay(in: host.bounds, to: rep)
                let suffix = appearance == .darkAqua ? "-dark" : ""
                try? rep.representation(using: .png, properties: [:])?
                    .write(to: out.appendingPathComponent("\(name)\(suffix).png"))
            }
            window.orderOut(nil)
        }
    }

    /// Empty files under the scratch data folder's model names, so meetings
    /// count as ready. Only ever in FNSPEAK_DATA_DIR.
    private func fakeModels() throws {
        let models = ModelLocator.modelsDirectory
        // These overwrite model files with one byte: never anywhere but a
        // stand-in's own Models folder.
        guard TestData.isScratch(models) else {
            throw XCTSkip("fake models only go in a stand-in data folder, not \(models.path)")
        }
        try FileManager.default.createDirectory(at: models, withIntermediateDirectories: true)
        for name in [ModelDownloader.Item.whisper.fileName, ModelDownloader.Item.cleanup.fileName, ModelLocator.speakerModelName] {
            FileManager.default.createFile(atPath: models.appendingPathComponent(name).path, contents: Data("x".utf8))
        }
        ModelDownloader.shared.objectWillChange.send()
    }
}
