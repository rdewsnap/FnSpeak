// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import Foundation
import Security

/// User settings. Everything except API keys lives in UserDefaults; keys go
/// in the Keychain.
final class Preferences: ObservableObject {
    static let shared = Preferences()
    private let defaults = AppDefaults.shared

    enum CloudProviderChoice: String, CaseIterable, Identifiable {
        case anthropic, groq, custom, fnspeak
        var id: String { rawValue }
        var label: String {
            switch self {
            case .anthropic: return "Anthropic (Claude)"
            case .groq: return "Groq"
            case .custom: return "Other OpenAI-compatible"
            case .fnspeak:
                // One choice covers both; say which is in use. The server is
                // picked on the Account tab, when signing in.
                let prefs = Preferences.shared
                if ServerClient.normalize(prefs.serverURL) == ServerClient.normalize(ServerClient.cloudURL) { return "FnSpeak Cloud" }
                let host = ServerClient.normalize(prefs.serverURL)?.host ?? prefs.serverURL
                return "Your server (\(host))"
            }
        }
    }

    @Published var onboarded: Bool { didSet { defaults.set(onboarded, forKey: "onboarded") } }
    /// Where dictation runs: `mac` (speech and cleanup on this Mac) or
    /// `cloud` (both on FnSpeak Cloud, the only setting that sends audio).
    /// There is no setting with only cleanup on FnSpeak Cloud.
    @Published var runsOn: String { didSet { defaults.set(runsOn, forKey: "runsOn") } }
    /// Cleanup on this Mac: `local`, `filterOnly`, `raw`, or `ownModel` (the
    /// user's own API key or endpoint, set up under Advanced). Ignored while
    /// `runsOn` is `cloud`, except that a dictation the cloud can't take is
    /// done here with the filter.
    @Published var mode: String { didSet { defaults.set(mode, forKey: "mode") } }
    /// `whisper` or `parakeet`.
    @Published var speechEngine: String { didSet { defaults.set(speechEngine, forKey: "speechEngine") } }
    @Published var cloudProvider: CloudProviderChoice { didSet { defaults.set(cloudProvider.rawValue, forKey: "cloudProvider") } }
    @Published var cloudModel: String { didSet { defaults.set(cloudModel, forKey: "cloudModel") } }
    @Published var cloudLightModel: String { didSet { defaults.set(cloudLightModel, forKey: "cloudLightModel") } }
    @Published var customBaseURL: String { didSet { defaults.set(customBaseURL, forKey: "customBaseURL") } }
    @Published var projectsFolder: String { didSet { defaults.set(projectsFolder, forKey: "projectsFolder") } }
    @Published var indexContacts: Bool { didSet { defaults.set(indexContacts, forKey: "indexContacts") } }
    @Published var indexCalendar: Bool { didSet { defaults.set(indexCalendar, forKey: "indexCalendar") } }
    @Published var historyDays: Int { didSet { defaults.set(historyDays, forKey: "historyDays") } }
    /// Watch for the user fixing dictated words and learn the spelling.
    @Published var learnFromCorrections: Bool { didSet { defaults.set(learnFromCorrections, forKey: "learnFromCorrections") } }
    /// Bundle id → `ax` or `type`, for apps where pasting doesn't work.
    @Published var insertionOverrides: [String: String] { didSet { defaults.set(insertionOverrides, forKey: "insertionOverrides") } }

    /// `error`, `info` or `debug`.
    @Published var logLevel: String { didSet { defaults.set(logLevel, forKey: "logLevel") } }
    /// Bundle ids where FnSpeak neither listens nor reads context.
    @Published var excludedApps: [String] { didSet { defaults.set(excludedApps, forKey: "excludedApps") } }
    @Published var readFocusedField: Bool { didSet { defaults.set(readFocusedField, forKey: "readFocusedField") } }

