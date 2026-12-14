// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Asks GitHub for the list of releases and offers the newest app release.
/// Only ever runs when the user clicks the button; FnSpeak makes no network
/// requests by itself.
///
/// The repo also publishes model weights (`cleanup-r5`) and Windows builds
/// (`windows-v...`), so `releases/latest` can point at something that isn't
/// the Mac app. Only `vX.Y.Z` or `vX.Y.Z-pre` tags (`v1.0.0-beta.1`) that
/// aren't drafts and carry a dmg count. Versions are ordered as SemVer, so
/// `1.0.0-beta.1 < 1.0.0-beta.2 < 1.0.0`. A pre-release (a `-pre` tag, or one
/// GitHub marks as a prerelease) is only offered to someone already running
/// a pre-release, and nothing older than the running version is offered.
final class UpdateChecker: ObservableObject {
    static let shared = UpdateChecker()

    enum State: Equatable {
        case idle
        case checking
        case current
        case available(version: String, page: URL)
        case failed(String)
    }

    struct Release: Equatable {
        let tag: String
        let page: URL
        let draft: Bool
        let prerelease: Bool
        /// Has a `.dmg` asset, so there is something for a Mac to install.
        let hasMacAsset: Bool
    }

    @Published private(set) var state: State = .idle

    private static let releasesAPI = URL(string: "https://api.github.com/repos/rdewsnap/FnSpeak/releases?per_page=100")!

    /// Every failure but GitHub's rate limit says this: no network, a 404
    /// (the repo isn't public yet), a server error, an answer that doesn't
    /// read. The reason goes to the log.
    static let unavailable = "Couldn't check for updates right now. Try again later."
    static let unreadable = unavailable
    static let noAnswer = unavailable

    func check() {
        guard state != .checking else { return }
        state = .checking
        var request = URLRequest(url: Self.releasesAPI, timeoutInterval: 10)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        URLSession.shared.dataTask(with: request) { data, response, error in
            let result: State
            if let error {
                result = Self.outcome(error: error)
            } else if let http = response as? HTTPURLResponse {
                result = Self.outcome(status: http.statusCode,
                                      resetHeader: http.value(forHTTPHeaderField: "X-RateLimit-Reset"),
                                      data: data, running: AppInfo.version, now: Date())
            } else {
                result = .failed(Self.noAnswer)
            }
            DispatchQueue.main.async { self.state = result }
        }.resume()
    }

    /// No answer at all: no network, a timeout, a refused connection.
    static func outcome(error: Error) -> State {
        Log.info("Update check: no answer (\((error as NSError).domain) \((error as NSError).code))")
        return .failed(unavailable)
    }

    /// What one answer from GitHub means. `resetHeader` is GitHub's
    /// `X-RateLimit-Reset`, seconds since 1970.
    static func outcome(status: Int, resetHeader: String?, data: Data?, running: String, now: Date) -> State {
        switch status {
        case 200:
            guard let data, let list = releases(from: data) else { return .failed(unreadable) }
            return state(for: list, running: running)
        case 429:
            return .failed(busy(resetHeader: resetHeader, now: now))
        case 403 where resetHeader != nil:
            return .failed(busy(resetHeader: resetHeader, now: now))
        default:
            Log.info("Update check: HTTP \(status)")
            return .failed(unavailable)
        }
    }

    /// GitHub limits how often one address may ask.
    static func busy(resetHeader: String?, now: Date) -> String {
        guard let seconds = resetHeader.flatMap(TimeInterval.init) else {
            return "GitHub is busy. Try again in a few minutes."
        }
        let minutes = Int((Date(timeIntervalSince1970: seconds).timeIntervalSince(now) / 60).rounded(.up))
        if minutes <= 1 { return "GitHub is busy. Try again in a minute." }
        return "GitHub is busy. Try again in \(minutes) minutes."
    }

