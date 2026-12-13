// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Asks GitHub for the list of releases and offers the newest app release.
/// Only ever runs when the user clicks the button; FnSpeak makes no network
/// requests by itself.
///
/// The repo also publishes model weights (`cleanup-r5`) and Windows builds
/// (`windows-v...`), so `releases/latest` can point at something that isn't
/// the Mac app. Only plain `vX.Y.Z` tags that are neither drafts nor
/// prereleases and carry a dmg count.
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

    static let unreadable = "Couldn't read GitHub's answer. Try again later."
    static let noAnswer = "GitHub didn't answer."

    func check() {
        guard state != .checking else { return }
        state = .checking
        var request = URLRequest(url: Self.releasesAPI, timeoutInterval: 10)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        URLSession.shared.dataTask(with: request) { data, response, error in
            let result: State
            if let error {
                result = .failed(error.localizedDescription)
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

    /// What one answer from GitHub means. `resetHeader` is GitHub's
    /// `X-RateLimit-Reset`, seconds since 1970.
    static func outcome(status: Int, resetHeader: String?, data: Data?, running: String, now: Date) -> State {
        switch status {
        case 200:
            guard let data, let list = releases(from: data) else { return .failed(unreadable) }
            return state(for: list, running: running)
        case 403, 429:
            return .failed(busy(resetHeader: resetHeader, now: now))
        default:
            return .failed(noAnswer)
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
        guard let best = newest(in: releases), isNewer(best.version, than: current) else { return .current }
        return .available(version: best.version, page: best.release.page)
    }

    /// The highest published `vX.Y.Z` app release with a dmg, if any.
    static func newest(in releases: [Release]) -> (release: Release, version: String)? {
        var best: (release: Release, parts: [Int])?
        for release in releases where !release.draft && !release.prerelease && release.hasMacAsset {
            guard let parts = appVersion(release.tag) else { continue }
            if best.map({ $0.parts.lexicographicallyPrecedes(parts) }) ?? true {
                best = (release, parts)
            }
        }
        guard let best else { return nil }
        return (best.release, best.parts.map(String.init).joined(separator: "."))
    }

    /// `v1.2.3` to [1, 2, 3]; nil for anything else (`cleanup-r5`,
    /// `windows-v1.0.5`, `v1.0.0-beta.1`, `1.0.0`).
    static func appVersion(_ tag: String) -> [Int]? {
        guard tag.hasPrefix("v"), let parts = numbers(tag.dropFirst()), parts.count == 3 else { return nil }
        return parts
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

    /// Compares versions number by number, ignoring a `v`, a `+build` and a
    /// pre-release suffix. A candidate that doesn't parse is never newer; a
    /// running version that doesn't parse ("dev") is older than any.
    static func isNewer(_ candidate: String, than current: String) -> Bool {
        guard let a = version(candidate) else { return false }
        guard let b = version(current) else { return true }
        for i in 0..<max(a.count, b.count) {
            let x = i < a.count ? a[i] : 0, y = i < b.count ? b[i] : 0
            if x != y { return x > y }
        }
        return false
    }
}