    /// App category → `WritingStyle`, where it differs from the default.
    @Published var categoryStyles: [String: String] { didSet { defaults.set(categoryStyles, forKey: "categoryStyles") } }
    /// Bundle id → `WritingStyle`.
    @Published var styleOverrides: [String: String] { didSet { defaults.set(styleOverrides, forKey: "styleOverrides") } }

    /// Dictation is switched off from the menu. Deliberately not saved: it
    /// resets on relaunch so a forgotten pause can't linger.
    @Published var paused = false

    // MARK: General

    /// `system`, `light` or `dark`.
    @Published var appearance: String {
        didSet { defaults.set(appearance, forKey: "appearance"); applyAppearance() }
    }
    @Published var showInMenuBar: Bool { didSet { defaults.set(showInMenuBar, forKey: "showInMenuBar") } }
    @Published var showInDock: Bool { didSet { defaults.set(showInDock, forKey: "showInDock") } }
    @Published var soundsEnabled: Bool { didSet { defaults.set(soundsEnabled, forKey: "soundsEnabled") } }
    @Published var startSound: String { didSet { defaults.set(startSound, forKey: "startSound") } }
    @Published var stopSound: String { didSet { defaults.set(stopSound, forKey: "stopSound") } }
    /// 0 to 1. The sounds sit under whatever else is playing.
    @Published var soundVolume: Double { didSet { defaults.set(soundVolume, forKey: "soundVolume") } }
    /// `bottom`, `top`, `left`, `right`, `cursor` or `hidden`.
    @Published var overlayPosition: String { didSet { defaults.set(overlayPosition, forKey: "overlayPosition") } }
    /// `small`, `medium` or `large`.
    @Published var overlaySize: String { didSet { defaults.set(overlaySize, forKey: "overlaySize") } }
    /// Keep a small dim pill on screen between dictations.
    @Published var showPillWhenIdle: Bool { didSet { defaults.set(showPillWhenIdle, forKey: "showPillWhenIdle") } }

    // MARK: Dictation

    /// A `HotkeyPreset` raw value.
    @Published var hotkeyPreset: String { didSet { defaults.set(hotkeyPreset, forKey: "hotkeyPreset") } }
    /// With Fn as the hotkey, hold the system's own Fn action (the emoji
    /// picker) off while FnSpeak runs. See `FnKeySetting`.
    @Published var keepFnKey: Bool { didSet { defaults.set(keepFnKey, forKey: "keepFnKey") } }
    @Published var customHotkeyKeyCode: Int { didSet { defaults.set(customHotkeyKeyCode, forKey: "customHotkeyKeyCode") } }
    @Published var customHotkeyModifiers: Int { didSet { defaults.set(customHotkeyModifiers, forKey: "customHotkeyModifiers") } }
    /// `hold`, `toggle` or `both` (hold, or double-tap for hands-free).
    @Published var triggerStyle: String { didSet { defaults.set(triggerStyle, forKey: "triggerStyle") } }
    @Published var escapeCancels: Bool { didSet { defaults.set(escapeCancels, forKey: "escapeCancels") } }
    @Published var autoStopEnabled: Bool { didSet { defaults.set(autoStopEnabled, forKey: "autoStopEnabled") } }
    /// The pill shows the words heard so far while the key is held. Only the
    /// finished dictation is ever typed.
    @Published var showLiveWords: Bool { didSet { defaults.set(showLiveWords, forKey: "showLiveWords") } }
    /// With the local cleanup model, finished sentences are cleaned while the
    /// user is still talking, so letting go has less left to do.
    @Published var cleanWhileTalking: Bool { didSet { defaults.set(cleanWhileTalking, forKey: "cleanWhileTalking") } }
    /// Seconds of silence, after speech, before a recording ends by itself.
    @Published var autoStopSeconds: Double { didSet { defaults.set(autoStopSeconds, forKey: "autoStopSeconds") } }
    /// An `AudioInput` id; empty is the system default.
    @Published var microphoneId: String { didSet { defaults.set(microphoneId, forKey: "microphoneId") } }
    /// With the system default picked: when the system's microphone is the
    /// Bluetooth headset sound is playing on, record from another microphone
    /// if there is one, so the headset stays out of call quality.
    @Published var spareHeadsetMic: Bool { didSet { defaults.set(spareHeadsetMic, forKey: "spareHeadsetMic") } }
    /// Ending a dictation with "send it" presses Return after the text.
    @Published var allowSendCommand: Bool { didSet { defaults.set(allowSendCommand, forKey: "allowSendCommand") } }

