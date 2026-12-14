// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

enum AppInfo {
    // Every website link is a page on `site_base` in Cargo.toml
    // (Generated/BuildSettings.swift), so moving the site is one line there.

    /// A page on the website: `path` starts with a slash.
    static func site(_ path: String) -> URL { URL(string: BuildSettings.siteBase + path)! }

    static let repoURL = site("/source")
    static let helpURL = site("/faq")
    /// This version's release notes.
    static var releasesURL: URL { site("/changelog#" + releaseAnchor(version)) }

    /// Where anyone gets the app, for a copy that has to be replaced.
    static let downloadURL = site("/dl/latest")

    /// The changelog's anchor for a version: `v1.0.0-beta` for any 1.0.0
    /// beta, `v1.0.0` for the release.
    static func releaseAnchor(_ version: String) -> String {
        "v" + display(version).replacingOccurrences(of: " ", with: "-")
    }

    /// The full SemVer version, e.g. `1.0.0-beta.1`: what the update checker
    /// compares and diagnostics report. Set in Cargo.toml and compiled in by
    /// scripts/build-mac.sh (Generated/BuildSettings.swift).
    static let version = BuildSettings.version

    /// What users see, e.g. "1.0.0 beta".
    static let displayVersion = display(version)

    /// `1.0.0-beta.1` to "1.0.0 beta", `1.1.0-rc.2` to "1.1.0 rc"; a
    /// release version is shown as it is.
    static func display(_ version: String) -> String {
        let core = version.split(separator: "+", maxSplits: 1).first.map(String.init) ?? version
        guard let dash = core.firstIndex(of: "-") else { return core }
        let label = core[core.index(after: dash)...].split(separator: ".").first.map(String.init) ?? ""
        let number = String(core[..<dash])
        return label.isEmpty || label.allSatisfy(\.isNumber) ? number : "\(number) \(label)"
    }

    static var build: String {
        Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "0"
    }
}
