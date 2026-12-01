// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

struct CleanupTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController

    @State private var hardware: Hardware?
    @State private var keptWords: [String] = []
    @AppStorage(ModelLocator.cleanupModelKey) private var cleanupModel = ""
    @ObservedObject private var downloader = ModelDownloader.shared
    @ObservedObject private var account = AccountController.shared

    var body: some View {
        KitForm {
            KitSection(title: "Where FnSpeak runs") {
                KitPicker("Speech and cleanup", selection: $prefs.runsOn) {
                    Text("On this Mac").tag("mac")
                    Text("FnSpeak Cloud").tag("cloud")
                }
                .onChange(of: prefs.runsOn) { engine.reconfigureCleanup() }
                Text(placeExplanation).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if prefs.usesCloud && account.isSignedIn && account.usesCloud {
                    Label(AccountTab.cloudPrivacyLine, systemImage: "lock.fill")
                        .font(.callout).foregroundStyle(Theme.good)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if prefs.usesCloud { cloudAccount }
            }

            if !prefs.usesCloud {
                KitSection(title: "Cleanup on this Mac") {
                    KitPicker("Cleanup", selection: shownMode) {
                        Text("Local model").tag("local")
                        Text("Raw").tag("raw")
                        if prefs.mode == "ownModel" { Text("Your own model").tag("ownModel") }
                    }
                    .onChange(of: prefs.mode) { engine.reconfigureCleanup() }
                    Text(cleanupExplanation).font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if let hardware {
                        Label(recommendation(hardware), systemImage: "sparkles")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }

                if Self.shownMode(for: prefs.mode) == "local" {
                    KitSection(title: "Local model") {
                        if prefs.mode == "filterOnly" {
                            HStack {
                                Text("Off for now. Only the instant filter runs.").foregroundStyle(.secondary)
                                Spacer()
                                Button("Turn On") { prefs.mode = "local" }
                            }
                        }
                        let models = ModelLocator.cleanupModelCandidates
                        if models.isEmpty {
                            ModelDownloadRow(item: .cleanup, note: "Runs on this Mac.")
                        } else if models.count > 1 {
                            KitPicker("Model", selection: $cleanupModel) {
                                Text("Automatic (\(ModelLocator.automaticCleanupModelName))").tag("")
                                ForEach(models, id: \.lastPathComponent) { Text($0.lastPathComponent).tag($0.lastPathComponent) }
                            }
                            .onChange(of: cleanupModel) { engine.reconfigureCleanup() }
                        } else {
                            LabeledContent("Model", value: models.first?.lastPathComponent ?? "None found")
                        }
                        LabeledContent("llama-server", value: ModelLocator.llamaServer?.path ?? "Not found")
                        Toggle("Clean up while I talk", isOn: $prefs.cleanWhileTalking)
                        Text("Each finished sentence is cleaned while you keep talking, so long dictations are ready sooner when you let go. A correction like \u{201C}no, I meant Tuesday\u{201D} still gets the whole dictation cleaned together.")
                            .font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }

            KitSection(title: "Writing style") {
                HStack {
                    Text("How it writes in chat, email and code is set in Style.").foregroundStyle(.secondary)
                    Spacer()
                    Button("Open Style") { SettingsRouter.shared.tab = .style }
                }
            }

            KitSection(title: "Words that always pass through") {
                if keptWords.isEmpty {
                    Text("Words you add by hand in Vocabulary are spelled exactly as written.").foregroundStyle(.secondary)
                } else {
                    Text(keptWords.joined(separator: ", ")).textSelection(.enabled)
                }
                Button("Edit in Vocabulary") { SettingsRouter.shared.tab = .vocabulary }
            }

            if let warning = engine.cleanupWarning {
                KitSection { Text(warning).foregroundStyle(.orange) }
            }
        }
        .onAppear {
            hardware = detectHardware()
            engine.terms { keptWords = $0.filter { $0.source == "user" }.map(\.text) }
        }
    }

    // MARK: - FnSpeak Cloud

    @ViewBuilder private var cloudAccount: some View {
        if account.isSignedIn && account.usesCloud {
            LabeledContent("Account", value: account.email ?? "Signed in")
        } else if account.isSignedIn {
            LabeledContent("Account", value: account.email ?? "Signed in")
            Text("Signed in to your own server at \(ServerClient.normalize(prefs.serverURL)?.host ?? prefs.serverURL). If it doesn't offer dictation, each one is done on this Mac.")
                .font(.callout).foregroundStyle(.secondary)
        } else {
            HStack {
                Text("Sign in to use FnSpeak Cloud. Until then FnSpeak runs on this Mac.").foregroundStyle(.orange)
                Spacer()
                Button("Open Account") { SettingsRouter.shared.tab = .account }
            }
        }
    }

    // MARK: - Helpers

    /// "Filter only" is no longer offered. Someone who still has it keeps
    /// it, since it's what runs, and the picker shows the nearest choice,
    /// Local model, with a button to turn the model on.
    static func shownMode(for mode: String) -> String {
        mode == "filterOnly" ? "local" : mode
    }

    private var shownMode: Binding<String> {
        Binding(get: { Self.shownMode(for: prefs.mode) }, set: { prefs.mode = $0 })
    }

    private var placeExplanation: String {
        if prefs.usesCloud {
            return "Your audio is sent to FnSpeak Cloud, which turns it into text and tidies it, along with the app name, the text before your cursor and any of your vocabulary that helps. Fast on any Mac. If FnSpeak Cloud can't be reached, that dictation is done on this Mac instead, so nothing is lost."
        }
        return "Speech is turned into text on this Mac and the audio never leaves it. How the text is tidied is set below."
    }

    private var cleanupExplanation: String {
        switch prefs.mode {
        case "local":
            return "A small language model on this Mac fixes fillers, repeats and self-corrections. Nothing leaves your Mac. It adds a moment of delay and needs a few GB of memory."
        case "ownModel":
            return "The transcript text goes to the model you set up under Advanced. Your voice stays on this Mac."
        case "filterOnly":
            return "Right now fixed rules remove ums, stutters and repeated words, but nothing follows corrections like \"no, I meant\". Turn on the local model below for full cleanup."
        default:
            return "Inserts exactly what the speech engine heard, with no cleanup at all."
        }
    }

    private func recommendation(_ hardware: Hardware) -> String {
        let name: String
        switch hardware.recommendedMode {
        case .local: name = "Local model"
        case .cloud: name = "FnSpeak Cloud"
        case .filterOnly: name = "Filter only"
        case .raw: name = "Raw"
        }
        let chip = hardware.appleSilicon ? "Apple silicon" : "Intel"
        return String(format: "Recommended for this Mac: %@ (%.0f GB memory, %@).", name, hardware.totalMemoryGb, chip)
    }
}
