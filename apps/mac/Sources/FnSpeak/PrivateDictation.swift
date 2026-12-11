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
    /// On the pill when one can't be typed. Its text is dropped, never
    /// offered to copy.
    static let notTyped = "Couldn't type it into the password field"

    /// `passwordFocus` nil: the app in front didn't say in time. That counts
    /// as a password: better to lose one dictation's history than keep a
    /// password. The one rule, for everything that's kept.
    static func isPrivate(secureInput: Bool, passwordFocus: Bool?) -> Bool {
        secureInput || passwordFocus != false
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
