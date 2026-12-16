// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Talks to a FnSpeak server: FnSpeak Cloud, or anyone's self-hosted
/// copy of `crates/fnspeak-server`. Every call is optional; the app works
/// the same without an account.
struct ServerClient {
    /// The hosted service, from `cloud_api_base` in Cargo.toml
    /// (Generated/BuildSettings.swift). Self-hosters type their own URL in
    /// Settings.
    static let cloudURL = BuildSettings.cloudAPIBase

    let baseURL: URL
    var token: String?

    init(baseURL: URL, token: String? = nil) {
        self.baseURL = baseURL
        self.token = token
    }

    /// A server address as typed: trims spaces and trailing slashes, adds
    /// https:// when no scheme is given. Nil when it isn't a usable URL.
    static func normalize(_ typed: String) -> URL? {
        var text = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        while text.hasSuffix("/") { text.removeLast() }
        if text.hasSuffix("/v1") { text.removeLast(3) }
        if !text.contains("://") { text = "https://" + text }
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https", url.host != nil else { return nil }
        return url
    }

    // MARK: - Sign-in

    /// Ask for a sign-in link. With a `challenge` (the SHA-256 of a secret
    /// this Mac keeps) the link opens the app and only this Mac can finish
    /// it. Servers from before that ignore the field and send a plain link.
    func requestSignInLink(email: String, challenge: String? = nil) async throws {
        var body = ["email": email]
        if let challenge { body["challenge"] = challenge }
        let _: Status = try await send("POST", "auth/magic-link", body: body, authorized: false)
    }

    /// Swap the token from a sign-in link for an API token named after this
    /// Mac. `verifier` is the secret behind the challenge the link was asked
    /// for with, if it was.
    func verify(linkToken: String, deviceName: String, verifier: String? = nil) async throws -> Verified {
        var body = ["token": linkToken, "name": deviceName]
        if let verifier { body["verifier"] = verifier }
        return try await send("POST", "auth/verify", body: body, authorized: false)
    }

    /// Ways to sign in besides an emailed link. Older servers don't have
    /// this page; treat that as none.
    func signInProviders() async throws -> SignInProviders {
        try await send("GET", "auth/providers", authorized: false)
    }

    func me() async throws -> Me {
        try await send("GET", "me")
    }

    /// Turn "Help improve FnSpeak" on or off for this account. Returns the
    /// setting as the server now has it, read back from `/v1/me` when the
    /// answer doesn't say.
    func setShareImprovement(_ on: Bool) async throws -> Bool? {
        let data = try await execute(shareImprovementRequest(on))
        if let now = Self.shareImprovement(in: data) { return now }
        return try await me().shareImprovement
    }

    /// `PATCH /v1/me` with `{"share_improvement": on}`.
    func shareImprovementRequest(_ on: Bool) throws -> URLRequest {
        try prepared("PATCH", "me", query: [:], body: ["share_improvement": on], authorized: true)
    }

    /// The setting in an answer that has it, at the top level.
    static func shareImprovement(in data: Data) -> Bool? {
        struct Answer: Decodable { let shareImprovement: Bool? }
        return (try? decoder.decode(Answer.self, from: data))?.shareImprovement
    }

    /// The account's plan, as the server describes it. A server without
    /// plans has no such page, and the app shows nothing.
    func plan() async throws -> Plan {
        try await send("GET", "billing")
    }

    /// The web page for one of the plan's actions.
    func planLink(for action: Plan.Action) async throws -> URL {
        struct Link: Decodable { let url: URL }
        let link: Link = try await send("POST", "billing/open", body: ["id": action.id])
        return link.url
    }

    /// What deleting the account came to.
    enum DeleteAccountOutcome: Equatable {
        /// Gone (204): sign out here.
        case deleted
        /// The token no longer works (401), so sign out here, but the
        /// account may not be gone. The message says so.
        case signedOut(String)
        /// Nothing was deleted. The message says why, in words for the user.
        case failed(String)
    }

    /// `DELETE /v1/me` with the confirmation the server asks for.
    func deleteAccountRequest() throws -> URLRequest {
        try prepared("DELETE", "me", query: [:], body: ["confirm": "delete my account"], authorized: true)
    }

