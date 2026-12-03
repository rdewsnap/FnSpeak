// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// Under the Cloud card: the plan, and the way to start it. Signed out it
/// asks for the sign-in (Settings → Account, where it always happens);
/// signed in it shows the server's own plan words and buttons, and a button
/// opens the website's checkout in the browser. No price is ever written
/// here: there's no public source for one before sign-in.
struct CloudPlanRow: View {
    let state: CloudPlanState
    /// Sign in, in Settings → Account.
    var signIn: () -> Void = { SettingsRouter.shared.tab = .account }
    /// One of the server's plan buttons.
    var open: (ServerClient.Plan.Action) -> Void = { AccountController.shared.open($0) }

    var body: some View {
        HStack(alignment: .center, spacing: Theme.Space.m) {
            Image(systemName: symbol)
                .font(.system(size: 14))
                .foregroundStyle(Theme.textSoft)
                .frame(width: 22)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.text)
                    .fixedSize(horizontal: false, vertical: true)
                if let detail {
                    Text(detail).font(.system(size: 12)).foregroundStyle(Theme.textSoft)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: Theme.Space.m)
            buttons
        }
    }

    private var symbol: String {
        switch state {
        case .signedOut: return "person.crop.circle"
        case .signedIn: return "person.crop.circle.badge.checkmark"
        case .plan: return "creditcard"
        }
    }

    private var title: String {
        switch state {
        case .signedOut: return "FnSpeak Cloud needs an account"
        case .signedIn(let email): return email.map { "Signed in as \($0)" } ?? "Signed in"
        case .plan(let summary, _): return summary
        }
    }

    private var detail: String? {
        switch state {
        case .signedOut: return "Sign in to see the plans. You finish starting one in your browser."
        case .signedIn: return nil
        case .plan(_, let actions): return actions.isEmpty ? nil : "Opens in your browser."
        }
    }

    @ViewBuilder private var buttons: some View {
        switch state {
        case .signedOut:
            Button("Sign in to see plans", action: signIn)
        case .signedIn:
            EmptyView()
        case .plan(_, let actions):
            HStack(spacing: Theme.Space.s) {
                ForEach(actions) { action in
                    Button(action.title) { open(action) }
                }
            }
        }
    }
}
