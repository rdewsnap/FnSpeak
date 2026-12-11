// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import Foundation

/// The decisions capture makes, kept apart from AppKit so they can be tested.
enum CaptureRules {
    /// Why a dictation isn't captured.
    enum Skip: String, Equatable {
        case paused
        case passwordField
        /// Said while an app held secure input, or into a password field
        /// FnSpeak spotted (`Context.secure`).
        case secureInput
        case excludedFromDictation
        case excludedFromCapture
    }

    /// Whether to capture a dictation into `appId`, given what has focus.
    /// Nil means capture it.
    static func skip(appId: String, focusedRole: String?, focusedSubrole: String?, paused: Bool,
                     excludedFromDictation: [String], excludedFromCapture: [String], privateInput: Bool = false) -> Skip? {
        // The password checks come first: they hold whatever else is set.
        if privateInput { return .secureInput }
        if focusedRole == "AXSecureTextField" || focusedSubrole == "AXSecureTextField" { return .passwordField }
        if excludedFromDictation.contains(appId) { return .excludedFromDictation }
        if excludedFromCapture.contains(appId) { return .excludedFromCapture }
        if paused { return .paused }
        return nil
    }

    /// The exclude list a new developer build starts with: password managers
    /// and Keychain Access. Terminals and coding agents are captured. Not
    /// settled; changed in Settings → Privacy → Developer capture.
    static let defaultExcludedApps = [
        "com.1password.1password",
        "com.agilebits.onepassword7",
        "com.bitwarden.desktop",
        "com.dashlane.dashlanephonefinal",
        "com.lastpass.LastPass",
        "com.apple.keychainaccess",
        "com.apple.Passwords",
    ]

    /// The text before the caret, as a class.
    static func before(_ text: String?) -> String {
        guard let text else { return "unknown" }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let last = trimmed.last else { return "empty" }
        return ".!?:;…".contains(last) || text.last?.isNewline == true ? "ends_sentence" : "mid_sentence"
    }

    /// What became of the cleanup model's work, from the dictation's fields.
    static func cleanupOutcome(mode: String, cleaner: String?, skipped: Bool, fallbackReason: String?) -> (outcome: String, reason: String?) {
        if skipped { return ("skipped", nil) }
        guard let reason = fallbackReason, !reason.isEmpty else {
            if cleaner != nil { return ("used", nil) }
            return (mode == "local" || mode == "cloud" ? "no_model" : "not_used", nil)
        }
        let lower = reason.lowercased()
        let rejectedPrefix = "cleanup output rejected: "
        if lower.hasPrefix(rejectedPrefix) { return ("rejected", String(reason.dropFirst(rejectedPrefix.count))) }
        if lower.contains("snippet trigger") || lower.contains("rejected") { return ("rejected", reason) }
        if lower.contains("timed out") || lower.contains("timeout") { return ("timeout", reason) }
        if lower.contains("no cleanup model") { return ("no_model", reason) }
        return ("failed", reason)
    }

    /// One look at the field: what the dictation (`inserted`, as typed)
    /// became, from the changed region before and after (`EditWatcher`'s
    /// view: the text between the unchanged text in front and behind).
    ///
    /// Only an `edited` look keeps the text as it is now: for the others it
    /// would be the user's own writing, or nothing.
    static func edit(inserted: String, before: String, after: String, secondsAfter: TimeInterval, at date: Date) -> CaptureRecord.Edit {
        let core = inserted.trimmingCharacters(in: .whitespacesAndNewlines)
        func make(_ state: String, corrected: String, after kept: String = "", spill: Bool = false) -> CaptureRecord.Edit {
            CaptureRecord.Edit(state: state, before: before, after: kept,
                               corrected: corrected.trimmingCharacters(in: .whitespacesAndNewlines),
                               spill: spill, secondsAfter: (secondsAfter * 10).rounded() / 10, seenAt: date)
        }
        if before == after { return make("unchanged", corrected: core) }
        if after.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return make("gone", corrected: "") }
        // More typed straight after the dictation: new writing, not a fix.
        if after.hasPrefix(before) { return make("continued", corrected: core) }

        var corrected = after
        var spill = before != core
        if spill, let range = before.range(of: core) {
            // The change reached past the dictation. Keep only its part if
            // the text around it is still there as it was.
            let lead = String(before[..<range.lowerBound])
            let tail = String(before[range.upperBound...])
            if after.hasPrefix(lead), after.hasSuffix(tail), after.count >= lead.count + tail.count {
                corrected = String(after.dropFirst(lead.count).dropLast(tail.count))
                spill = false
            }
        }
        // Something else in its place (sent, then a new message typed): not a fix.
        let kept = sharedWords(core, corrected)
        let said = max(words(core).count, 1)
        if Double(kept) / Double(said) < 0.5 { return make("replaced", corrected: "") }
        // Much longer than what was said: a fix with new writing after it,
        // which can't be told apart. Kept, but not for training.
        if words(corrected).count > said * 3 / 2 + 3 { spill = true }
        return make("edited", corrected: corrected, after: after, spill: spill)
    }

    /// The watch ended with no fix seen. `gone`: the dictation left the
    /// field as typed (sent or deleted); otherwise it was still there, or the
    /// field closed, when the watch ended.
    static func noEdit(inserted: String, gone: Bool, at date: Date) -> CaptureRecord.Edit {
        let core = inserted.trimmingCharacters(in: .whitespacesAndNewlines)
        return CaptureRecord.Edit(state: gone ? "gone" : "no_fix", before: core, after: "", corrected: core,
                                  spill: false, secondsAfter: nil, seenAt: date)
    }

    private static func words(_ text: String) -> [String] {
        text.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
    }

    /// How many of `a`'s words are still in `b`, counting repeats.
    private static func sharedWords(_ a: String, _ b: String) -> Int {
        var pool = Dictionary(words(b).map { ($0, 1) }, uniquingKeysWith: +)
        var shared = 0
        for word in words(a) where (pool[word] ?? 0) > 0 {
            pool[word, default: 0] -= 1
            shared += 1
        }
        return shared
    }

    /// Day folders outside the last `days` days, today included, by name
    /// (YYYY-MM-DD). Zero keeps everything.
    static func expiredDays(_ names: [String], keepDays days: Int, now: Date, calendar: Calendar = gregorian) -> [String] {
        guard days > 0, let cutoff = calendar.date(byAdding: .day, value: -(days - 1), to: calendar.startOfDay(for: now)) else { return [] }
        let limit = dayName(cutoff, calendar: calendar)
        return names.filter { isDayName($0) && $0 < limit }
    }

    static func dayName(_ date: Date, calendar: Calendar = gregorian) -> String {
        let c = calendar.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0)
    }

    /// Folder names and ids are Gregorian dates whatever the system calendar.
    static let gregorian: Calendar = {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = .current
        return c
    }()

    static func isDayName(_ name: String) -> Bool {
        name.range(of: #"^\d{4}-\d{2}-\d{2}$"#, options: .regularExpression) != nil
    }

    /// A record id: the time plus a few random characters, safe as a file name.
    static func newId(at date: Date, calendar: Calendar = gregorian) -> String {
        let c = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: date)
        let stamp = String(format: "%04d%02d%02d-%02d%02d%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0, c.hour ?? 0, c.minute ?? 0, c.second ?? 0)
        let suffix = String(UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(6)).lowercased()
        return "\(stamp)-\(suffix)"
    }
}
#endif
