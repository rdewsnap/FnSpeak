// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import CryptoKit
import Foundation

/// The optional FnSpeak account: signing in by magic link, the user's
/// teams, invites, and the team glossary. Signed out, none of this
/// does anything and nothing is sent anywhere.
@MainActor
final class AccountController: ObservableObject {
    static let shared = AccountController()

    enum Phase: Equatable {
        case signedOut
        /// A sign-in link is on its way to this address.
        case waitingForLink(email: String)
        case signedIn
    }

    @Published private(set) var phase: Phase
    @Published var me: ServerClient.Me?
    /// Nil when signed out, or when the server has no plans to show.
    @Published private(set) var plan: ServerClient.Plan?
    @Published private(set) var teamDetails: [String: ServerClient.TeamDetail] = [:]
    @Published private(set) var pendingInvites: [String: [ServerClient.Invite]] = [:]
    /// Each team's shared glossary, for the team's panel.
    @Published private(set) var teamGlossaries: [String: [ServerClient.GlossaryTerm]] = [:]
    /// The server can sign people in with Google.
    @Published private(set) var offersGoogle = false
    @Published private(set) var busy = false
    /// A delete-account request is on its way.
    @Published private(set) var deletingAccount = false
    @Published var error: String?
    @Published var notice: String? { didSet { noticeSymbol = "checkmark.circle" } }
    /// The symbol beside `notice`: a tick for something done, a pause for
    /// purchases that are switched off. Set after the notice it goes with.
    @Published var noticeSymbol = "checkmark.circle"

    /// Set by the app delegate at launch.
    weak var engine: EngineController?

    private let prefs = Preferences.shared

    private init() {
        // The preview hooks decide before the Keychain is read, so a render
        // run from another binary never asks for the saved sign-in.
        let previewing = ProcessInfo.processInfo.environment["FNSPEAK_PREVIEW_SIGNIN"] != nil || Self.previewsPlan
        phase = !previewing && Keychain.read(account: Preferences.accountKeychainAccount) != nil ? .signedIn : .signedOut
        if ProcessInfo.processInfo.environment["FNSPEAK_PREVIEW_SIGNIN"] != nil {
            // Dev hook: draw the account page signed out, with Google on offer.
            phase = .signedOut
            offersGoogle = true
        } else if Self.previewsPlan {
            phase = .signedIn
            plan = ServerClient.Plan(
                summary: "Example plan",
                detail: "Billed monthly.",
                progress: nil,
                actions: [.init(id: "change", title: "Change plan")]
            )
            if Self.previewsTeam { previewTeam() }
        }
    }

    /// Dev hook: a made-up team the signed-in person owns, with members, a
    /// pending invite and a few shared terms.
    static let previewsTeam = ProcessInfo.processInfo.environment["FNSPEAK_PREVIEW_PLAN"] == "team"
    static let previewTeamId = "preview-team"

    private func previewTeam() {
        let id = Self.previewTeamId
        me = ServerClient.Me(
            user: .init(id: "u1", email: "sam@example.com"),
            teams: [ServerClient.Team(id: id, name: "Acme Studio", personal: false, role: "owner")]
        )
        teamDetails[id] = ServerClient.TeamDetail(id: id, name: "Acme Studio", personal: false, role: "owner", members: [
            .init(userId: "u1", email: "sam@example.com", role: "owner"),
            .init(userId: "u2", email: "priya@example.com", role: "admin"),
            .init(userId: "u3", email: "lee@example.com", role: "member"),
        ])
        pendingInvites[id] = [ServerClient.Invite(id: "i1", email: "jo@example.com", role: "member", expiresAt: 0)]
        teamGlossaries[id] = [
            .init(id: "g1", teamId: id, term: "Kubernetes", addedBy: "sam@example.com"),
            .init(id: "g2", teamId: id, term: "Priya Raghunathan", addedBy: "priya@example.com"),
            .init(id: "g3", teamId: id, term: "pgvector", addedBy: "lee@example.com"),
        ]
    }

    /// Dev hook: draw the account page signed in, on a made-up plan.
    private static let previewsPlan = ProcessInfo.processInfo.environment["FNSPEAK_PREVIEW_PLAN"] != nil

    var isSignedIn: Bool { phase == .signedIn }
    var email: String? { me?.user.email ?? prefs.accountEmail }
    var teams: [ServerClient.Team] { me?.teams ?? [] }
    /// Teams other than the personal one, which is just the user.
    var sharedTeams: [ServerClient.Team] { teams.filter { !$0.personal } }
    var usesCloud: Bool { ServerClient.normalize(prefs.serverURL) == ServerClient.normalize(ServerClient.cloudURL) }