    // MARK: Meetings: the opt-in switch, reminders, and where notes and meetings are sent

    /// The user records meetings with FnSpeak: recording, call suggestions
    /// and reminders. Off, nothing about meetings shows or runs (see
    /// `MeetingsGate`). Loaded by `loadMeetingsEnabled`; switched in
    /// onboarding and on Settings > Meetings.
    @Published var meetingsEnabled: Bool { didSet { defaults.set(meetingsEnabled, forKey: "meetingsEnabled") } }
    /// A notification before each meeting on the calendar.
    @Published var meetingNotifyBefore: Bool { didSet { defaults.set(meetingNotifyBefore, forKey: "meetingNotifyBefore") } }
    /// How many minutes before a meeting that notification comes: 0, 1, 5 or 10.
    @Published var meetingNotifyMinutes: Int { didSet { defaults.set(meetingNotifyMinutes, forKey: "meetingNotifyMinutes") } }
    /// Notes are copied into `notesExportFolder` while it's set. Off keeps
    /// the folder connected (for meetings) without writing notes there.
    @Published var notesSendToFolder: Bool { didSet { defaults.set(notesSendToFolder, forKey: "notesSendToFolder") } }
    /// A finished meeting is also added to Apple Notes.
    @Published var meetingSendToAppleNotes: Bool { didSet { defaults.set(meetingSendToAppleNotes, forKey: "meetingSendToAppleNotes") } }
    /// What a finished meeting sends to the folder and Apple Notes: a
    /// `MeetingSendContent` raw value, `both` (as before), `summary` or `transcript`.
    @Published var meetingSendContent: String { didSet { defaults.set(meetingSendContent, forKey: "meetingSendContent") } }

