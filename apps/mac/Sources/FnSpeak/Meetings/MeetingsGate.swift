// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Whether meetings are on for this Mac, and what that switches on.
///
/// Meetings are opt in: "I'll record meetings with FnSpeak" in onboarding,
/// or the Meetings section in Settings later. With them off nothing about
/// meetings shows or runs: no pill Meeting button or agenda, no prompts or
/// notifications, no calendar reads for them, no meeting menu items, no
/// Meetings page, and no meeting or speaker models downloaded. Every place
/// that offers a meeting asks this, so the answer is the same everywhere.
struct MeetingsGate: Equatable {
    /// `Preferences.meetingsEnabled`.
    var enabled: Bool
    /// The speech model is on this Mac. Meetings are only transcribed here.
    var hasLocalSpeech: Bool
    /// "Suggest recording when a call starts".
    var autoDetect = true

    /// The pill's Meeting button, and the agenda that opens from it.
    var showsMeetingButton: Bool { enabled }
    /// The minute-by-minute calendar read behind the prompts, the agenda,
    /// the menu's next meeting and Home's "up next".
    var readsCalendar: Bool { enabled }
    /// The call detector, which also posts the "In a meeting?" notification.
    var detectsCalls: Bool { enabled && autoDetect && hasLocalSpeech }
    /// Prompts, Record buttons and "Join and Record": only where a meeting
    /// can actually be transcribed.
    var offersRecording: Bool { enabled && hasLocalSpeech }
    /// "Start meeting…" and "Meetings…" in the menu bar menu.
    var showsMenuItems: Bool { enabled }
    /// The Meetings page in the main window's sidebar, and Home's meeting card and button.
    var showsMeetingsPage: Bool { enabled }

    /// What a start asked for directly (a Shortcut, a fnspeak:// link, a
    /// notification left over from before) does.
    enum Start: Equatable {
        /// Meetings are off: say so, start nothing, download nothing.
        case off
        /// On, but the speech model isn't here: offer the install.
        case needsModels
        case go
    }

    var start: Start {
        guard enabled else { return .off }
        return hasLocalSpeech ? .go : .needsModels
    }

    /// The next meeting at the top of the menu bar menu.
    enum UpcomingInMenu: Equatable {
        case hidden, joinOnly, joinAndRecord
    }

    var upcomingInMenu: UpcomingInMenu {
        guard enabled else { return .hidden }
        return hasLocalSpeech ? .joinAndRecord : .joinOnly
    }

    /// What turning meetings on has to download: the speech model (meetings
    /// are transcribed on this Mac, whatever dictation uses), the speaker
    /// model, and on Local a summary model if the cleanup model there can't
    /// write summaries. Cloud writes summaries itself.
    static func modelsToTurnOn(usesCloud: Bool, mode: String, isPresent: (ModelDownloader.Item) -> Bool,
                               lacksSummaryModel: Bool) -> [ModelDownloader.Item] {
        var items: [ModelDownloader.Item] = [.whisper, .speakers]
        if !usesCloud, mode == "local", lacksSummaryModel { items.append(.general) }
        return items.filter { !isPresent($0) }
    }

    /// The setting's first value: what was saved, if anything was. Otherwise
    /// on for a Mac that already finished onboarding (it had meetings before
    /// they were opt in) and off for a new install, which chooses in onboarding.
    static func initialEnabled(stored: Bool?, onboarded: Bool) -> Bool {
        stored ?? onboarded
    }
}

extension Preferences {
    /// Loads `meetingsEnabled` and saves the answer, so a new install stays
    /// off once onboarding finishes rather than reading as an existing one.
    static func loadMeetingsEnabled(_ defaults: UserDefaults, onboarded: Bool) -> Bool {
        let stored = defaults.object(forKey: "meetingsEnabled") as? Bool
        let value = MeetingsGate.initialEnabled(stored: stored, onboarded: onboarded)
        if stored == nil { defaults.set(value, forKey: "meetingsEnabled") }
        return value
    }
}
