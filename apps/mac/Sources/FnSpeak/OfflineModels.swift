// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The models that let FnSpeak dictate with no connection, always installed
/// together, and what the app says when a Mac without them can't dictate.
/// See docs/cloud-only.md.
enum OfflineModels {
    /// Speech and cleanup: one install, never one without the other.
    static let backup: [ModelDownloader.Item] = [.whisper, .cleanup]

    /// What one install fetches after `code` (a `NeedsSpeechModel` reason)
    /// stopped something: the backup, plus the speaker model for a meeting.
    static func toInstall(after code: String? = nil, isPresent: (ModelDownloader.Item) -> Bool) -> [ModelDownloader.Item] {
        var items = backup
        if code == meetingCode { items.append(.speakers) }
        return items.filter { !isPresent($0) }
    }

    /// The reason a meeting gives; the engine's own word for it.
    static let meetingCode = "meeting"
    /// No speech model here and FnSpeak Cloud isn't set up.
    static let noCloudCode = "no_cloud"

    /// What the core's engine should load: Whisper when it's here, otherwise
    /// nothing at all for FnSpeak Cloud, which does the speech itself. Local
    /// without Whisper can't work, so that's an error, as it always was.
    static func speech(whisper: URL?, usesCloud: Bool) throws -> SpeechEngine {
        if let whisper { return .whisper(modelPath: whisper.path) }
        if usesCloud { return .cloudOnly }
        throw EngineController.SetupError.missingModel("Whisper")
    }

    /// Checked at key down, so nothing is recorded that can't be dictated:
    /// the reason not to start, or nil to go ahead. Whether FnSpeak Cloud
    /// works is only known once it's tried, so a signed-in Mac always goes ahead.
    static func blocked(hasLocalSpeech: Bool, cloudSignedIn: Bool) -> String? {
        hasLocalSpeech || cloudSignedIn ? nil : noCloudCode
    }

    /// One or two short lines for the pill. Never names a host or an
    /// endpoint; the code itself goes to the log.
    static func message(for code: String) -> String {
        switch code {
        case "offline":
            return "You're offline. Download the models to dictate offline."
        case "not_on_plan":
            return "Your plan doesn't include FnSpeak Cloud. Download the models to dictate here."
        case "signed_out", "sign_in_expired", noCloudCode:
            return "Sign in under Account, or download the models to dictate here."
        case meetingCode:
            return "Meetings need the models on this Mac."
        default:
            // timeout, no_host, host_error, bad_answer, pass_refused.
            return "FnSpeak Cloud didn't answer. Download the models to dictate offline."
        }
    }

    /// Reasons about the account rather than the moment, worth keeping on
    /// Home and in the menu until a dictation goes through.
    static func lasts(_ code: String) -> Bool {
        lastingCodes.contains(code)
    }

    private static let lastingCodes = ["not_on_plan", "sign_in_expired", "signed_out", "no_host"]

    /// What `lasts` puts on Home, so a dictation that goes through can clear it.
    static var lastingMessages: Set<String> { Set(lastingCodes.map(message(for:))) }

    /// Parakeet is no longer a speech model anyone can pick. A stored
    /// `parakeet` becomes `whisper`, and the backup is installed if Whisper
    /// isn't here. Nil when there's nothing to move.
    static func moveOffParakeet(stored: String, isPresent: (ModelDownloader.Item) -> Bool) -> (engine: String, install: [ModelDownloader.Item])? {
        guard stored == "parakeet" else { return nil }
        return ("whisper", isPresent(.whisper) ? [] : toInstall(isPresent: isPresent))
    }

    /// Said on the models step when the hardware check thinks this Mac is
    /// small. There are no smaller versions of either model to offer (one
    /// Whisper file, one cleanup file), so the standard ones are installed.
    static func sizeNote(recommended: Mode, installing: [ModelDownloader.Item]) -> String? {
        guard recommended != .local, installing.contains(.cleanup) else { return nil }
        return "These are FnSpeak's smallest models. On this Mac, cleanup without a connection may be slow."
    }
}