    private init() {
        onboarded = defaults.bool(forKey: "onboarded")
        Self.migrateToRunsOn(defaults)
        runsOn = defaults.string(forKey: "runsOn") ?? "mac"
        mode = defaults.string(forKey: "mode") ?? "filterOnly"
        speechEngine = defaults.string(forKey: "speechEngine") ?? "whisper"
        cloudProvider = CloudProviderChoice(rawValue: defaults.string(forKey: "cloudProvider") ?? "") ?? .groq
        cloudModel = defaults.string(forKey: "cloudModel") ?? "meta-llama/llama-4-scout-17b-16e-instruct"
        cloudLightModel = defaults.string(forKey: "cloudLightModel") ?? "llama-3.1-8b-instant"
        customBaseURL = defaults.string(forKey: "customBaseURL") ?? "http://localhost:11434/v1"
        projectsFolder = defaults.string(forKey: "projectsFolder")
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Projects").path
        indexContacts = defaults.object(forKey: "indexContacts") as? Bool ?? true
        indexCalendar = defaults.object(forKey: "indexCalendar") as? Bool ?? true
        historyDays = defaults.object(forKey: "historyDays") as? Int ?? 30
        learnFromCorrections = defaults.object(forKey: "learnFromCorrections") as? Bool ?? true
        insertionOverrides = defaults.dictionary(forKey: "insertionOverrides") as? [String: String] ?? [:]
        logLevel = defaults.string(forKey: "logLevel") ?? "info"
        excludedApps = defaults.stringArray(forKey: "excludedApps") ?? []
        readFocusedField = defaults.object(forKey: "readFocusedField") as? Bool ?? true
        categoryStyles = defaults.dictionary(forKey: "categoryStyles") as? [String: String] ?? [:]
        styleOverrides = defaults.dictionary(forKey: "styleOverrides") as? [String: String] ?? [:]
        appearance = defaults.string(forKey: "appearance") ?? "system"
        showInMenuBar = defaults.object(forKey: "showInMenuBar") as? Bool ?? true
        showInDock = defaults.object(forKey: "showInDock") as? Bool ?? false
        soundsEnabled = defaults.object(forKey: "soundsEnabled") as? Bool ?? true
        startSound = defaults.string(forKey: "startSound") ?? Sounds.defaultStart
        stopSound = defaults.string(forKey: "stopSound") ?? Sounds.defaultStop
        soundVolume = defaults.object(forKey: "soundVolume") as? Double ?? 0.35
        overlayPosition = Self.pillPosition(stored: defaults.string(forKey: "overlayPosition"))
        overlaySize = defaults.string(forKey: "overlaySize") ?? "medium"
        showPillWhenIdle = defaults.object(forKey: "showPillWhenIdle") as? Bool ?? true
        hotkeyPreset = defaults.string(forKey: "hotkeyPreset") ?? HotkeyPreset.fn.rawValue
        keepFnKey = defaults.object(forKey: "keepFnKey") as? Bool ?? true
        customHotkeyKeyCode = defaults.object(forKey: "customHotkeyKeyCode") as? Int ?? 49
        customHotkeyModifiers = defaults.object(forKey: "customHotkeyModifiers") as? Int
            ?? Int(NSEvent.ModifierFlags([.control, .option]).rawValue)
        triggerStyle = defaults.string(forKey: "triggerStyle") ?? "both"
        escapeCancels = defaults.object(forKey: "escapeCancels") as? Bool ?? true
        autoStopEnabled = defaults.object(forKey: "autoStopEnabled") as? Bool ?? false
        showLiveWords = defaults.object(forKey: "showLiveWords") as? Bool ?? true
        cleanWhileTalking = defaults.object(forKey: "cleanWhileTalking") as? Bool ?? true
        autoStopSeconds = defaults.object(forKey: "autoStopSeconds") as? Double ?? 3
        microphoneId = defaults.string(forKey: "microphoneId") ?? ""
        spareHeadsetMic = defaults.object(forKey: "spareHeadsetMic") as? Bool ?? true
        allowSendCommand = defaults.object(forKey: "allowSendCommand") as? Bool ?? false

        // Meetings opt-in: existing installs keep meetings, new ones choose in onboarding.
        meetingsEnabled = Self.loadMeetingsEnabled(defaults, onboarded: defaults.bool(forKey: "onboarded"))
        meetingNotifyBefore = defaults.object(forKey: "meetingNotifyBefore") as? Bool ?? false
        meetingNotifyMinutes = defaults.object(forKey: "meetingNotifyMinutes") as? Int ?? 1
        notesSendToFolder = defaults.object(forKey: "notesSendToFolder") as? Bool ?? true
        meetingSendToAppleNotes = defaults.object(forKey: "meetingSendToAppleNotes") as? Bool ?? false
        meetingSendContent = defaults.string(forKey: "meetingSendContent") ?? "both"
    }

    func categoryStyle(_ category: AppCategory) -> WritingStyle {
        WritingStyle(rawValue: categoryStyles[category.rawValue] ?? "") ?? category.defaultStyle
    }

    func setCategoryStyle(_ style: WritingStyle, for category: AppCategory) {
        categoryStyles[category.rawValue] = style.rawValue
    }

    /// The style for text going into this app, if it has a category or an override.
    func writingStyle(forApp bundleId: String) -> WritingStyle? {
        if let raw = styleOverrides[bundleId], let style = WritingStyle(rawValue: raw) { return style }
        return AppCategory.of(bundleId).map(categoryStyle)
    }

