// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

enum AppInfo {
    static let repoURL = URL(string: "https://github.com/rdewsnap/FnSpeak")!
    static let helpURL = URL(string: "https://github.com/rdewsnap/FnSpeak#readme")!
    static let releasesURL = URL(string: "https://github.com/rdewsnap/FnSpeak/releases")!

    /// Where anyone gets the app, for a copy that has to be replaced.
    static let downloadURL = URL(string: "https://fnspeak.com/#get")!

    /// From Info.plist; a bare `swift run` binary has none.
    static var version: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "dev"
    }

    static var build: String {
        Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "0"
    }
}
