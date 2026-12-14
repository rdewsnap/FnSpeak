// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The "Automatic lists" setting: a spoken list ("Grocery list, apples,
/// oranges, chicken") is typed as a heading and one item per line. On by
/// default; shown with the style settings.
enum AutomaticLists {
    static let key = "automaticLists"

    static func isEnabled(in defaults: UserDefaults = AppDefaults.shared) -> Bool {
        defaults.object(forKey: key) as? Bool ?? true
    }

    /// Tell the core. It's one flag, so this runs before every dictation and
    /// the setting holds from launch without a hook of its own.
    static func push() {
        setAutomaticLists(enabled: isEnabled())
    }
}
