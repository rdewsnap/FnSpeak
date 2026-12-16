// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// Optional FnSpeak account: sign in to FnSpeak Cloud or your own
/// server. Everything else in FnSpeak works the same without one.
struct AccountTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var account = AccountController.shared

    @State private var email = ""
    @State private var pasted = ""
    @State private var confirmingDelete = false

    var body: some View {
        KitForm {
            introSection
            if account.isSignedIn {
                signedInSection
                planSection
                improvementSection
                SyncSettingsSection()
                TeamsSection()
            } else {
                signInSection
            }
            if let message = account.error {
                KitSection { Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(.orange) }
            } else if let notice = account.notice {
                KitSection { Label(notice, systemImage: account.noticeSymbol).foregroundStyle(.secondary) }
            }
            privacySection
            selfHostedSection
        }
        .disabled(account.busy)
        .onAppear {
            email = prefs.accountEmail ?? ""
            account.refresh()
            account.checkSignInProviders()
        }
        // Coming back from a page the plan section opened in the browser.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            account.refresh()
            account.finishGoogleSignIn()
        }
    }

    // MARK: - What an account is

    private var introSection: some View {
        KitSection {
            VStack(alignment: .leading, spacing: 6) {
                Text("An account adds sync between your Macs, teams with a shared glossary, and hosted cleanup and meeting summaries for when you'd rather not run the model here.")
                if !account.usesCloud {
                    Text("Using your own server at \(prefs.serverURL).")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    // MARK: - Self-hosted server

    /// Out of the way at the bottom: almost nobody runs their own server.
    /// The setting itself lives under Self-hosting.
    private var selfHostedSection: some View {
        KitSection {
            HStack {
                Text("Run your own FnSpeak server? Set it up in Self-hosting.").foregroundStyle(.secondary)
                Spacer()
                Button("Open Self-hosting") { SettingsRouter.shared.tab = .selfHosting }
            }
        }
    }

    // MARK: - Signing in

    @ViewBuilder private var signInSection: some View {
        KitSection(title: "Sign in") {
            switch account.phase {
            case .waitingForLink(let address):
                Text("We sent a link to **\(address)**. Click it on this Mac and you're signed in here. If the email is on another device, copy the link and paste it below.")
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    TextField("Sign-in link or token", text: $pasted).onSubmit(finish)
                    Button("Sign in", action: finish).disabled(pasted.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                HStack {
                    Button("Send another link") { account.requestLink(email: address) }
                    Button("Use a different email") { account.cancelSignIn() }
                }
            default:
                if account.offersGoogle {
                    Button("Continue with Google") { account.signInWithGoogle() }
                        .buttonStyle(.kitPrimary)
                    Text("Or use your email:")
                        .font(.callout).foregroundStyle(.secondary)
                }
                HStack {
                    TextField("Email", text: $email, prompt: Text("you@example.com"))
                        .textContentType(.emailAddress)
                        .onSubmit { account.requestLink(email: email) }
                    Button("Email me a sign-in link") { account.requestLink(email: email) }
                        .disabled(!email.contains("@"))
                }
                Text("No password: you get a link that works once, for 15 minutes.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if account.busy { ProgressView().controlSize(.small) }
        }
    }

    private func finish() {
        account.completeSignIn(pasted: pasted)
        pasted = ""
    }

    // MARK: - Signed in

    private var signedInSection: some View {
        KitSection(title: "Signed in") {
            LabeledContent("Email", value: account.email ?? "—")
            if !account.usesCloud {
                LabeledContent("Server", value: prefs.serverURL)
            }
            HStack {
                Button("Refresh") { account.refresh() }
                Spacer()
                Button("Sign out", role: .destructive) { account.signOut() }
            }
            HStack {
                Spacer()
                if account.deletingAccount {
                    ProgressView().controlSize(.small)
                    Text("Deleting your account…").font(.callout).foregroundStyle(.secondary)
                }
                Button("Delete account…", role: .destructive) { confirmingDelete = true }
                    .buttonStyle(KitButtonStyle(kind: .destructive, size: .small))
            }
        }
        .sheet(isPresented: $confirmingDelete) {
            DeleteAccountSheet {
                confirmingDelete = false
                account.deleteAccount()
            } cancel: {
                confirmingDelete = false
            }
        }
    }

    // MARK: - Plan

    /// Shown only when the server describes a plan. Its words and buttons
    /// come from the server. The server's `detail` and `progress` (how much
    /// of the month's allowance is used) are still read but not shown:
    /// FnSpeak Cloud has no usage limits to count against. If the server
    /// does turn a request away, that error still comes through as before.
    @ViewBuilder private var planSection: some View {
        if let plan = account.plan, let summary = plan.summary {
            KitSection(title: "Plan") {
                Text(summary)
                ForEach(plan.offeredActions) { action in
                    Button(action.title) { account.open(action) }
                }
            }
        }
    }

    // MARK: - Help improve FnSpeak

    /// Off unless the user turns it on. Only for FnSpeak Cloud accounts on
    /// a server that offers it.
    @ViewBuilder private var improvementSection: some View {
        if account.showsImprovementSwitch {
            KitSection {
                Toggle("Help improve FnSpeak", isOn: Binding(
                    get: { account.me?.shareImprovement ?? false },
                    set: { account.setShareImprovement($0) }
                ))
                .disabled(account.savingShareImprovement != nil)
                Text(Self.improvementExplanation)
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    /// Shown beside FnSpeak Cloud dictation wherever settings say where it
    /// goes. True of the Cloud server: dictation audio and text are never
    /// logged or stored, only usage counts, unless Help improve FnSpeak is
    /// on (see `improvementExplanation`). Notes and meetings that Sync
    /// uploads are a separate thing, described with Sync.
    static let cloudPrivacyLine = "FnSpeak Cloud doesn't save your dictations or use them for training unless you turn on Help improve FnSpeak."

    static let improvementExplanation = "When this is on, FnSpeak keeps the text of your Cloud dictations (what it heard, the final text, the style and the app's name) to improve FnSpeak, never the audio. Shared text is kept for 12 months, then deleted. Turning it off deletes what was kept, and so does deleting your account."

    // MARK: - Privacy

    private var privacySection: some View {
        KitSection(title: "What is sent") {
            VStack(alignment: .leading, spacing: 6) {
                Text("Signed out, nothing is sent to FnSpeak's servers.")
                Text("Signed in, the server gets your email address and, when you use them:")
                Text("• **Dictation audio** goes to FnSpeak Cloud's speech host only when FnSpeak runs on FnSpeak Cloud, and isn't kept. Otherwise speech is transcribed on this Mac.")
                Text("• **Notes and meetings** (titles, text, summaries, action items and transcript text) only while **Sync** is on. They're private to you unless you share one with a team.")
                Text("• **Shared items** are readable by every member of that team. Only you can change or delete them.")
                Text("• **Your teams' glossaries** are downloaded into your vocabulary. Your own vocabulary is only shared if you add it to a team's glossary, but up to 40 of its words go with each Cloud request to help spell them.")
                if account.usesCloud {
                    Text("• **Dictation text** when FnSpeak runs on FnSpeak Cloud, and **meeting transcripts** for summaries. The server stores token counts, not the text, unless you turn on **Help improve FnSpeak**, which keeps the text of your Cloud dictations.")
                } else {
                    Text("• **Dictation text** when Cleanup uses \(Preferences.CloudProviderChoice.fnspeak.label), and **meeting transcripts** for summaries. The server stores token counts, not the text.")
                }
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Asks before deleting the account. Cancel is the default button, so
/// Return can't delete anything.
struct DeleteAccountSheet: View {
    let delete: () -> Void
    let cancel: () -> Void

    static let title = "Delete your FnSpeak account?"
    static let lines = [
        "This deletes your account, your synced notes and meetings, and your team glossary and snippets on the server. It can't be undone.",
        "If you have a FnSpeak Cloud subscription, it won't renew. You've already paid for this period, so there's no refund, but your account and its data are deleted now.",
        "Dictation history and notes stored on this Mac stay here. You can delete them in Settings.",
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(Self.title).font(.headline)
            ForEach(Self.lines, id: \.self) { line in
                Text(line).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button("Cancel", action: cancel)
                    .keyboardShortcut(.defaultAction)
                Button("Delete Account", role: .destructive, action: delete)
                    .buttonStyle(KitButtonStyle(kind: .destructive))
            }
            .padding(.top, 4)
        }
        .padding(20)
        .frame(width: 440)
        // Escape cancels too.
        .onExitCommand(perform: cancel)
    }
}
