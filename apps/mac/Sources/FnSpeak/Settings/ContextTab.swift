// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

struct ContextTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    let indexer: PersonalIndexer

    @State private var accessibilityGranted = ContextReader.requestAccessibility(prompt: false)
    @State private var appKnowledge: AppKnowledgeStatus?

    /// Password managers and the like, offered as one-click exclusions.
    private static let suggestions: [(name: String, ids: [String])] = [
        ("1Password", ["com.1password.1password", "com.agilebits.onepassword7"]),
        ("Bitwarden", ["com.bitwarden.desktop"]),
        ("Keychain Access", ["com.apple.keychainaccess"]),
        ("KeePassXC", ["org.keepassxc.keepassxc"]),
        ("Dashlane", ["com.dashlane.dashlanephonefinal"]),
    ]

    var body: some View {
        KitForm {
            KitSection(title: "Where names come from") {
                LabeledContent("Projects folder") {
                    HStack {
                        Text(prefs.projectsFolder.replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                            .lineLimit(1).truncationMode(.middle).foregroundStyle(.secondary)
                        Button("Choose…", action: chooseFolder)
                    }
                }
                // Contacts are connected and disconnected under Connectors.
                LabeledContent("Contacts") {
                    HStack {
                        Text(prefs.indexContacts && ContactsAccess.current == .allowed ? "Connected" : "Not connected")
                            .foregroundStyle(.secondary)
                        Button("Connectors…") { SettingsRouter.shared.tab = .integrations }
                    }
                }
                Toggle("Names from calendar events", isOn: $prefs.indexCalendar)
                    .onChange(of: prefs.indexCalendar) { if prefs.indexCalendar { indexer.indexCalendar() } }
                HStack {
                    Button("Re-index now", action: indexer.indexAll)
                    Text(prefs.usesCloud || prefs.mode == "ownModel"
                         ? "Names are kept on this Mac. With FnSpeak Cloud or your own model, up to 40 of your vocabulary words, which can include these names, go with each request to help spell them."
                         : "Names are matched on this Mac and never uploaded.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }

            KitSection(title: "On-screen context") {
                Toggle("Read the focused field", isOn: $prefs.readFocusedField)
                Text("Looks at the text just before your cursor so capitalization and names fit what you're writing. Password fields are never read. Needs Accessibility.")
                    .font(.callout).foregroundStyle(.secondary)
                if prefs.readFocusedField && !accessibilityGranted {
                    HStack {
                        Label("Accessibility is off", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                        Spacer()
                        Button("Grant…") {
                            _ = ContextReader.requestAccessibility(prompt: true)
                            DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
                                accessibilityGranted = ContextReader.requestAccessibility(prompt: false)
                            }
                        }
                    }
                }
            }

            KitSection(title: "App words and commands") {
                Toggle("Write commands and symbols the way each app expects", isOn: appKnowledgeBinding)
                    .disabled(appKnowledge == nil)
                Text("In a coding agent “slash goal clear” types /goal clear, in a terminal “git rebase dash i” types git rebase -i, and in Slack “pound general” types #general. In Mail the same words stay words.")
                    .font(.callout).foregroundStyle(.secondary)
                if let status = appKnowledge {
                    HStack {
                        Button("Open folder") { NSWorkspace.shared.open(URL(fileURLWithPath: status.folder)) }
                        Button("Reload") { loadAppKnowledge(reload: true) }
                        Text(Self.summary(of: status)).font(.callout).foregroundStyle(.secondary)
                    }
                    ForEach(status.errors, id: \.self) { error in
                        Label(error, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange)
                    }
                }
            }

            KitSection(title: "Excluded apps") {
                Text("FnSpeak won't listen or read anything while one of these is in front.")
                    .font(.callout).foregroundStyle(.secondary)
                ForEach(prefs.excludedApps, id: \.self) { bundleId in
                    HStack {
                        AppLabel(bundleId: bundleId)
                        Spacer()
                        Button { prefs.excludedApps.removeAll { $0 == bundleId } } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.borderless)
                    }
                }
                AddAppMenu(title: "Add app…", excluding: Set(prefs.excludedApps)) { prefs.excludedApps.append($0) }
                let pending = Self.suggestions.filter { suggestion in suggestion.ids.contains { !prefs.excludedApps.contains($0) } }
                if !pending.isEmpty {
                    LabeledContent("Suggested") {
                        // One row when the names fit, two when they don't, so
                        // no name is cut short.
                        ViewThatFits(in: .horizontal) {
                            HStack { suggestionButtons(pending) }
                            VStack(alignment: .trailing) {
                                HStack { suggestionButtons(Array(pending.prefix((pending.count + 1) / 2))) }
                                HStack { suggestionButtons(Array(pending.dropFirst((pending.count + 1) / 2))) }
                            }
                        }
                    }
                }
            }

            KitSection(title: "How text is inserted") {
                Text("Pasting works almost everywhere. If an app ignores it, pick another method for that app.")
                    .font(.callout).foregroundStyle(.secondary)
                ForEach(prefs.insertionOverrides.keys.sorted(), id: \.self) { bundleId in
                    HStack {
                        AppLabel(bundleId: bundleId)
                        Spacer()
                        KitPicker("", selection: methodBinding(bundleId)) {
                            Text("Accessibility").tag("ax")
                            Text("Type it out").tag("type")
                        }
                        .labelsHidden().fixedSize()
                        Button { prefs.insertionOverrides[bundleId] = nil } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.borderless)
                    }
                }
                AddAppMenu(title: "Add app…", excluding: Set(prefs.insertionOverrides.keys)) { prefs.insertionOverrides[$0] = "ax" }
            }
        }
        .onAppear {
            accessibilityGranted = ContextReader.requestAccessibility(prompt: false)
            loadAppKnowledge(reload: false)
        }
    }

    private static func summary(of status: AppKnowledgeStatus) -> String {
        let yours = status.custom == 0 ? "Add your own apps and commands in the folder." : "\(status.custom) of your own files in use."
        return "\(status.families) kinds of app. \(yours)"
    }

    /// The engine may be busy with a dictation, so ask off the main thread.
    @ViewBuilder private func suggestionButtons(_ list: [(name: String, ids: [String])]) -> some View {
        ForEach(list, id: \.name) { suggestion in
            Button(suggestion.name) {
                for id in suggestion.ids where !prefs.excludedApps.contains(id) { prefs.excludedApps.append(id) }
            }
            .fixedSize()
        }
    }

    private func loadAppKnowledge(reload: Bool) {
        guard let core = engine.core else { return }
        DispatchQueue.global(qos: .userInitiated).async {
            let status = reload ? core.reloadAppKnowledge() : core.appKnowledge()
            DispatchQueue.main.async { appKnowledge = status }
        }
    }

    private var appKnowledgeBinding: Binding<Bool> {
        Binding(
            get: { appKnowledge?.enabled ?? true },
            set: { enabled in
                appKnowledge?.enabled = enabled
                guard let core = engine.core else { return }
                DispatchQueue.global(qos: .userInitiated).async { core.setAppKnowledge(enabled: enabled) }
            }
        )
    }

    private func methodBinding(_ bundleId: String) -> Binding<String> {
        Binding(
            get: { prefs.insertionOverrides[bundleId] ?? "ax" },
            set: { prefs.insertionOverrides[bundleId] = $0 }
        )
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.prompt = "Choose"
        panel.directoryURL = URL(fileURLWithPath: prefs.projectsFolder)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        prefs.projectsFolder = url.path
        indexer.indexProjects()
    }
}