    var customHotkey: Hotkey {
        get {
            Hotkey(keyCode: UInt16(clamping: customHotkeyKeyCode),
                   modifiers: NSEvent.ModifierFlags(rawValue: UInt(clamping: customHotkeyModifiers)).intersection(Hotkey.relevant))
        }
        set {
            customHotkeyKeyCode = Int(newValue.keyCode)
            customHotkeyModifiers = Int(newValue.modifiers.rawValue)
        }
    }

    /// The key code this Mac sent for Fn when it was recorded. 63 on most
    /// Macs; a keyboard that reports Globe under another code keeps that one.
    var fnKeyCode: Int {
        get { stored("fnKeyCode", Int(Hotkey.fn.keyCode)) }
        set { store(newValue, "fnKeyCode") }
    }

    /// The key that starts dictation.
    var hotkey: Hotkey {
        Self.dictationHotkey(preset: hotkeyPreset, fnKeyCode: fnKeyCode, custom: customHotkey)
    }

    /// The dictation hotkey from what is saved: the Fn preset carries the
    /// code Fn was recorded with.
    static func dictationHotkey(preset: String, fnKeyCode: Int, custom: Hotkey) -> Hotkey {
        switch HotkeyPreset(rawValue: preset) ?? .fn {
        case .fn: return .fnKey(code: UInt16(clamping: fnKeyCode))
        case let other: return other.hotkey ?? custom
        }
    }

    /// A key pressed in the recorder becomes the hotkey. Fn, under any
    /// code, is the Fn preset, so it shows as Fn (Globe) with its own
    /// settings; anything else is the custom key.
    func useRecordedHotkey(_ hotkey: Hotkey) {
        if hotkey.isFn {
            Log.info("Fn key: recorded as the hotkey with key code \(hotkey.keyCode)")
            fnKeyCode = Int(hotkey.keyCode)
            hotkeyPreset = HotkeyPreset.fn.rawValue
        } else {
            customHotkey = hotkey
            hotkeyPreset = HotkeyPreset.custom.rawValue
        }
    }

    // MARK: Where FnSpeak runs

    /// Dictation goes to FnSpeak Cloud.
    var usesCloud: Bool { runsOn == "cloud" }

    /// A model tidies dictations, rather than only the rules or nothing.
    var cleansWithModel: Bool { usesCloud || mode == "local" || mode == "ownModel" }

    /// Before `runsOn`, one `mode` held both: `cloud` meant speech on this Mac
    /// and only cleanup in the cloud. Run once:
    /// - cleanup on FnSpeak Cloud (the `fnspeak` provider on FnSpeak Cloud's
    ///   own server, or signed out from it and waiting to resume) becomes
    ///   FnSpeak Cloud, with this Mac's cleanup set to the local model;
    /// - cleanup with the user's own key or own server keeps working as
    ///   `ownModel`, on this Mac, with nothing new sent;
    /// - everything else runs on this Mac as before.
    /// The pill's place from a stored value. Top and "near the pointer" were
    /// retired, so they and anything unknown come back as the bottom.
    static func pillPosition(stored: String?) -> String {
        guard let stored, PillPositionChoice(rawValue: stored) != nil else { return "bottom" }
        return stored
    }

    static func migrateToRunsOn(_ defaults: UserDefaults) {
        guard defaults.string(forKey: "runsOn") == nil else { return }
        var runsOn = "mac"
        if defaults.string(forKey: "mode") == "cloud" {
            let provider = defaults.string(forKey: "cloudProvider") ?? "groq"
            let server = defaults.string(forKey: "serverURL") ?? ServerClient.cloudURL
            let onFnSpeakCloud = ServerClient.normalize(server) == ServerClient.normalize(ServerClient.cloudURL)
            let waitingToResume = defaults.bool(forKey: "resumeFnSpeakCloudOnSignIn")
            if onFnSpeakCloud && (provider == CloudProviderChoice.fnspeak.rawValue || waitingToResume) {
                runsOn = "cloud"
                defaults.set("local", forKey: "mode")
            } else {
                if waitingToResume { defaults.set(CloudProviderChoice.fnspeak.rawValue, forKey: "cloudProvider") }
                defaults.set("ownModel", forKey: "mode")
            }
            defaults.removeObject(forKey: "resumeFnSpeakCloudOnSignIn")
        }
        defaults.set(runsOn, forKey: "runsOn")
    }