    var client: ServerClient? {
        guard let url = ServerClient.normalize(prefs.serverURL) else { return nil }
        return ServerClient(baseURL: url, token: Keychain.read(account: Preferences.accountKeychainAccount))
    }

    // MARK: - Signing in

    /// Where this Mac keeps its half of an emailed sign-in in progress. The
    /// server is told only its hash, so the link in the email signs nobody
    /// in without it, and it has to outlive a relaunch of the app.
    private static let linkVerifierAccount = "signin-link-verifier"

    func requestLink(email: String) {
        let email = email.trimmingCharacters(in: .whitespacesAndNewlines)
        guard email.contains("@") else { return error = "Enter your email address." }
        var bytes = [UInt8](repeating: 0, count: 32)
        let random = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess
        let verifier = random ? "fsv_" + bytes.map { String(format: "%02x", $0) }.joined() : nil
        let challenge = verifier.map { SHA256.hash(data: Data($0.utf8)).map { String(format: "%02x", $0) }.joined() }
        run { client in
            try await client.requestSignInLink(email: email, challenge: challenge)
            if let verifier {
                Keychain.write(verifier, account: Self.linkVerifierAccount)
            } else {
                Keychain.delete(account: Self.linkVerifierAccount)
            }
            self.phase = .waitingForLink(email: email)
            self.notice = "Check your email and click the link. It signs you in here."
        }
    }

    /// The emailed link was clicked and the browser handed its token back
    /// to the app.
    func completeSignIn(linkToken: String) {
        guard !isSignedIn else { return }
        completeSignIn(pasted: linkToken)
    }

    /// Finish signing in with what the user pasted: the link from the
    /// email, the token inside it, or an API token from the browser page.
    func completeSignIn(pasted: String) {
        let text = pasted.trimmingCharacters(in: .whitespacesAndNewlines)
        if let apiToken = Self.token(prefixed: "fst_", in: text) {
            return run { client in
                var client = client
                client.token = apiToken
                let me = try await client.me()
                self.didSignIn(token: apiToken, tokenId: nil, me: me)
            }
        }
        guard let linkToken = Self.token(prefixed: "fsl_", in: text) else {
            return error = "Paste the whole sign-in link from the email."
        }
        run { client in
            let verifier = Keychain.read(account: Self.linkVerifierAccount)
            let verified: ServerClient.Verified
            do {
                verified = try await client.verify(linkToken: linkToken, deviceName: Self.deviceName, verifier: verifier)
            } catch ServerError.rejected where verifier != nil {
                // A link that wasn't asked for from here (the website's, or
                // an older one) isn't tied to this Mac. A refusal uses
                // nothing up, so it can be tried plain.
                verified = try await client.verify(linkToken: linkToken, deviceName: Self.deviceName)
            }
            var signedIn = client
            signedIn.token = verified.token
            let me = try await signedIn.me()
            self.didSignIn(token: verified.token, tokenId: verified.tokenId, me: me)
        }
    }

    // MARK: - Google

    /// This Mac's half of a Google sign-in in progress. It never leaves the
    /// app except to collect the finished sign-in from the server.
    private var googleVerifier: String?

    /// Ask the server whether it offers Google sign-in.
    func checkSignInProviders() {
        guard ProcessInfo.processInfo.environment["FNSPEAK_PREVIEW_SIGNIN"] == nil else { return }
        guard !isSignedIn, let client else { return offersGoogle = false }
        Task {
            let providers = try? await client.signInProviders()
            self.offersGoogle = providers?.google ?? false
        }
    }

    /// Open the browser to sign in with Google. The browser is given only a
    /// hash of a secret made up here, so nothing it sees can sign anyone in.
    func signInWithGoogle() {
        guard let base = ServerClient.normalize(prefs.serverURL) else { return error = ServerError.invalidURL.errorDescription }
        var bytes = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else {
            return error = "Couldn't start Google sign-in. Try the emailed link instead."
        }
        let verifier = "fsg_" + bytes.map { String(format: "%02x", $0) }.joined()
        let challenge = SHA256.hash(data: Data(verifier.utf8)).map { String(format: "%02x", $0) }.joined()
        var components = URLComponents(url: base.appendingPathComponent("v1/auth/google"), resolvingAgainstBaseURL: false)
        components?.queryItems = [URLQueryItem(name: "challenge", value: challenge)]
        guard let url = components?.url else { return error = ServerError.invalidURL.errorDescription }
        googleVerifier = verifier
        error = nil
        notice = "Finish signing in with Google in your browser, then come back here."
        NSWorkspace.shared.open(url)
    }

