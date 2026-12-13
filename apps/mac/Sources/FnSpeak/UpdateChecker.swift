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
/// prereleases count.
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
    }

    @Published private(set) var state: State = .idle

    private static let releasesAPI = URL(string: "https://api.github.com/repos/rdewsnap/FnSpeak/releases?per_page=100")!

    func check() {
        guard state != .checking else { return }
        state = .checking
        var request = URLRequest(url: Self.releasesAPI, timeoutInterval: 10)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        URLSession.shared.dataTask(with: request) { data, response, error in
            let result = Self.outcome(data: data, response: response, error: error)
            DispatchQueue.main.async { self.state = result }
        }.resume()
    }

    private static func outcome(data: Data?, response: URLResponse?, error: Error?) -> State {
        if let error { return .failed(error.localizedDescription) }
        guard let http = response as? HTTPURLResponse, http.statusCode == 200, let data,
              let list = releases(from: data)
        else { return .failed("GitHub didn't answer.") }
        return state(for: list, running: AppInfo.version)
    }

    /// Reads GitHub's release list. Entries missing a tag are dropped; nil if
    /// the body isn't a list at all.
    static func releases(from data: Data) -> [Release]? {
        guard let items = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return nil }
        return items.compactMap { item in
            guard let tag = item["tag_name"] as? String else { return nil }
            let page = (item["html_url"] as? String).flatMap(URL.init(string:)) ?? AppInfo.releasesURL
            return Release(tag: tag, page: page,
                           draft: item["draft"] as? Bool ?? false,
                           prerelease: item["prerelease"] as? Bool ?? false)
        }
    }

    /// What to tell the user, given the release list and the running version.
    static func state(for releases: [Release], running current: String) -> State {
        guard let best = newest(in: releases), isNewer(best.version, than: current) else { return .current }
        return .available(version: best.version, page: best.release.page)
    }

    /// The highest published `vX.Y.Z` app release, if any.
    static func newest(in releases: [Release]) -> (release: Release, version: String)? {
        var best: (release: Release, parts: [Int])?
        for release in releases where !release.draft && !release.prerelease {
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
        guard tag.hasPrefix("v") else { return nil }
        let fields = tag.dropFirst().split(separator: ".", omittingEmptySubsequences: false)
        guard fields.count == 3 else { return nil }
        var parts: [Int] = []
        for field in fields {
            guard !field.isEmpty, field.allSatisfy(\.isASCII), field.allSatisfy(\.isNumber), let n = Int(field) else { return nil }
            parts.append(n)
        }
        return parts
    }

    /// Compares dotted versions number by number; a pre-release suffix is ignored.
    static func isNewer(_ candidate: String, than current: String) -> Bool {
        func parts(_ version: String) -> [Int] {
            let core = version.split(separator: "-").first.map(String.init) ?? version
            return core.split(separator: ".").map { Int($0) ?? 0 }
        }
        let a = parts(candidate), b = parts(current)
        for i in 0..<max(a.count, b.count) {
            let x = i < a.count ? a[i] : 0, y = i < b.count ? b[i] : 0
            if x != y { return x > y }
        }
        return false
    }
}
