// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// A dictation said into a password field, or while an app holds secure
/// input (as browsers do in a password box), is typed and then forgotten:
/// no history, no recents, no capture, no learning from it, nothing about it
/// in the log but one line. Decided when the key goes down, in
/// `Context.secure`, and looked at again when it comes up.
enum PrivateDictation {
    /// The one line the log gets about such a dictation.
    static let logLine = "Dictation in a secure field, not kept"

    /// `passwordFocus` nil: the app in front didn't say in time. Only a
    /// field known to be a password counts here; secure input catches the
    /// browsers that don't say.
    static func isPrivate(secureInput: Bool, passwordFocus: Bool?) -> Bool {
        secureInput || passwordFocus == true
    }

    /// Looked at now. Asks the app in front only when secure input is off.
    static func now() -> Bool {
        if SecureInput.isOn { return true }
        return isPrivate(secureInput: false, passwordFocus: ContextReader.passwordFocus())
    }

    /// The text as it goes into the recent dictations, unless it's private.
    static func remember(_ text: String, context: Context, in recents: RecentDictations = .shared) {
        guard !context.secure else { return }
        recents.add(text)
    }
}
