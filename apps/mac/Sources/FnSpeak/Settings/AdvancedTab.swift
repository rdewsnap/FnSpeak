// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

struct AdvancedTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController

    @ObservedObject private var downloader = ModelDownloader.shared
    @State private var hardware = detectHardware()
    @State private var exportNotice: String?
    @AppStorage(ModelLocator.fastModelKey, store: AppDefaults.shared) private var fastModel = ""
    #if FNSPEAK_TESTER
    @State private var reporting = false
    #endif

    var body: some View {
        KitForm {
            KitSection(title: "Speech model") {
                if prefs.usesCloud {
                    Text("FnSpeak Cloud does its own speech recognition. The models on this Mac are used for meetings, and for any dictation FnSpeak Cloud can't take.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                if let model = ModelLocator.whisperModel {
                    LabeledContent("Whisper model", value: model.lastPathComponent)
                }
                if engine.speechModelBroken {
                    Text(OfflineModels.message(for: OfflineModels.brokenModelCode)).font(.callout).foregroundStyle(.orange)
                    Button("Download Again") { ModelInstallWindow.show([], replacing: [.whisper]) }
                }
                // Only what the chosen setup needs, as one install; rows stay
                // ticked once they land.
                ModelInstallBox(items: OfflineModels.setupNeeds(usesCloud: prefs.usesCloud, mode: prefs.mode,
                                                                stored: prefs.speechEngine, isPresent: \.isPresent))
                HStack {
                    Button("Show models folder") {
                        try? FileManager.default.createDirectory(at: ModelLocator.modelsDirectory, withIntermediateDirectories: true)
                        NSWorkspace.shared.activateFileViewerSelecting([ModelLocator.modelsDirectory])
                    }
                    Button("Reload models") { engine.load() }
                }
                if case .failed(let message) = engine.status {
                    Text(message).font(.callout).foregroundStyle(.red)
                }
            }

            if prefs.mode == "local" {
                KitSection(title: "Fast model") {
                    KitPicker("Fast model for simple dictations", selection: $fastModel) {
                        Text("None").tag("")
                        ForEach(ModelLocator.fastModelCandidates, id: \.lastPathComponent) {
                            Text($0.lastPathComponent).tag($0.lastPathComponent)
                        }
                    }
                    .onChange(of: fastModel) { engine.reconfigureCleanup() }
                    Text("Dictations with no self-corrections go to this smaller model; the rest use the main one. Put extra .gguf files in the models folder. Uses more memory, since both models stay loaded.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }

            KitSection(title: "This Mac") {
                LabeledContent("Memory", value: String(format: "%.0f GB", hardware.totalMemoryGb))
                LabeledContent("Chip", value: hardware.appleSilicon ? "Apple silicon" : "Intel")
                if let gpu = hardware.gpuMemoryGb {
                    LabeledContent("GPU memory", value: String(format: "%.0f GB", gpu))
                }
                LabeledContent("Recommended", value: label(hardware.recommendedMode))
                HStack {
                    Button("Detect again") { hardware = detectHardware() }
                    Button("Use recommended", action: useRecommended).disabled(usesRecommended)
                }
            }

            KitSection(title: "Troubleshooting") {
                KitPicker("Log level", selection: $prefs.logLevel) {
                    Text("Errors only").tag("error")
                    Text("Normal").tag("info")
                    Text("Detailed").tag("debug")
                }
                Text("Logs record what FnSpeak did and how long it took, never what you said.")
                    .font(.callout).foregroundStyle(.secondary)
                HStack {
                    Button("Show logs") {
                        try? FileManager.default.createDirectory(at: Log.directory, withIntermediateDirectories: true)
                        NSWorkspace.shared.open(Log.directory)
                    }
                    Button("Export diagnostics…", action: exportDiagnostics)
                    #if FNSPEAK_TESTER
                    Button("Report a Problem…") { reporting = true }
                    #endif
                }
                if let exportNotice { Text(exportNotice).font(.callout).foregroundStyle(.secondary) }
                Text("The zip has the log, your settings and a system summary. API keys and dictated text are left out.")
                    .font(.callout).foregroundStyle(.secondary)
                #if FNSPEAK_TESTER
                TesterNoticeLabel(text: TesterNotice.report)
                    .font(.callout)
                #endif
            }
            #if FNSPEAK_TESTER
            .sheet(isPresented: $reporting) {
                ProblemReportView(onClose: { reporting = false })
            }
            #endif
        }
    }

    /// The recommendation as a choice: cloud means FnSpeak Cloud.
    private var recommendedChoice: String { EngineController.name(of: hardware.recommendedMode) }

    private var usesRecommended: Bool {
        recommendedChoice == "cloud" ? prefs.usesCloud : (!prefs.usesCloud && prefs.mode == recommendedChoice)
    }

    private func useRecommended() {
        prefs.applySetupChoice(recommendedChoice)
        engine.reconfigureCleanup()
    }

    private func label(_ mode: Mode) -> String {
        switch mode {
        case .local: return "Local model"
        case .cloud: return "FnSpeak Cloud"
        case .filterOnly: return "No AI cleanup"
        case .raw: return "Raw"
        }
    }

    private func exportDiagnostics() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.zip]
        panel.nameFieldStringValue = "FnSpeak-diagnostics.zip"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let status: String
        switch engine.status {
        case .loading: status = "loading"
        case .ready: status = "ready"
        case .failed(let message): status = "failed: \(message)"
        }
        Diagnostics.export(to: url, engineStatus: status) { result in
            switch result {
            case .success: exportNotice = "Saved \(url.lastPathComponent)."
            case .failure(let error): exportNotice = error.localizedDescription
            }
        }
    }
}