    /// Collect a Google sign-in if the browser has finished it. Called when
    /// the browser hands back to the app and when the app comes forward.
    func finishGoogleSignIn() {
        guard let verifier = googleVerifier, !isSignedIn, let client else { return }
        Task {
            do {
                let verified = try await client.verify(linkToken: verifier, deviceName: Self.deviceName)
                var signedIn = client
                signedIn.token = verified.token
                let me = try await signedIn.me()
                self.googleVerifier = nil
                self.didSignIn(token: verified.token, tokenId: verified.tokenId, me: me)
            } catch ServerError.rejected {
                // Not finished in the browser yet. Try again next time.
            } catch {
                Log.error("Google sign-in: \(error.localizedDescription)")
            }
        }
    }

    func cancelSignIn() {
        googleVerifier = nil
        Keychain.delete(account: Self.linkVerifierAccount)
        phase = .signedOut
        notice = nil
        error = nil
    }

    private func didSignIn(token: String, tokenId: String?, me: ServerClient.Me) {
        Keychain.delete(account: Self.linkVerifierAccount)
        Keychain.write(token, account: Preferences.accountKeychainAccount)
        prefs.accountEmail = me.user.email
        prefs.accountUserId = me.user.id
        prefs.accountTokenId = tokenId
        self.me = me
        phase = .signedIn
        // FnSpeak Cloud, or a cleanup model on the user's own server, can
        // start now that there's a token.
        if prefs.usesCloud || (prefs.mode == "ownModel" && prefs.cloudProvider == .fnspeak) { engine?.reconfigureCleanup() }
        refresh()
        notice = "Signed in as \(me.user.email)."
        Log.info("Signed in to \(prefs.serverURL)")
        NotificationCenter.default.post(name: .accountChanged, object: self)
    }

    /// `revokeOnServer` is false when the server has already dropped the
    /// token, as after deleting the account.
    func signOut(revokeOnServer: Bool = true) {
        let client = revokeOnServer ? self.client : nil
        let tokenId = prefs.accountTokenId
        Keychain.delete(account: Preferences.accountKeychainAccount)
        prefs.accountEmail = nil
        prefs.accountUserId = nil
        prefs.accountTokenId = nil
        me = nil
        plan = nil
        teamDetails = [:]
        pendingInvites = [:]
        teamGlossaries = [:]
        phase = .signedOut
        notice = nil
        error = nil
        // Without the token neither FnSpeak Cloud nor the user's own server
        // can be used. The choice stays, so signing back in picks it up;
        // meanwhile dictation runs on this Mac and Home says why.
        if prefs.usesCloud || (prefs.mode == "ownModel" && prefs.cloudProvider == .fnspeak) { engine?.reconfigureCleanup() }
        NotificationCenter.default.post(name: .accountChanged, object: self)
        // Revoke this Mac's token on the server; signed out locally either way.
        if let client, let tokenId {
            Task { try? await client.revokeToken(id: tokenId) }
        }
        Log.info("Signed out")
    }

    /// Delete the account on the server, then sign out here the way Sign
    /// out does. If the server says no, stay signed in and show why.
    func deleteAccount() {
        guard isSignedIn, !deletingAccount, let client else { return }
        busy = true
        deletingAccount = true
        error = nil
        notice = nil
        Task {
            let outcome = await client.deleteAccount()
            self.busy = false
            self.deletingAccount = false
            switch outcome {
            case .deleted:
                Log.info("Account deleted")
                self.signOut(revokeOnServer: false)
                self.notice = "Your account was deleted."
            case .signedOut(let message):
                Log.info("Account: token rejected while deleting the account, signed out")
                self.signOut(revokeOnServer: false)
                self.error = message
            case .failed(let message):
                Log.error("Account: couldn't delete the account")
                self.error = message
            }
        }
    }

    /// Point the app at another server. Signs out of the current one.
    func useServer(_ typed: String) {
        guard let url = ServerClient.normalize(typed) else { return error = ServerError.invalidURL.errorDescription }
        if isSignedIn { signOut() }
        prefs.serverURL = url.absoluteString
        phase = .signedOut
        error = nil
        notice = nil
        googleVerifier = nil
        checkSignInProviders()
    }

    // MARK: - Account details

    func refresh() {
        guard isSignedIn, !Self.previewsPlan else { return }
        run(quiet: true) { client in
            var me = try await client.me()
            // Signed out while asking: don't bring the old account back.
            guard self.isSignedIn else { return }
            // A change still being saved wins over what the server said before it.
            if let saving = self.savingShareImprovement { me.shareImprovement = saving }
            self.me = me
            let plan = try? await client.plan()
            guard self.isSignedIn else { return }
            self.plan = plan
            // Every member can see who is on a team and what it shares.
            for team in self.sharedTeams { try await self.loadTeam(team.id, client: client) }
        }
    }

    // MARK: - Help improve FnSpeak