    /// The onboarding choice: `local`, `filterOnly` or `cloud`.
    func applySetupChoice(_ choice: String) {
        if choice == "cloud" {
            runsOn = "cloud"
            // What a dictation the cloud can't take falls back to.
            mode = "filterOnly"
        } else {
            runsOn = "mac"
            mode = choice
        }
    }

    /// Own-model providers offered under Advanced. FnSpeak Cloud's own
    /// server isn't one: cleanup alone on FnSpeak Cloud isn't a setting.
    var ownModelProviders: [CloudProviderChoice] {
        let onFnSpeakCloud = ServerClient.normalize(serverURL) == ServerClient.normalize(ServerClient.cloudURL)
        return CloudProviderChoice.allCases.filter { $0 != .fnspeak || !onFnSpeakCloud || cloudProvider == .fnspeak }
    }

    /// Sensible model defaults when switching providers.
    func applyProviderDefaults() {
        switch cloudProvider {
        case .anthropic:
            cloudModel = "claude-haiku-5-5"
            cloudLightModel = "claude-haiku-5-5"
        case .groq:
            cloudModel = "meta-llama/llama-4-scout-17b-16e-instruct"
            cloudLightModel = "llama-3.1-8b-instant"
        case .custom:
            break
        case .fnspeak:
            // The server picks its own models.
            cloudModel = "fnspeak"
            cloudLightModel = ""
        }
    }

    var apiKey: String? {
        get { Keychain.read(account: cloudProvider.rawValue) }
        set {
            if let newValue, !newValue.isEmpty {
                Keychain.write(newValue, account: cloudProvider.rawValue)
            } else {
                Keychain.delete(account: cloudProvider.rawValue)
            }
            objectWillChange.send()
        }
    }
}

enum Keychain {
    private static let service = service(mode: TestData.current)

    /// A run on a stand-in data folder (FNSPEAK_DATA_DIR) keeps its keys
    /// apart too, so it never reads or changes the real ones, and never
    /// stops on the system asking whether this build may read them.
    static func service(mode: TestData.Mode) -> String {
        if mode != .real { return "com.fnspeak.FnSpeak.api-keys.test-data" }
        return "com.fnspeak.FnSpeak.api-keys"
    }

    static func read(account: String) -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
        ]
        var result: AnyObject?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func write(_ value: String, account: String) {
        delete(account: account)
        let item: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecValueData as String: Data(value.utf8),
        ]
        SecItemAdd(item as CFDictionary, nil)
    }

    static func delete(account: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
    }
}

// MARK: Notes

/// Notes settings. Computed over UserDefaults so they can sit apart from the
/// stored settings above.
extension Preferences {
    private func stored<T>(_ key: String, _ fallback: T) -> T {
        AppDefaults.shared.object(forKey: key) as? T ?? fallback
    }

    private func store(_ value: Any, _ key: String) {
        objectWillChange.send()
        AppDefaults.shared.set(value, forKey: key)
    }

    var notesHotkeyKeyCode: Int {
        get { stored("notesHotkeyKeyCode", 49) }
        set { store(newValue, "notesHotkeyKeyCode") }
    }

    var notesHotkeyModifiers: Int {
        get { stored("notesHotkeyModifiers", Int(NSEvent.ModifierFlags.option.rawValue)) }
        set { store(newValue, "notesHotkeyModifiers") }
    }