    /// Reads GitHub's release list; nil if the body isn't a list of objects.
    /// An entry without a tag is dropped, and one whose draft or prerelease
    /// flag isn't true or false is kept out of the running.
    static func releases(from data: Data) -> [Release]? {
        guard let items = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return nil }
        return items.compactMap { item in
            guard let tag = item["tag_name"] as? String else { return nil }
            let page = (item["html_url"] as? String).flatMap(URL.init(string:)) ?? AppInfo.releasesURL
            let draft = flag(item["draft"]), prerelease = flag(item["prerelease"])
            let assets = item["assets"] as? [[String: Any]] ?? []
            let dmg = assets.contains { ($0["name"] as? String)?.lowercased().hasSuffix(".dmg") == true }
            return Release(tag: tag, page: page, draft: draft ?? true, prerelease: prerelease ?? true, hasMacAsset: dmg)
        }
    }

    /// A JSON boolean, and only that (JSONSerialization also turns 0 and 1
    /// into NSNumbers that cast to Bool).
    private static func flag(_ value: Any?) -> Bool? {
        guard let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { return nil }
        return number.boolValue
    }

    /// What to tell the user, given the release list and the running version.
    static func state(for releases: [Release], running current: String) -> State {
        let onPreRelease = semver(current)?.isPreRelease ?? false
        guard let best = newest(in: releases, includingPreReleases: onPreRelease),
              isNewer(best.version, than: current) else { return .current }
        return .available(version: best.version, page: best.release.page)
    }

    /// The highest published app release with a dmg, if any: `vX.Y.Z` only,
    /// or with `includingPreReleases` `vX.Y.Z-pre` and GitHub prereleases too.
    static func newest(in releases: [Release], includingPreReleases: Bool = false) -> (release: Release, version: String)? {
        var best: (release: Release, version: SemVer)?
        for release in releases where !release.draft && release.hasMacAsset {
            guard let version = appVersion(release.tag) else { continue }
            if !includingPreReleases && (release.prerelease || version.isPreRelease) { continue }
            if best.map({ $0.version < version }) ?? true {
                best = (release, version)
            }
        }
        guard let best else { return nil }
        return (best.release, best.version.description)
    }

    /// `v1.2.3` or `v1.2.3-beta.1`; nil for anything else (`cleanup-r5`,
    /// `windows-v1.0.5`, `1.0.0`, `v1.5`, `v1.0.0+7`).
    static func appVersion(_ tag: String) -> SemVer? {
        guard tag.hasPrefix("v"), !tag.contains("+"),
              let version = semver(String(tag.dropFirst())), version.core.count == 3 else { return nil }
        return version
    }

    /// A version's numbers and pre-release label, ordered the SemVer way:
    /// numbers first, then a pre-release before its release, then the
    /// label field by field (numbers numerically, below words).
    struct SemVer: Comparable, CustomStringConvertible {
        let core: [Int]
        let pre: [String]

        var isPreRelease: Bool { !pre.isEmpty }

        var description: String {
            core.map(String.init).joined(separator: ".") + (pre.isEmpty ? "" : "-" + pre.joined(separator: "."))
        }

        static func < (a: SemVer, b: SemVer) -> Bool {
            for i in 0..<max(a.core.count, b.core.count) {
                let x = i < a.core.count ? a.core[i] : 0, y = i < b.core.count ? b.core[i] : 0
                if x != y { return x < y }
            }
            if a.pre.isEmpty || b.pre.isEmpty { return !a.pre.isEmpty && b.pre.isEmpty }
            for (x, y) in zip(a.pre, b.pre) where x != y {
                // SemVer numeric identifiers are digits only, so "-1" is text.
                let digits = { (s: String) in s.allSatisfy { $0.isASCII && $0.isNumber } ? Int(s) : nil }
                switch (digits(x), digits(y)) {
                case let (m?, n?): return m < n
                case (.some, nil): return true
                case (nil, .some): return false
                case (nil, nil): return x < y
                }
            }
            return a.pre.count < b.pre.count
        }

        static func == (a: SemVer, b: SemVer) -> Bool { !(a < b) && !(b < a) }
    }

    /// `1.0.10`, `v1.0.10`, `1.0.10+11` or `1.0.10-beta.2+7`; nil if the
    /// numbers or the label don't parse.
    static func semver(_ text: String) -> SemVer? {
        var rest = Substring(text)
        if rest.hasPrefix("v") { rest = rest.dropFirst() }
        if let plus = rest.firstIndex(of: "+") { rest = rest[..<plus] }
        var pre: [String] = []
        if let dash = rest.firstIndex(of: "-") {
            let label = rest[rest.index(after: dash)...].split(separator: ".", omittingEmptySubsequences: false)
            guard label.allSatisfy({ !$0.isEmpty && $0.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") } }) else { return nil }
            pre = label.map(String.init)
            rest = rest[..<dash]
        }
        guard let core = numbers(rest) else { return nil }
        return SemVer(core: core, pre: pre)
    }

    /// `1.0.10`, `v1.0.10`, `1.0.10+11` or `1.0.10-beta.1` to [1, 0, 10].
    static func version(_ text: String) -> [Int]? {
        var core = Substring(text)
        if core.hasPrefix("v") { core = core.dropFirst() }
        if let plus = core.firstIndex(of: "+") { core = core[..<plus] }
        if let dash = core.firstIndex(of: "-") { core = core[..<dash] }
        return numbers(core)
    }

    /// Dot-separated runs of ASCII digits, nothing else.
    private static func numbers(_ text: Substring) -> [Int]? {
        let fields = text.split(separator: ".", omittingEmptySubsequences: false)
        var parts: [Int] = []
        for field in fields {
            guard !field.isEmpty, field.allSatisfy({ $0.isASCII && $0.isNumber }), let n = Int(field) else { return nil }
            parts.append(n)
        }
        return parts
    }

    /// SemVer order, ignoring a `v` and a `+build`. A candidate that doesn't
    /// parse is never newer; a running version that doesn't parse ("dev") is
    /// older than any.
    static func isNewer(_ candidate: String, than current: String) -> Bool {
        guard let a = semver(candidate) else { return false }
        guard let b = semver(current) else { return true }
        return b < a
    }
}