    /// The "Help improve FnSpeak" switch is for FnSpeak Cloud accounts,
    /// signed in, on a server that says where the setting stands. An older
    /// server leaves the field out and the switch stays hidden.
    nonisolated static func showsImprovementSwitch(signedIn: Bool, onFnSpeakCloud: Bool, me: ServerClient.Me?) -> Bool {
        signedIn && onFnSpeakCloud && me?.shareImprovement != nil
    }

    var showsImprovementSwitch: Bool {
        Self.showsImprovementSwitch(signedIn: isSignedIn, onFnSpeakCloud: usesCloud, me: me)
    }

    /// The "Help improve FnSpeak" value being saved, while it is.
    @Published private(set) var savingShareImprovement: Bool?

    /// Turn "Help improve FnSpeak" on or off. The switch moves at once and
    /// then shows what the server has, read back from it if saving fails.
    func setShareImprovement(_ on: Bool) {
        guard showsImprovementSwitch, savingShareImprovement == nil, me?.shareImprovement != on else { return }
        let before = me?.shareImprovement
        savingShareImprovement = on
        me?.shareImprovement = on
        run { client in
            do {
                let now = try await client.setShareImprovement(on)
                self.savingShareImprovement = nil
                self.me?.shareImprovement = now
                Log.info("Help improve FnSpeak is \(now == true ? "on" : "off")")
            } catch {
                let server = try? await client.me()
                self.savingShareImprovement = nil
                self.me?.shareImprovement = server?.shareImprovement ?? before
                throw error
            }
        }
    }

    /// Open the page for something the server offers on the plan, such as
    /// changing it. It always opens in the browser.
    func open(_ action: ServerClient.Plan.Action) {
        guard ServerClient.Plan.offersTeamPlans || !ServerClient.Plan.isTeamPlan(action) else { return }
        run { client in
            let url: URL
            do {
                url = try await client.planLink(for: action)
            } catch {
                guard let notice = Self.purchaseNotice(for: error) else { throw error }
                Log.info("Account: checkout refused (\(error.localizedDescription)), shown as paused")
                self.notice = notice
                self.noticeSymbol = "pause.circle"
                return
            }
            // A web page and nothing else: never a file or another app's URL scheme.
            let local = url.scheme == "http" && ["localhost", "127.0.0.1"].contains(url.host ?? "")
            guard url.scheme == "https" || local else { throw ServerError.unexpectedResponse }
            NSWorkspace.shared.open(url)
            self.notice = "Finish in your browser. This page updates when you come back."
        }
    }

    nonisolated static let purchasesPaused = "Cloud purchases are paused for now. Everything you already have keeps working."

    /// What to say, calmly, when the server won't open a checkout: purchases
    /// switched off for now, however the server puts it. Nil for problems
    /// that are worth showing as one (offline, signed out, a server fault).
    nonisolated static func purchaseNotice(for error: Error) -> String? {
        switch error as? ServerError {
        case .purchasesPaused(let message): return message
        case .rejected(let status, _) where [403, 409, 410, 503].contains(status): return purchasesPaused
        default: return nil
        }
    }

    func loadTeam(_ id: String, client: ServerClient) async throws {
        let detail = try await client.team(id: id)
        teamDetails[id] = detail
        if detail.role == "owner" || detail.role == "admin" {
            pendingInvites[id] = try await client.invites(team: id)
        }
        teamGlossaries[id] = try await client.glossary(team: id)
    }

    /// Called when the server says the token is no longer good.
    func tokenRejected() {
        guard isSignedIn else { return }
        Log.info("Server rejected the account token; signing out")
        signOut()
        error = ServerError.signedOut.errorDescription
    }

    // MARK: - Helpers

    func run(quiet: Bool = false, _ work: @escaping (ServerClient) async throws -> Void) {
        guard let client else { return error = ServerError.invalidURL.errorDescription }
        if !quiet { busy = true; error = nil; notice = nil }
        Task {
            do {
                try await work(client)
            } catch ServerError.signedOut where self.isSignedIn {
                self.tokenRejected()
            } catch {
                if !quiet || self.error == nil { self.error = error.localizedDescription }
                Log.error("Account: \(error.localizedDescription)")
            }
            if !quiet { self.busy = false }
        }
    }

    /// The first `prefix…` token in a pasted link or string, e.g. `fsl_…` in a sign-in link.
    static func token(prefixed prefix: String, in text: String) -> String? {
        guard let start = text.range(of: prefix) else { return nil }
        let token = text[start.lowerBound...].prefix { $0.isLetter || $0.isNumber || $0 == "_" }
        return token.count > prefix.count + 8 ? String(token) : nil
    }

    private static var deviceName: String {
        "FnSpeak on \(Host.current().localizedName ?? "a Mac")"
    }
}

extension Notification.Name {
    /// Posted when the user signs in or out.
    static let accountChanged = Notification.Name("com.fnspeak.accountChanged")
}
