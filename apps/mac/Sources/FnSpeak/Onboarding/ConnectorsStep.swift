// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// Onboarding's connectors step: calendars for meetings (only when meetings
/// are on), then contacts and where notes go. Every row is a connector from
/// Settings → Connectors: its state and its Connect come from
/// `ConnectorsModel`, so it behaves the same in both places. Nothing here
/// blocks finishing onboarding. Below the rows, "Your words" adds names
/// to Vocabulary by hand.
struct ConnectorsStep: View {
    let meetings: Bool
    /// FnSpeak Cloud was picked: dictations, with the words, go to the server.
    var usesCloud = false
    /// Made-up states, for drawing the step without touching macOS.
    var preview: [OnboardingConnector: ConnectorState]?
    /// Any row is connected, for the footer's Skip or Continue.
    @Binding var connectedAny: Bool
    /// Words added in "Your words". Adding one counts as doing something here.
    @Binding var words: [String]
    let engine: EngineController

    @ObservedObject private var model = ConnectorsModel.shared
    @ObservedObject private var calendars = CalendarAccountList.shared
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Space.l) {
            if meetings {
                KitSection(title: "Meetings") {
                    ForEach([OnboardingConnector.appleCalendar, .google, .outlook]) { row($0) }
                }
            }
            KitSection(title: "Names and notes") {
                ForEach([OnboardingConnector.contacts, .notesFolder, .appleNotes]) { row($0) }
                Text("Your calendars, contacts and notes are read on this Mac. The files are never uploaded.")
                    .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
            }
            YourWordsSection(engine: engine, words: $words, isPreview: preview != nil, usesCloud: usesCloud)
        }
        .onChange(of: words) { _, _ in report() }
        .onAppear {
            guard preview == nil else { return report() }
            // Also re-reads whenever FnSpeak comes back from System Settings.
            model.start()
            report()
        }
        .onDisappear { if preview == nil { model.guiding = nil } }
        .onReceive(model.objectWillChange) { _ in DispatchQueue.main.async { report() } }
        .onChange(of: calendars.accounts) { _, _ in
            if let service = model.guiding, !calendars.accounts(for: service).isEmpty { model.guiding = nil }
            report()
        }
        .onChange(of: calendars.access) { _, _ in report() }
        .onChange(of: prefs.notesExportFolder) { _, _ in report() }
        .onChange(of: prefs.indexContacts) { _, _ in report() }
    }

    private func report() {
        let connected = OnboardingConnector.shown(meetings: meetings).contains { state(of: $0).isConnected }
        connectedAny = OnboardingWords.somethingDone(connected: connected, words: words)
    }

    private func state(of connector: OnboardingConnector) -> ConnectorState {
        if let preview { return preview[connector] ?? .notConnected }
        return model.state(connector.kind)
    }

    // MARK: - A row

    private func row(_ connector: OnboardingConnector) -> some View {
        let state = state(of: connector)
        let (text, warns) = line(connector, state)
        return HStack(alignment: .center, spacing: Theme.Space.m) {
            icon(connector)
            VStack(alignment: .leading, spacing: 2) {
                Text(connector.name).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.text)
                Text(text).font(.system(size: 12))
                    .foregroundStyle(warns ? Theme.warning : Theme.textSoft)
                    .lineLimit(3).truncationMode(.middle)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: Theme.Space.s)
            trailing(connector, state)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(connector.name), \(spoken(state))")
    }

    private func icon(_ connector: OnboardingConnector) -> ConnectorIcon {
        if connector == .notesFolder { return AppIcons.icon("md.obsidian") != nil ? .app("md.obsidian") : .symbol("folder") }
        return connector.kind.icon
    }

    /// The line under the name: what to do next, what it's connected to, or
    /// what it's for. Warnings (refused, not working) show in amber.
    private func line(_ connector: OnboardingConnector, _ state: ConnectorState) -> (String, Bool) {
        let note = preview == nil ? model.note(connector.kind) : nil
        switch state {
        case .denied:
            return (note ?? "Not allowed in System Settings.", true)
        case .problem(_, let message):
            return (message, true)
        case .connected(let tags) where !tags.isEmpty:
            return (tags.joined(separator: ", "), false)
        case .off(let tags):
            return ("\(tags.joined(separator: ", ")), switched off in FnSpeak.", false)
        case .notConnected where note != nil && connector.forMeetings:
            // Connect was pressed: the account is being added in System Settings.
            return (note!, true)
        default:
            return (connector.detail, false)
        }
    }

    private func spoken(_ state: ConnectorState) -> String {
        switch state {
        case .notConnected: return "not connected"
        case .off: return "switched off"
        case .connected: return "connected"
        case .problem: return "connected, not working"
        case .denied: return "not allowed"
        }
    }

    @ViewBuilder private func trailing(_ connector: OnboardingConnector, _ state: ConnectorState) -> some View {
        switch state {
        case .connected, .problem:
            HStack(spacing: Theme.Space.s) {
                if connector == .notesFolder {
                    Button("Change") { connect(connector) }.buttonStyle(KitButtonStyle(kind: .quiet, size: .small))
                }
                ConnectedMark()
            }
        case .denied:
            Button("Open Settings") { openSettings(connector) }
        case .off:
            Button("Turn On") { turnOn(connector) }
        case .notConnected:
            Button(connector == .notesFolder ? "Choose…" : "Connect") { connect(connector) }
                .accessibilityLabel("Connect \(connector.name)")
        }
    }

    // MARK: - Connecting, with the Connectors settings' code

    private func connect(_ connector: OnboardingConnector) {
        guard preview == nil else { return }
        model.connect(connector.kind)
    }

    /// Calendar accounts macOS has but FnSpeak was told to skip.
    private func turnOn(_ connector: OnboardingConnector) {
        guard preview == nil else { return }
        let service: CalendarAccount.Service
        switch connector.kind {
        case .googleCalendar: service = .google
        case .outlookCalendar: service = .outlook
        default: service = .other
        }
        model.setUsed(calendars.accounts(for: service), true)
    }

    private func openSettings(_ connector: OnboardingConnector) {
        guard preview == nil else { return }
        ConnectorsModel.openPermission(for: connector.kind)
    }
}