    /// Opens the notes bar. ⌥Space by default.
    var notesHotkey: Hotkey {
        get {
            Hotkey(keyCode: UInt16(clamping: notesHotkeyKeyCode),
                   modifiers: NSEvent.ModifierFlags(rawValue: UInt(clamping: notesHotkeyModifiers)).intersection(Hotkey.relevant))
        }
        set {
            notesHotkeyKeyCode = Int(newValue.keyCode)
            notesHotkeyModifiers = Int(newValue.modifiers.rawValue)
        }
    }

    /// Where the notes bar opens: `pill`, `center` or `top`.
    var notesBarPosition: String {
        get { stored("notesBarPosition", "pill") }
        set { store(newValue, "notesBarPosition") }
    }

    /// Start a dictation when the shortcut opens the notes bar.
    var notesAutoListen: Bool {
        get { stored("notesAutoListen", true) }
        set { store(newValue, "notesAutoListen") }
    }

    /// Let the cleanup model title new notes; off uses the first line.
    var notesAutoTitle: Bool {
        get { stored("notesAutoTitle", true) }
        set { store(newValue, "notesAutoTitle") }
    }

    /// Folder that gets a Markdown copy of every note. Empty is off.
    var notesExportFolder: String {
        get { stored("notesExportFolder", "") }
        set { store(newValue, "notesExportFolder") }
    }

    /// Also keep long dictations as notes.
    var saveDictationsAsNotes: Bool {
        get { stored("saveDictationsAsNotes", false) }
        set { store(newValue, "saveDictationsAsNotes") }
    }

    var dictationNoteMinWords: Int {
        get { stored("dictationNoteMinWords", 40) }
        set { store(newValue, "dictationNoteMinWords") }
    }

    /// Only changes the MCP setup snippet shown in settings.
    var mcpAllowWrite: Bool {
        get { stored("mcpAllowWrite", false) }
        set { store(newValue, "mcpAllowWrite") }
    }
}

// MARK: - Meetings

extension Preferences {
    /// Suggest recording when a call app and a calendar event coincide.
    var meetingAutoDetect: Bool {
        get { defaults.object(forKey: "meetingAutoDetect") as? Bool ?? true }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingAutoDetect") }
    }

    /// Record the other side of the call. Needs "System Audio Recording Only"
    /// on macOS 14.2 and later, Screen Recording before that.
    var meetingSystemAudio: Bool {
        get { defaults.object(forKey: "meetingSystemAudio") as? Bool ?? true }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingSystemAudio") }
    }

    /// Show the title and participants before recording starts.
    var meetingAskTitle: Bool {
        get { defaults.object(forKey: "meetingAskTitle") as? Bool ?? false }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingAskTitle") }
    }

    /// Where Export Markdown suggests saving.
    var meetingExportFolder: String {
        get {
            defaults.string(forKey: "meetingExportFolder")
                ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Documents").path
        }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingExportFolder") }
    }

    /// Delete meeting transcripts older than this many days; 0 keeps them.
    var meetingRetentionDays: Int {
        get { defaults.object(forKey: "meetingRetentionDays") as? Int ?? 0 }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingRetentionDays") }
    }
}

// MARK: - Integrations

