// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// Running FnSpeak on your own machines: your own copy of fnspeak-server in
/// place of FnSpeak Cloud, and the iPhone link, which makes this Mac the
/// server for your phone.
struct SelfHostingTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var account = AccountController.shared

    @State private var serverField = ""
    /// Decided once when the page opens, so turning the link off doesn't
    /// grey the switch out from under you.
    @State private var phoneAvailable = PhoneLinkSections.isAvailable(developer: BuildFlavor.isDeveloper, linkOn: PhoneLink.shared.enabled)

    var body: some View {
        KitForm {
            serverSection
            PhoneLinkSections(available: phoneAvailable)
        }
        .disabled(account.busy)
        .onAppear {
            serverField = account.usesCloud ? "" : prefs.serverURL
        }
    }

    private var serverSection: some View {
        KitSection(title: "Your own server",
                   footer: "For people who run their own copy of fnspeak-server, for example with Docker. Changing the server signs you out.") {
            LabeledContent("Using", value: account.usesCloud ? "FnSpeak Cloud" : prefs.serverURL)
            HStack {
                TextField("Server URL", text: $serverField, prompt: Text("https://fnspeak.example.com"))
                    .onSubmit(useOwnServer)
                Button("Use", action: useOwnServer)
                    .disabled(ServerClient.normalize(serverField) == nil
                              || ServerClient.normalize(serverField) == ServerClient.normalize(prefs.serverURL))
            }
            if !account.usesCloud {
                HStack {
                    Button("Go back to FnSpeak Cloud") {
                        account.useServer(ServerClient.cloudURL)
                        serverField = ""
                    }
                    Spacer()
                    if !account.isSignedIn {
                        Button("Sign in") { SettingsRouter.shared.tab = .account }
                    }
                }
            }
        }
    }

    private func useOwnServer() {
        account.useServer(serverField)
        if let url = ServerClient.normalize(serverField) { serverField = url.absoluteString }
    }
}
