// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// Cleanup by the user's own API key or model server, with speech on this
/// Mac. Shown on Speech and cleanup when Your own model is picked; it used
/// to sit under Advanced behind a switch, which the card now replaces.
struct OwnModelSection: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    @State private var apiKey = ""
    @State private var testing = false
    @State private var testResult: CloudConnectionTest.Outcome?

    var body: some View {
        KitSection(title: "Your own model") {
            Text("Speech stays on this Mac; only the transcript text goes to the provider you pick, such as your own API key or a model server like Ollama or LM Studio.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            KitPicker("Provider", selection: $prefs.cloudProvider) {
                ForEach(prefs.ownModelProviders) { Text($0.label).tag($0) }
            }
            .onChange(of: prefs.cloudProvider) {
                prefs.applyProviderDefaults()
                apiKey = prefs.apiKey ?? ""
                testResult = nil
            }
            if prefs.cloudProvider == .custom {
                TextField("Endpoint", text: $prefs.customBaseURL, prompt: Text("http://localhost:11434/v1"))
                Text("Any server that speaks the OpenAI chat completions API. The key is optional.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if prefs.cloudProvider == .fnspeak {
                FnSpeakCleanupNote()
            } else {
                SecureField("API key", text: $apiKey)
                TextField("Model for corrections", text: $prefs.cloudModel)
                TextField("Model for everything else", text: $prefs.cloudLightModel)
            }
            HStack {
                Button("Save") {
                    prefs.apiKey = apiKey
                    engine.reconfigureCleanup()
                }
                Button("Test connection", action: testConnection).disabled(testing)
                if testing { ProgressView().controlSize(.small) }
                if let testResult {
                    Label(testResult.message, systemImage: testResult.ok ? "checkmark.circle.fill" : "xmark.octagon.fill")
                        .foregroundStyle(testResult.ok ? Color.green : Color.red)
                        .font(.callout)
                }
            }
            Text("The key is stored in your Keychain. A test sends one tiny request containing the word \"hi\".")
                .font(.callout).foregroundStyle(.secondary)
        }
        .onAppear { apiKey = prefs.apiKey ?? "" }
    }

    private func testConnection() {
        testing = true
        testResult = nil
        let provider = prefs.cloudProvider
        let url = prefs.customBaseURL
        let key = apiKey
        let model = prefs.cloudLightModel.trimmingCharacters(in: .whitespaces).isEmpty ? prefs.cloudModel : prefs.cloudLightModel
        Task {
            let outcome = await CloudConnectionTest.run(provider: provider, customBaseURL: url, apiKey: key, model: model)
            testResult = outcome
            testing = false
        }
    }
}