    /// Delete the account and everything the server keeps for it.
    func deleteAccount() async -> DeleteAccountOutcome {
        do {
            let (data, response) = try await Self.session.data(for: deleteAccountRequest())
            return Self.deleteAccountOutcome(status: (response as? HTTPURLResponse)?.statusCode ?? 0, data: data)
        } catch let error as URLError {
            return .failed(ServerError.network(error).errorDescription ?? Self.deleteAccountFallback)
        } catch {
            return .failed(error.localizedDescription)
        }
    }

    static let deleteAccountFallback = "Couldn't delete your account. Try again in a few minutes."

    /// Only 204 means deleted: a captive portal or proxy can answer 200.
    /// A 401 means the token no longer works, so there is nothing to stay
    /// signed in to, but not that the account is gone. A server from before
    /// account deletion has no such route. A 400 would be the app's own
    /// mistake, in API words. Otherwise the server's own message, unless
    /// it's an internal error.
    static func deleteAccountOutcome(status: Int, data: Data) -> DeleteAccountOutcome {
        switch status {
        case 204: return .deleted
        case 401: return .signedOut("You're signed out. We couldn't confirm your account was deleted; sign in and try again if it still exists.")
        case 404, 405: return .failed("This server doesn't support deleting accounts yet.")
        case 200..<300, 400: return .failed(deleteAccountFallback)
        default: break
        }
        struct Envelope: Decodable {
            struct Body: Decodable {
                let code: String?
                let message: String?
            }
            let error: Body
        }
        guard let body = (try? decoder.decode(Envelope.self, from: data))?.error,
              body.code != "internal",
              let message = body.message?.trimmingCharacters(in: .whitespacesAndNewlines), !message.isEmpty
        else { return .failed(deleteAccountFallback) }
        return .failed(message.prefix(1).uppercased() + message.dropFirst())
    }

    func revokeToken(id: String) async throws {
        try await sendEmpty("DELETE", "tokens/\(id)")
    }

    // MARK: - Teams

    func teams() async throws -> [Team] {
        let list: TeamList = try await send("GET", "teams")
        return list.teams
    }

    func createTeam(name: String) async throws -> Team {
        try await send("POST", "teams", body: ["name": name])
    }

    func team(id: String) async throws -> TeamDetail {
        try await send("GET", "teams/\(id)")
    }

    func renameTeam(id: String, name: String) async throws {
        let _: Renamed = try await send("PATCH", "teams/\(id)", body: ["name": name])
    }

    func setRole(_ role: String, of userId: String, team teamId: String) async throws {
        let _: Renamed = try await send("PATCH", "teams/\(teamId)/members/\(userId)", body: ["role": role])
    }

    /// Removes someone from a team, or the caller if it's their own id.
    func removeMember(_ userId: String, team teamId: String) async throws {
        try await sendEmpty("DELETE", "teams/\(teamId)/members/\(userId)")
    }

    func revokeInvite(id: String, team teamId: String) async throws {
        try await sendEmpty("DELETE", "teams/\(teamId)/invites/\(id)")
    }

    func invite(email: String, role: String, toTeam teamId: String) async throws -> Invite {
        try await send("POST", "teams/\(teamId)/invites", body: ["email": email, "role": role])
    }

    func invites(team teamId: String) async throws -> [Invite] {
        let list: InviteList = try await send("GET", "teams/\(teamId)/invites")
        return list.invites
    }

    func invite(token: String) async throws -> InviteInfo {
        try await send("GET", "invites/\(token)", authorized: false)
    }

    func acceptInvite(token: String) async throws -> AcceptedInvite {
        try await send("POST", "invites/\(token)/accept", body: [String: String]())
    }

    // MARK: - Glossary

    /// Terms from every team the user is on.
    func glossary() async throws -> [GlossaryTerm] {
        let list: GlossaryList = try await send("GET", "glossary")
        return list.terms
    }

    /// One team's terms, with who added each.
    func glossary(team teamId: String) async throws -> [GlossaryTerm] {
        let list: GlossaryList = try await send("GET", "teams/\(teamId)/glossary")
        return list.terms
    }

    func removeGlossaryTerm(id: String, team teamId: String) async throws {
        try await sendEmpty("DELETE", "teams/\(teamId)/glossary/\(id)")
    }

    func addGlossaryTerms(_ terms: [String], team teamId: String) async throws {
        let _: AddedTerms = try await send("POST", "teams/\(teamId)/glossary", body: ["terms": terms])
    }