extension Preferences {
    /// Folder in Apple Notes that "Send to Apple Notes" files into.
    var appleNotesFolder: String {
        get { defaults.string(forKey: "appleNotesFolder") ?? "FnSpeak" }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "appleNotesFolder") }
    }

    /// Where webhook events are posted. Empty is off.
    var webhookURL: String {
        get { defaults.string(forKey: "webhookURL") ?? "" }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "webhookURL") }
    }

    /// Signs webhook bodies. Kept in the Keychain.
    var webhookSecret: String? {
        get { Keychain.read(account: "webhook-secret") }
        set {
            if let newValue, !newValue.isEmpty {
                Keychain.write(newValue, account: "webhook-secret")
            } else {
                Keychain.delete(account: "webhook-secret")
            }
            objectWillChange.send()
        }
    }

    /// Webhook events that are switched off; all are on by default.
    var webhookDisabledEvents: [String] {
        get { defaults.stringArray(forKey: "webhookDisabledEvents") ?? [] }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "webhookDisabledEvents") }
    }

    func webhookEnabled(_ event: Webhook.Event) -> Bool {
        Webhook.endpoint != nil && !webhookDisabledEvents.contains(event.rawValue)
    }

    /// Add a summary and a link to the meeting's calendar event when it ends.
    /// Calendar accounts (EventKit source ids) switched off on the Connectors page.
    var calendarIgnoredAccounts: [String] {
        get { defaults.stringArray(forKey: "calendarIgnoredAccounts") ?? [] }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "calendarIgnoredAccounts") }
    }

    var calendarAppendSummary: Bool {
        get { defaults.object(forKey: "calendarAppendSummary") as? Bool ?? false }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "calendarAppendSummary") }
    }

    /// Save every finished meeting as Markdown in `meetingExportFolder`.
    var meetingAutoExport: Bool {
        get { defaults.object(forKey: "meetingAutoExport") as? Bool ?? false }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingAutoExport") }
    }

    /// Act on fnspeak:// links from other apps.
    var urlCommandsEnabled: Bool {
        get { defaults.object(forKey: "urlCommandsEnabled") as? Bool ?? true }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "urlCommandsEnabled") }
    }
}

// MARK: - Account and sync

extension Preferences {
    /// Keychain account holding the server's API token. The same name as the
    /// `fnspeak` cleanup provider, so `apiKey` finds it with no extra setup.
    static let accountKeychainAccount = CloudProviderChoice.fnspeak.rawValue

    /// The FnSpeak server: FnSpeak Cloud unless the user picked their own.
    var serverURL: String {
        get { defaults.string(forKey: "serverURL") ?? ServerClient.cloudURL }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "serverURL") }
    }

    /// `<server>/v1`, the root the cleanup provider talks to.
    var serverAPIBase: String {
        (ServerClient.normalize(serverURL)?.absoluteString ?? serverURL) + "/v1"
    }

    var accountEmail: String? {
        get { defaults.string(forKey: "accountEmail") }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "accountEmail") }
    }

    var accountUserId: String? {
        get { defaults.string(forKey: "accountUserId") }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "accountUserId") }
    }

    /// The server's id for this Mac's token, so signing out can revoke it.
    var accountTokenId: String? {
        get { defaults.string(forKey: "accountTokenId") }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "accountTokenId") }
    }

    /// Sync notes and meetings with the server. Off until the user turns it on.
    var syncEnabled: Bool {
        get { defaults.object(forKey: "syncEnabled") as? Bool ?? false }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "syncEnabled") }
    }

    /// Pull the team glossary into the vocabulary while signed in.
    var syncGlossary: Bool {
        get { defaults.object(forKey: "syncGlossary") as? Bool ?? true }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "syncGlossary") }
    }

    /// Pull team snippets while signed in.
    var syncTeamSnippets: Bool {
        get { defaults.object(forKey: "syncTeamSnippets") as? Bool ?? true }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "syncTeamSnippets") }
    }

    // MARK: End of the property list: automatic meeting end (see MeetingEndMonitor)

    /// "End meetings automatically when the call ends": a recording meeting
    /// stops by itself once its call has gone and both sides are quiet, and
    /// asks "Meeting over?" when it has only gone quiet. On unless switched
    /// off; only offered while meetings are on (Settings > Meetings).
    var meetingAutoEnd: Bool {
        get { defaults.object(forKey: "meetingAutoEnd") as? Bool ?? true }
        set { objectWillChange.send(); defaults.set(newValue, forKey: "meetingAutoEnd") }
    }
}

extension Preferences {
    /// Put every window in the chosen look; `system` follows the Mac.
    func applyAppearance() {
        switch appearance {
        case "light": NSApp.appearance = NSAppearance(named: .aqua)
        case "dark": NSApp.appearance = NSAppearance(named: .darkAqua)
        default: NSApp.appearance = nil
        }
    }
}
