// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// Onboarding's connectors step: calendars for meetings (only when meetings
/// are on), then contacts and where notes go. Every row connects with the
/// code the Connectors, Context and Notes settings already use, shows what
/// macOS actually allows, and nothing here blocks finishing onboarding.
struct ConnectorsStep: View {
    @ObservedObject var prefs = Preferences.shared
    let meetings: Bool
    /// Made-up states, for drawing the step without touching macOS.
    var preview: [OnboardingConnector: ConnectorState]?
    /// Any row is connected, for the footer's Skip or Continue.
    @Binding var connectedAny: Bool

    @ObservedObject private var calendars = CalendarAccountList.shared
    @State private var contacts = ContactsAccess.status
    @State private var notes = AppleNotes.Access.unknown
    /// The calendar whose Connect was pressed with calendars already allowed:
    /// its account is being added in System Settings.
    @State private var guiding: CalendarAccount.Service?

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Space.l) {
            if meetings {
                KitSection(title: "Meetings") {
                    ForEach([OnboardingConnector.appleCalendar, .google, .outlook]) { row($0) }
                }
            }
            KitSection(title: "Names and notes") {
                ForEach([OnboardingConnector.contacts, .notesFolder, .appleNotes]) { row($0) }
            }
            Text("Read on this Mac, never uploaded. Add your own words any time under Vocabulary.")
                .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 2)
        }
        .onAppear {
            guard preview == nil else { return report() }
            calendars.start()
            refresh()
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            // Back from System Settings.
            if preview == nil { refresh() }
        }
        .onChange(of: calendars.accounts) { _, _ in
            if let guiding, !calendars.accounts(for: guiding).isEmpty { self.guiding = nil }
            report()
        }
        .onChange(of: calendars.access) { _, _ in report() }
        .onChange(of: contacts) { _, _ in report() }
        .onChange(of: prefs.notesExportFolder) { _, _ in report() }
        .onChange(of: notes) { _, _ in report() }
    }

    private func refresh() {
        contacts = ContactsAccess.status
        notes = AppleNotes.access
        calendars.refresh()
        report()
    }

    private func report() {
        connectedAny = OnboardingConnector.shown(meetings: meetings).contains { state(of: $0).isConnected }
    }

    private func state(of connector: OnboardingConnector) -> ConnectorState {
        if let preview { return preview[connector] ?? .off }
        switch connector {
        case .appleCalendar, .google, .outlook:
            return connector.calendarState(access: calendars.access, accounts: calendars.accounts,
                                           guiding: guiding == connector.calendarService)
        case .contacts: return OnboardingConnector.contactsState(contacts)
        case .notesFolder: return OnboardingConnector.folderState(path: prefs.notesExportFolder)
        case .appleNotes: return OnboardingConnector.notesState(notes)
        }
    }

    // MARK: - A row

    private func row(_ connector: OnboardingConnector) -> some View {
        let state = state(of: connector)
        return HStack(alignment: .center, spacing: Theme.Space.m) {
            icon(connector)
            VStack(alignment: .leading, spacing: 2) {
                Text(connector.name).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.text)
                Text(line(connector, state)).font(.system(size: 12))
                    .foregroundStyle(state == .denied || state == .waiting ? Theme.warning : Theme.textSoft)
                    .lineLimit(2).truncationMode(.middle)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: Theme.Space.s)
            trailing(connector, state)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(connector.name), \(spoken(state))")
    }

    private func icon(_ connector: OnboardingConnector) -> ConnectorIcon {
        switch connector {
        case .appleCalendar: return .app("com.apple.iCal")
        case .google: return .logo("google-calendar")
        case .outlook: return .logo("outlook")
        case .contacts: return .app("com.apple.AddressBook")
        case .notesFolder: return AppIcons.icon("md.obsidian") != nil ? .app("md.obsidian") : .symbol("folder")
        case .appleNotes: return .app("com.apple.Notes")
        }
    }

    /// The line under the name: what it's for, or where it stands.
    private func line(_ connector: OnboardingConnector, _ state: ConnectorState) -> String {
        switch state {
        case .connected(let what?): return what
        case .connected(nil), .off: return connector.detail
        case .waiting:
            let account = connector == .google ? "Google" : "Microsoft Exchange"
            return "In System Settings choose Add Account, then \(account), with Calendars on. This updates when it's there."
        case .denied:
            switch connector {
            case .appleNotes: return "FnSpeak isn't allowed to add to Notes. Switch it on under Automation."
            case .contacts: return "FnSpeak isn't allowed to read Contacts. Switch it on in System Settings."
            default: return "FnSpeak isn't allowed to read calendars. Switch it on in System Settings."
            }
        }
    }

    private func spoken(_ state: ConnectorState) -> String {
        switch state {
        case .off: return "not connected"
        case .waiting: return "waiting for the account"
        case .connected: return "connected"
        case .denied: return "not allowed"
        }
    }

    @ViewBuilder private func trailing(_ connector: OnboardingConnector, _ state: ConnectorState) -> some View {
        switch state {
        case .connected:
            HStack(spacing: Theme.Space.s) {
                if connector == .notesFolder {
                    Button("Change") { connect(connector) }.buttonStyle(KitButtonStyle(kind: .quiet, size: .small))
                }
                ConnectedMark()
            }
        case .denied:
            Button("Open Settings") { openSettings(connector) }
        case .waiting:
            Button("Open Again") { connect(connector) }
        case .off:
            Button(connector == .notesFolder ? "Choose…" : "Connect") { connect(connector) }
                .accessibilityLabel("Connect \(connector.name)")
        }
    }

    // MARK: - Connecting, with the existing code

    private func connect(_ connector: OnboardingConnector) {
        guard preview == nil else { return }
        switch connector {
        case .appleCalendar:
            calendars.connect()
        case .google, .outlook:
            // Asks for calendars first if it hasn't yet; with them allowed it
            // opens Internet Accounts, where the account is added.
            guiding = calendars.access == .allowed ? connector.calendarService : nil
            calendars.connect()
        case .contacts:
            ContactsAccess.request { contacts = $0 }
            prefs.indexContacts = true
        case .notesFolder:
            if let path = NotesFolderPicker.choose(current: prefs.notesExportFolder) {
                prefs.notesExportFolder = path
                // Notes written before now, if any, get their files too.
                NotesStore.shared.exportAll { _ in }
            }
        case .appleNotes:
            AppleNotes.requestAccess { notes = $0 }
        }
    }

    private func openSettings(_ connector: OnboardingConnector) {
        guard preview == nil else { return }
        switch connector {
        case .contacts: ContactsAccess.openSettings()
        case .appleNotes: AppleNotes.openAutomationSettings()
        default: calendars.connect() // refused: opens the calendar privacy setting
        }
    }
}