    // MARK: - Snippets

    /// Snippets from every team the user is on.
    func teamSnippets() async throws -> [TeamSnippet] {
        let list: TeamSnippetList = try await send("GET", "snippets")
        return list.snippets
    }

    func addTeamSnippet(trigger: String, text: String, team teamId: String) async throws -> TeamSnippet {
        try await send("POST", "teams/\(teamId)/snippets", body: ["trigger": trigger, "text": text])
    }

    func updateTeamSnippet(id: String, team teamId: String, trigger: String, text: String) async throws -> TeamSnippet {
        try await send("PATCH", "teams/\(teamId)/snippets/\(id)", body: ["trigger": trigger, "text": text])
    }

    func removeTeamSnippet(id: String, team teamId: String) async throws {
        try await sendEmpty("DELETE", "teams/\(teamId)/snippets/\(id)")
    }

    // MARK: - Word packs

    /// Which word packs are on or off for each platform, as chosen on any
    /// device. The server's JSON as it is: the core's `WordPackMatrix` reads it.
    func wordPackChoices() async throws -> String {
        let data = try await perform("GET", "word-pack-choices", query: [:], body: nil, authorized: true)
        return String(decoding: data, as: UTF8.self)
    }

    /// Send choices the server doesn't have yet (a JSON body from the core).
    /// Answers with all of them as they now are, as JSON.
    func pushWordPackChoices(json: String) async throws -> String {
        let data = try await perform("POST", "word-pack-choices", query: [:], body: nil, rawBody: Data(json.utf8), authorized: true)
        return String(decoding: data, as: UTF8.self)
    }

    // MARK: - Sync

    func pull(since cursor: Int64, limit: Int = 200) async throws -> Changes {
        try await send("GET", "sync", query: ["since": String(cursor), "limit": String(limit)])
    }

    func push(notes: [NoteUpload], meetings: [MeetingUpload]) async throws -> [PushResult] {
        let response: PushResponse = try await send("POST", "sync", body: PushBatch(notes: notes, meetings: meetings))
        return response.results
    }

    func note(id: String) async throws -> RemoteNote {
        try await send("GET", "notes/\(id)")
    }

    func meeting(id: String) async throws -> RemoteMeeting {
        try await send("GET", "meetings/\(id)", query: ["include_transcript": "true"])
    }

    // MARK: - Plumbing

