// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

enum AppInfo {
    static let repoURL = URL(string: "https://github.com/rdewsnap/FnSpeak")!
    static let helpURL = URL(string: "https://github.com/rdewsnap/FnSpeak#readme")!
    static let releasesURL = URL(string: "https://github.com/rdewsnap/FnSpeak/releases")!

    /// Where anyone gets the app, for a copy that has to be replaced.
    static let downloadURL = URL(string: "https://fnspeak.com/#get")!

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
