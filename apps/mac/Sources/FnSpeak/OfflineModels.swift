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

    /// What a "Download the models" button outside Home fetches: on
    /// FnSpeak Cloud the offline backup; on Local what the setup needs, the
    /// same as Home offers.
    static func forThisSetup(usesCloud: Bool, mode: String, stored: String,
                             isPresent: (ModelDownloader.Item) -> Bool) -> [ModelDownloader.Item] {
        usesCloud ? toInstall(isPresent: isPresent)
                  : setupNeeds(usesCloud: false, mode: mode, stored: stored, isPresent: isPresent)
    }

    /// The reason a meeting gives; the engine's own word for it.
    static let meetingCode = "meeting"
    /// No speech model here and FnSpeak Cloud isn't set up.
    static let noCloudCode = "no_cloud"
    /// No speech model here, and FnSpeak Cloud isn't the chosen setup.
    static let noModelCode = "no_model"

    /// The engine couldn't load the Whisper file on disk.
    static let brokenModelCode = "broken_model"

    /// A dictation made on this Mac is being tried again, which only this
    /// Mac may do, and there's no speech model here now.
    static let keptHereCode = "kept_here"
    /// A password-field dictation with no speech model here: it never goes
    /// to FnSpeak Cloud. From the core.
    static let secureFieldCode = "secure_field"

    /// What the core's engine should load. Whisper when it's here. Someone
    /// who had Parakeet chosen keeps it until Whisper is here and loads, so
    /// they never lose dictation (or Cloud's offline fallback) on the way.
    /// Otherwise no speech model at all: FnSpeak Cloud does the speech
    /// itself, and on Local the engine still starts, so notes, history and
    /// settings work while dictation is refused until the models are here
    /// (`blocked`).
    static func speech(whisper: URL?, parakeet: URL? = nil, stored: String = "whisper", usesCloud: Bool) -> SpeechEngine {
        if let whisper { return .whisper(modelPath: whisper.path) }
        if stored == "parakeet", let parakeet { return .parakeet(modelDir: parakeet.path) }
        return .cloudOnly
    }

    /// The menu's status line once the engine is up. `blocked` is the
    /// `blocked` reason, if any: then it says what would let it dictate.
    static func menuStatus(blocked: String?, toggle: Bool, key: String) -> String {
        switch blocked {
        case nil: return toggle ? "Ready — press \(key) to dictate" : "Ready — hold \(key) to dictate"
        case noModelCode?: return "Download the models to dictate"
        default: return "Sign in, or download the models, to dictate"
        }
    }

    /// Whether the engine will load a speech model from disk.
    static func speechOnDisk(whisper: URL?, parakeet: URL?, stored: String) -> Bool {
        if case .cloudOnly = speech(whisper: whisper, parakeet: parakeet, stored: stored, usesCloud: false) { return false }
        return true
    }

    /// The speech engine setting to keep once `loaded` is running. Parakeet
    /// isn't offered any more: it's only changed to Whisper once Whisper has
    /// actually loaded, so a failed or missing download leaves it as it was
    /// and the next launch tries again.
    static func storedEngine(after loaded: SpeechEngine, stored: String) -> String {
        if case .whisper = loaded { return "whisper" }
        return stored
    }

    /// What the user's chosen setup still needs from this Mac, for Home and
    /// Settings. Local: Whisper, and the cleanup model only when cleanup
    /// runs on it. Cloud: nothing while there's a speech model here
    /// (Whisper, or Parakeet until Whisper replaces it); with none, the
    /// offline backup, offered and never started on its own. Someone moving
    /// off Parakeet is only offered Whisper, unless their setup needs more.
    static func setupNeeds(usesCloud: Bool, mode: String, stored: String,
                           isPresent: (ModelDownloader.Item) -> Bool) -> [ModelDownloader.Item] {
        let onParakeet = stored == "parakeet" && isPresent(.parakeet)
        var items: [ModelDownloader.Item]
        if usesCloud {
            items = onParakeet ? [.whisper] : (isPresent(.whisper) ? [] : backup)
        } else {
            items = [.whisper]
            if mode == "local" { items.append(.cleanup) }
        }
        return items.filter { !isPresent($0) }
    }

    /// The rows an install box shows as `needed` changes: rows already shown
    /// stay while they're installed (ticked) or still needed, and new ones
    /// are added. A row that's no longer wanted and isn't installed goes.
    static func rows(shown: [ModelDownloader.Item], needed: [ModelDownloader.Item],
                     isPresent: (ModelDownloader.Item) -> Bool) -> [ModelDownloader.Item] {
        let kept = shown.filter { isPresent($0) || needed.contains($0) }
        return kept + needed.filter { !kept.contains($0) }
    }

    /// Checked at key down, so nothing is recorded that can't be dictated:
    /// the reason not to start, or nil to go ahead. Whether FnSpeak Cloud
    /// works is only known once it's tried, so a signed-in Mac always goes ahead.
    static func blocked(hasLocalSpeech: Bool, cloudSignedIn: Bool, usesCloud: Bool = true) -> String? {
        if hasLocalSpeech || cloudSignedIn { return nil }
        return usesCloud ? noCloudCode : noModelCode
    }

    /// Can't dictate at all until the models are downloaded: no speech
    /// model here and FnSpeak Cloud isn't chosen. For status lines.
    static func needsModels(hasLocalSpeech: Bool, usesCloud: Bool) -> Bool {
        !hasLocalSpeech && !usesCloud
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
        case noModelCode:
            return "Download the models to dictate on this Mac."
        case meetingCode:
            return "Meetings need the models on this Mac."
        case secureFieldCode:
            return "Password fields are only dictated on this Mac. Download the models to dictate there."
        case keptHereCode:
            return "That one stays on this Mac. Download the models to try it again."
        case brokenModelCode:
            return "The speech model on this Mac didn't load. Download it again to dictate offline."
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

    /// Said on the models step when the hardware check thinks this Mac is
    /// small. There are no smaller versions of either model to offer (one
    /// Whisper file, one cleanup file), so the standard ones are installed.
    static func sizeNote(recommended: Mode, installing: [ModelDownloader.Item]) -> String? {
        guard recommended != .local, installing.contains(.cleanup) else { return nil }
        return "These are FnSpeak's smallest models. Cleanup on this Mac may be slow."
    }
}