    private static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        return e
    }()

    private static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 30
        config.timeoutIntervalForResource = 120
        config.waitsForConnectivity = false
        return URLSession(configuration: config)
    }()

    private func request(_ method: String, _ path: String, query: [String: String], authorized: Bool) throws -> URLRequest {
        var components = URLComponents(url: baseURL.appendingPathComponent("v1/" + path), resolvingAgainstBaseURL: false)
        if !query.isEmpty { components?.queryItems = query.map { URLQueryItem(name: $0.key, value: $0.value) } }
        guard let url = components?.url else { throw ServerError.invalidURL }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("FnSpeak/\(AppInfo.version) (Mac)", forHTTPHeaderField: "User-Agent")
        if authorized {
            guard let token, !token.isEmpty else { throw ServerError.signedOut }
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        return request
    }

    private func send<T: Decodable>(_ method: String, _ path: String, query: [String: String] = [:],
                                    body: (any Encodable)? = nil, authorized: Bool = true) async throws -> T {
        let data = try await perform(method, path, query: query, body: body, authorized: authorized)
        do {
            return try Self.decoder.decode(T.self, from: data)
        } catch {
            Log.error("Server: unexpected answer to \(method) /v1/\(path): \(error)")
            throw ServerError.unexpectedResponse
        }
    }

    private func sendEmpty(_ method: String, _ path: String) async throws {
        _ = try await perform(method, path, query: [:], body: nil, authorized: true)
    }

    /// `rawBody` is JSON that's already written, sent instead of `body`.
    private func perform(_ method: String, _ path: String, query: [String: String],
                         body: (any Encodable)?, rawBody: Data? = nil, authorized: Bool) async throws -> Data {
        try await execute(prepared(method, path, query: query, body: body, rawBody: rawBody, authorized: authorized))
    }

    private func prepared(_ method: String, _ path: String, query: [String: String],
                          body: (any Encodable)?, rawBody: Data? = nil, authorized: Bool) throws -> URLRequest {
        var request = try request(method, path, query: query, authorized: authorized)
        if let rawBody {
            request.httpBody = rawBody
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        } else if let body {
            request.httpBody = try Self.encoder.encode(body)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func execute(_ request: URLRequest) async throws -> Data {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await Self.session.data(for: request)
        } catch let error as URLError {
            throw ServerError.network(error)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else { throw ServerError.from(status: status, data: data) }
        return data
    }
}

// MARK: - Errors

enum ServerError: LocalizedError, Equatable {
    case signedOut
    case rateLimited
    case network(URLError)
    case invalidURL
    case unexpectedResponse
    /// The account's plan doesn't include this. The message says which does.
    case planRequired(message: String)
    /// New Cloud purchases are switched off on the server for now.
    case purchasesPaused(message: String)
    /// Anything else the server said no to, with its message.
    case rejected(status: Int, message: String)

    var errorDescription: String? {
        switch self {
        case .signedOut:
            return "Signed out. Sign in again in Settings → Account."
        case .rateLimited:
            return "Too many requests. Try again in a few minutes."
        case .network(let error):
            switch error.code {
            case .notConnectedToInternet, .networkConnectionLost: return "You appear to be offline."
            case .timedOut: return "The server didn't answer in time."
            case .cannotFindHost, .cannotConnectToHost, .dnsLookupFailed:
                return "Couldn't reach \(error.failingURL?.host ?? "the server")."
            case .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate:
                return "Couldn't make a secure connection to the server."
            default: return "Network error: \(error.localizedDescription)"
            }
        case .invalidURL:
            return "That server address isn't a valid URL."
        case .unexpectedResponse:
            return "The server sent something FnSpeak didn't understand. Is this a FnSpeak server?"
        case .planRequired(let message), .purchasesPaused(let message), .rejected(_, let message):
            return message.prefix(1).uppercased() + message.dropFirst()
        }
    }

    static func from(status: Int, data: Data) -> ServerError {
        struct Envelope: Decodable {
            struct Body: Decodable {
                let code: String?
                let message: String?
            }
            let error: Body
        }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let body = (try? decoder.decode(Envelope.self, from: data))?.error
        if status == 409, body?.code == "purchases_paused" {
            return .purchasesPaused(message: body?.message ?? AccountController.purchasesPaused)
        }
        switch status {
        case 401: return .signedOut
        case 429: return .rateLimited
        case 402 where body?.code == "plan_required":
            return .planRequired(message: body?.message ?? "Your plan doesn't include this.")
        default:
            return .rejected(status: status, message: body?.message ?? "The server answered with HTTP \(status).")
        }
    }
}

// MARK: - Shapes

extension ServerClient {
    struct Status: Decodable { let status: String }

    struct User: Codable, Equatable {
        let id: String
        let email: String
    }

    struct Verified: Decodable {
        let token: String
        let tokenId: String
        let user: User
    }

    struct Team: Codable, Equatable, Identifiable {
        let id: String
        let name: String
        let personal: Bool
        let role: String

        var canManage: Bool { role == "owner" || role == "admin" }
    }

    struct TeamList: Decodable { let teams: [Team] }

    struct Member: Decodable, Identifiable, Equatable {
        let userId: String
        let email: String
        let role: String
        var id: String { userId }
    }

    struct TeamDetail: Decodable, Equatable {
        let id: String
        let name: String
        let personal: Bool
        let role: String
        let members: [Member]
    }

    struct Invite: Decodable, Identifiable, Equatable {
        let id: String
        let email: String
        let role: String
        let expiresAt: Int64
    }

    struct InviteList: Decodable { let invites: [Invite] }

    struct TeamRef: Decodable, Equatable {
        let id: String
        let name: String
    }

    struct InviteInfo: Decodable {
        let team: TeamRef
        let email: String
        let role: String
        let status: String
    }

    struct AcceptedInvite: Decodable {
        let team: TeamRef
        let role: String
        let joined: Bool
    }

    /// What a server with plans tells the app to show. The wording, the
    /// numbers and what's on offer are the server's; the app lays them out.
    struct Plan: Decodable, Equatable {
        struct Action: Decodable, Equatable, Identifiable {
            let id: String
            let title: String
        }
        let summary: String?
        let detail: String?
        /// 0 to 1: how much of this period's allowance is used.
        let progress: Double?
        let actions: [Action]?

        /// Team plans aren't on sale yet (FnSpeak Cloud turns a Teams
        /// checkout away), so the app never offers one, whatever the server
        /// lists. Set to true when they are.
        static let offersTeamPlans = false

        /// A button that buys or starts a team plan.
        static func isTeamPlan(_ action: Action) -> Bool {
            (action.id + " " + action.title).lowercased().contains("team")
        }

        /// The buttons to show: the server's, less any team plan.
        var offeredActions: [Action] {
            (actions ?? []).filter { Self.offersTeamPlans || !Self.isTeamPlan($0) }
        }
    }

    struct SignInProviders: Decodable, Equatable {
        let google: Bool?
    }

    struct Me: Decodable, Equatable {
        struct Account: Decodable, Equatable {
            let id: String
            let email: String
        }
        let user: Account
        let teams: [Team]
        /// "Help improve FnSpeak". Nil from a server that doesn't offer it.
        var shareImprovement: Bool? = nil
    }

    struct GlossaryTerm: Decodable, Identifiable, Equatable {
        let id: String
        let teamId: String
        let term: String
        /// The email of whoever added it, when the server says.
        var addedBy: String?
    }

    /// The answer to a change whose details the app doesn't need.
    struct Renamed: Decodable {}

    struct GlossaryList: Decodable { let terms: [GlossaryTerm] }
    struct AddedTerms: Decodable {}

    struct TeamSnippet: Decodable, Equatable, Identifiable {
        let id: String
        let teamId: String
        let teamName: String
        let trigger: String
        let text: String
        let addedBy: String?
        let canEdit: Bool
        let updatedAt: Int64
    }

    struct TeamSnippetList: Decodable { let snippets: [TeamSnippet] }

    // Sync

    struct RemoteNote: Decodable {
        let id: String
        let userId: String
        let sharedWithTeamId: String?
        let visibility: String
        let createdAt: Int64
        let updatedAt: Int64
        let title: String
        let bodyMd: String
        let source: String
        let meetingId: String?
        let tagsJson: String
        let pinned: Bool
        let deleted: Bool
    }

    struct RemoteSegment: Codable {
        let startedMs: Int64
        let endedMs: Int64
        let speaker: String
        let text: String
    }

    struct RemoteMeeting: Decodable {
        let id: String
        let userId: String
        let sharedWithTeamId: String?
        let visibility: String
        let startedAt: Int64
        let endedAt: Int64?
        let updatedAt: Int64
        let title: String
        let participantsJson: String
        let status: String
        let summaryMd: String
        let actionItemsJson: String
        let deleted: Bool
        let rawTranscriptMd: String?
        let segments: [RemoteSegment]?
    }

    struct Changes: Decodable {
        let notes: [RemoteNote]
        let meetings: [RemoteMeeting]
        let cursor: Int64
        let more: Bool
    }

    struct NoteUpload: Encodable {
        let id: String
        let createdAt: Int64
        let updatedAt: Int64
        let title: String
        let bodyMd: String
        let source: String
        let meetingId: String?
        let tagsJson: [String]
        let pinned: Bool
        let sharedWithTeamId: String?
        let visibility: String
        let deleted: Bool
    }

    struct ActionItemUpload: Codable {
        let owner: String?
        let task: String
        let due: String?
        let done: Bool
    }

    struct MeetingUpload: Encodable {
        let id: String
        let startedAt: Int64
        let endedAt: Int64?
        let updatedAt: Int64
        let title: String
        let participantsJson: [String]
        let status: String
        let summaryMd: String
        let actionItemsJson: [ActionItemUpload]
        let rawTranscriptMd: String
        let sharedWithTeamId: String?
        let visibility: String
        let deleted: Bool
        /// Only sent when the transcript changed; the server keeps what it has otherwise.
        let segments: [RemoteSegment]?
    }

    struct PushBatch: Encodable {
        let notes: [NoteUpload]
        let meetings: [MeetingUpload]
    }

    struct PushResult: Decodable {
        let kind: String
        let id: String
        /// `applied`, `stale`, `forbidden` or `rejected`.
        let status: String
        let error: String?
    }

    struct PushResponse: Decodable { let results: [PushResult] }
}
