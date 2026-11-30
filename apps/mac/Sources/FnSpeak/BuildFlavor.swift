// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Which of the two builds this is. Every release is built twice: the
/// customer build everyone gets, and the owner's developer build, which also
/// captures his dictations on his Mac (docs/two-builds.md). Set at compile
/// time by scripts/build-mac.sh (`FNSPEAK_BUILD=developer`); there is no
/// setting that turns a customer build into a developer one.
enum BuildFlavor {
    #if FNSPEAK_CAPTURE
    static let isDeveloper = true
    static let name = "developer"
    #else
    static let isDeveloper = false
    static let name = "customer"
    #endif

    /// The commit it was built from, written to Info.plist by build-mac.sh.
    static var commit: String {
        Bundle.main.infoDictionary?["FnSpeakCommit"] as? String ?? "unknown"
    }
}
