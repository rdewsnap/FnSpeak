// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Which build this is: the customer build everyone gets, the developer
/// build, which also captures dictations on the developer's own Mac, or a
/// tester's build, which is the customer app plus capture and Report a
/// Problem (docs/build-flavors.md). Set at compile time by scripts/build-mac.sh
/// (`FNSPEAK_BUILD=developer` or `tester`); there is no setting that turns a
/// customer build into either.
enum BuildFlavor {
    #if FNSPEAK_TESTER
    static let isDeveloper = false
    static let isTester = true
    static let name = "tester"
    #elseif FNSPEAK_CAPTURE
    static let isDeveloper = true
    static let isTester = false
    static let name = "developer"
    #else
    static let isDeveloper = false
    static let isTester = false
    static let name = "customer"
    #endif

    /// The commit it was built from, written to Info.plist by build-mac.sh.
    static var commit: String {
        Bundle.main.infoDictionary?["FnSpeakCommit"] as? String ?? "unknown"
    }
}
