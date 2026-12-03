// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Where dictation runs, as the three cards on Speech and cleanup show it.
/// It is drawn from two stored settings, `runsOn` and `mode`, and picking a
/// card writes them the way the old controls did: the runs-on picker for
/// This Mac and FnSpeak Cloud, Advanced's own-model switch for the third.
enum RunsOnChoice: String, CaseIterable, Identifiable {
    /// Speech and cleanup on this Mac.
    case mac
    /// FnSpeak Cloud, or the user's own FnSpeak server when signed in to one.
    case cloud
    /// Speech on this Mac, cleanup by the user's own API key or model server.
    case ownModel

    var id: String { rawValue }

    static func current(runsOn: String, mode: String) -> RunsOnChoice {
        if runsOn == "cloud" { return .cloud }
        return mode == "ownModel" ? .ownModel : .mac
    }

    /// The `runsOn` and `mode` to store for this choice. Leaving your own
    /// model for this Mac turns the local model on, as Advanced's switch did;
    /// FnSpeak Cloud leaves `mode` alone, since it's what a dictation the
    /// cloud can't take falls back to.
    func settings(currentMode mode: String) -> (runsOn: String, mode: String) {
        switch self {
        case .mac: return ("mac", mode == "ownModel" ? "local" : mode)
        case .cloud: return ("cloud", mode)
        case .ownModel: return ("mac", "ownModel")
        }
    }

    var title: String {
        switch self {
        case .mac: return "On this Mac"
        case .cloud: return "FnSpeak Cloud"
        case .ownModel: return "Your own model"
        }
    }

    var symbol: String {
        switch self {
        case .mac: return "laptopcomputer"
        case .cloud: return "cloud"
        case .ownModel: return "key"
        }
    }

    var detail: String {
        switch self {
        case .mac: return "Private and offline. Your audio never leaves this Mac."
        case .cloud: return "Fast on any Mac. Needs an account and a connection."
        case .ownModel: return "Speech here; your API key or model server tidies the text."
        }
    }
}

/// How the transcript is tidied on this Mac, as cards. "Filter only" is no
/// longer offered: someone who has it sees Local model picked, with a button
/// to turn the model on (see `CleanupTab.shownMode`).
enum CleanupChoice: String, CaseIterable, Identifiable {
    case local, raw

    var id: String { rawValue }

    var title: String {
        switch self {
        case .local: return "Tidy it up"
        case .raw: return "Exactly as heard"
        }
    }

    var detail: String {
        switch self {
        case .local: return "A small model on this Mac drops ums, repeats and self-corrections."
        case .raw: return "What the speech engine heard, with no cleanup at all."
        }
    }
}

/// How a press of the hotkey works, as cards. Stored in `triggerStyle`.
enum TriggerChoice: String, CaseIterable, Identifiable {
    case hold, toggle, both

    var id: String { rawValue }

    var title: String {
        switch self {
        case .hold: return "Hold to talk"
        case .toggle: return "Press to start and stop"
        case .both: return "Both"
        }
    }

    var symbol: String {
        switch self {
        case .hold: return "hand.point.down"
        case .toggle: return "playpause"
        case .both: return "square.on.square"
        }
    }

    func detail(key: String) -> String {
        switch self {
        case .hold: return "Hold \(key) while you talk and let go to finish."
        case .toggle: return "Press \(key) to start, and again to finish."
        case .both: return "Hold \(key) to talk, or double-tap it for hands-free."
        }
    }
}

/// Where the pill sits, as cards. Stored in `overlayPosition`.
enum PillPositionChoice: String, CaseIterable, Identifiable {
    case bottom, top, left, right, cursor, hidden

    var id: String { rawValue }

    var title: String {
        switch self {
        case .bottom: return "Bottom center"
        case .top: return "Top center"
        case .left: return "Left side"
        case .right: return "Right side"
        case .cursor: return "Near the pointer"
        case .hidden: return "Hidden"
        }
    }
}

/// A before and after for each writing style's card. Made-up sentences, to
/// show the kind of change, not a promise of exact output.
extension WritingStyle {
    var example: (said: String, typed: String) {
        switch self {
        case .casual: return ("um yeah sounds good see you at five", "yeah sounds good, see you at 5")
        case .professional: return ("so basically we should um move the launch to friday", "We should move the launch to Friday.")
        case .email: return ("hi sam thanks for the notes best alex", "Hi Sam, ↵ Thanks for the notes. ↵ Best, Alex")
        case .code: return ("get user by id camel case", "getUserById")
        case .notes: return ("buy milk and call the bank", "- Buy milk ↵ - Call the bank")
        }
    }
}

extension AppCategory {
    /// A short name for the kind-of-app tabs on the Style page.
    var shortLabel: String {
        switch self {
        case .chat: return "Chat"
        case .documents: return "Documents"
        case .email: return "Email"
        case .code: return "Code"
        case .notes: return "Notes"
        }
    }
}
