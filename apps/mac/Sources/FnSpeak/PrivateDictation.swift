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

    enum Privacy: Equatable {
        case none
        /// The app in front didn't say in time whether it's a password field.
        /// Kept nowhere, as if it were; but with no speech model on this Mac
        /// it may still go to FnSpeak Cloud, marked private.
        case unsure
        /// Secure input is on, or the app said it's a password field. Only
        /// ever done on this Mac.
        case known
    }

    /// `passwordFocus` nil: the app in front didn't say in time.
    static func privacy(secureInput: Bool, passwordFocus: Bool?) -> Privacy {
        if secureInput || passwordFocus == true { return .known }
        return passwordFocus == nil ? .unsure : .none
    }

    /// Looked at now. Asks the app in front only when secure input is off.
    static func now() -> Privacy {
        if SecureInput.isOn { return .known }
        return privacy(secureInput: false, passwordFocus: ContextReader.passwordFocus())
    }

    /// What a dictation is once `seen` is found while it runs or at the end.
    /// Known stays known. Unsure becomes ordinary only when the app answers
    /// "not a password" at the end and secure input was never seen, so a
    /// slow app doesn't cost the dictation its history.
    /// `inStartField`: the answer came from the field the dictation began
    /// in; another field's "not a password" says nothing about that one.
    static func combine(_ sofar: Privacy, _ seen: Privacy, atRelease: Bool, sawSecureInput: Bool, inStartField: Bool = true) -> Privacy {
        if sofar == .known || seen == .known || sawSecureInput { return .known }
        if sofar == .unsure, seen == .none { return atRelease && inStartField ? .none : .unsure }
        return sofar == .unsure || seen == .unsure ? .unsure : .none
    }

    /// What `context` says, for the engine.
    static func of(_ context: Context) -> Privacy {
        !context.secure ? .none : context.secureUnsure ? .unsure : .known
    }

    static func engine(_ privacy: Privacy) -> DictationPrivacy {
        switch privacy {
        case .none: return .ordinary
        case .unsure: return .unsure
        case .known: return .known
        }
    }

    /// Mark `context` with what was found. Kept nowhere either way.
    static func apply(_ privacy: Privacy, to context: inout Context) {
        context.secure = privacy != .none
        context.secureUnsure = privacy == .unsure
    }

    /// The text as it goes into the recent dictations, unless it's private.
    static func remember(_ text: String, context: Context, in recents: RecentDictations = .shared) {
        guard !context.secure else { return }
        recents.add(text)
    }
}
