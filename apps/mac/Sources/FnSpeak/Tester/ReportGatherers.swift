// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import AppKit
import AVFoundation
import Carbon
import Contacts
import CoreAudio
import EventKit
import IOKit
import IOKit.hid

/// What the running app knows, for the problem report. Set by AppDelegate.
enum ProblemReportContext {
    static weak var engine: EngineController?
    /// The meeting controller's phase: idle, recording, processing…
    static var meetingState: () -> String = { "unknown" }
}

/// Reads the app's settings and this Mac's state for the problem report.
/// Run on the main thread: it reads the app's objects and the screens.
@MainActor
enum ReportGatherers {
    static func snapshot(note: String, at date: Date = Date()) -> ProblemReport.Snapshot {
        ProblemReport.Snapshot(note: note,
                               storedSettings: storedSettings(),
                               effectiveSettings: effectiveSettings(),
                               system: systemSummary(),
                               createdAt: date)
    }

    // MARK: - Settings

    /// Everything in the app's preferences domain. ProblemReport.scrubbed
    /// takes the secrets out before it is written.
    static func storedSettings() -> [String: Any] {
        guard let id = Bundle.main.bundleIdentifier else { return [:] }
        return UserDefaults.standard.persistentDomain(forName: id) ?? [:]
    }

    /// Every setting as the app is using it, defaults filled in.
    static func effectiveSettings() -> [String: Any] {
        let p = Preferences.shared
        let hotkey = p.hotkey
        let notesHotkey = p.notesHotkey
        var out: [String: Any] = [
            "onboarded": p.onboarded,
            "runsOn": p.runsOn,
            "mode": p.mode,
            "speechEngine": p.speechEngine,
            "cloudProvider": p.cloudProvider.rawValue,
            "cloudModel": p.cloudModel,
            "cloudLightModel": p.cloudLightModel,
            "customBaseURL": p.customBaseURL,
            "projectsFolder": p.projectsFolder,
            "indexContacts": p.indexContacts,
            "indexCalendar": p.indexCalendar,
            "historyDays": p.historyDays,
            "learnFromCorrections": p.learnFromCorrections,
            "insertionOverrides": p.insertionOverrides,
            "logLevel": p.logLevel,
            "excludedApps": p.excludedApps,
            "readFocusedField": p.readFocusedField,
            "categoryStyles": p.categoryStyles,
            "styleOverrides": p.styleOverrides,
            "paused": p.paused,
            "appearance": p.appearance,
            "showInMenuBar": p.showInMenuBar,
            "showInDock": p.showInDock,
            "soundsEnabled": p.soundsEnabled,
            "startSound": p.startSound,
            "stopSound": p.stopSound,
            "soundVolume": p.soundVolume,
            "overlayPosition": p.overlayPosition,
            "overlaySize": p.overlaySize,
            "showPillWhenIdle": p.showPillWhenIdle,
            "hotkey": [
                "preset": p.hotkeyPreset,
                "name": hotkey.displayName,
                "keyCode": Int(hotkey.keyCode),
                "modifiers": Int(hotkey.modifiers.rawValue),
                "modifierNames": modifierNames(hotkey.modifiers),
                "customKeyCode": p.customHotkeyKeyCode,
                "customModifiers": p.customHotkeyModifiers,
                "keepFnKey": p.keepFnKey,
            ] as [String: Any],
            "triggerStyle": p.triggerStyle,
            "escapeCancels": p.escapeCancels,
            "autoStopEnabled": p.autoStopEnabled,
            "autoStopSeconds": p.autoStopSeconds,
            "showLiveWords": p.showLiveWords,
            "cleanWhileTalking": p.cleanWhileTalking,
            "microphoneId": p.microphoneId,
            "spareHeadsetMic": p.spareHeadsetMic,
            "allowSendCommand": p.allowSendCommand,
            "notesHotkey": [
                "name": notesHotkey.displayName,
                "keyCode": p.notesHotkeyKeyCode,
                "modifiers": p.notesHotkeyModifiers,
                "modifierNames": modifierNames(notesHotkey.modifiers),
            ] as [String: Any],
            "notesBarPosition": p.notesBarPosition,
            "notesAutoListen": p.notesAutoListen,
            "notesAutoTitle": p.notesAutoTitle,
            "notesExportFolder": p.notesExportFolder,
            "saveDictationsAsNotes": p.saveDictationsAsNotes,
            "dictationNoteMinWords": p.dictationNoteMinWords,
            "mcpAllowWrite": p.mcpAllowWrite,
            "meetingAutoDetect": p.meetingAutoDetect,
            "meetingSystemAudio": p.meetingSystemAudio,
            "meetingAskTitle": p.meetingAskTitle,
            "meetingExportFolder": p.meetingExportFolder,
            "meetingRetentionDays": p.meetingRetentionDays,
            "meetingAutoExport": p.meetingAutoExport,
            "appleNotesFolder": p.appleNotesFolder,
            "calendarIgnoredAccounts": p.calendarIgnoredAccounts,
            "calendarAppendSummary": p.calendarAppendSummary,
            "urlCommandsEnabled": p.urlCommandsEnabled,
            "webhookDisabledEvents": p.webhookDisabledEvents,
            "serverURL": p.serverURL,
            "accountEmail": p.accountEmail ?? "",
            "syncEnabled": p.syncEnabled,
            "syncGlossary": p.syncGlossary,
            "syncTeamSnippets": p.syncTeamSnippets,
            "phoneLinkEnabled": PhoneLink.shared.enabled,
            "launchAtLogin": LaunchAtLogin.isEnabled,
            // Secrets: only whether each is there, so the values never
            // enter the report at all. The names match ProblemReport.isSecretKey,
            // which writes true and false as set and not set.
            "apiKey": !(p.apiKey ?? "").isEmpty,
            "webhookSecret": !(p.webhookSecret ?? "").isEmpty,
            "webhookURL": !p.webhookURL.isEmpty,
            "accountToken": Keychain.read(account: Preferences.accountKeychainAccount) != nil,
            "accountTokenId": !(p.accountTokenId ?? "").isEmpty,
        ]
        out["capture"] = [
            "paused": CaptureSettings.shared.paused,
            "retentionDays": CaptureSettings.shared.retentionDays,
            "excludedApps": CaptureSettings.shared.excludedApps,
        ] as [String: Any]
        return out
    }

    private static func modifierNames(_ flags: NSEvent.ModifierFlags) -> [String] {
        [(NSEvent.ModifierFlags.control, "control"), (.option, "option"), (.shift, "shift"), (.command, "command"), (.function, "fn")]
            .filter { flags.contains($0.0) }.map(\.1)
    }

    // MARK: - System summary

    static func systemSummary() -> String {
        var s = Summary()
        let info = ProcessInfo.processInfo

        s.section("FnSpeak")
        s.line("Version", "\(AppInfo.version) (\(AppInfo.build))")
        s.line("Build", "\(BuildFlavor.name), commit \(BuildFlavor.commit)")
        s.line("Bundle", "\(Bundle.main.bundleIdentifier ?? "?") at \(Bundle.main.bundlePath)")
        s.line("Running for", "\(Int(Date().timeIntervalSince(launchedAt) / 60)) min")
        s.line("Data folder", ModelLocator.supportDirectory.path)
        if let engine = ProblemReportContext.engine {
            switch engine.status {
            case .loading: s.line("Engine", "loading")
            case .ready: s.line("Engine", "ready")
            case .failed(let message): s.line("Engine", "failed: \(message)")
            }
            s.line("Cleanup problem", engine.cleanupProblem.map { "\($0): \(engine.cleanupError ?? "")" } ?? "none")
            s.line("Cloud warning", engine.cloudWarning ?? "none")
            s.line("Blocked", engine.blockedReason ?? "no")
            s.line("Local speech model", engine.hasLocalSpeech ? "yes" : "no")
            if let last = engine.lastDictation {
                s.line("Last dictation", "\(last.totalMs) ms total, speech \(last.sttMs) ms, cleanup \(last.cleanupMs) ms (\(last.cleanerLabel))")
            }
        } else {
            s.line("Engine", "not started")
        }
        s.line("Meeting", ProblemReportContext.meetingState())
        s.line("Dictation paused", Preferences.shared.paused ? "yes" : "no")

        s.section("This Mac")
        s.line("macOS", info.operatingSystemVersionString)
        s.line("Model", sysctlString("hw.model") ?? "?")
        s.line("Chip", sysctlString("machdep.cpu.brand_string") ?? "?")
        s.line("Cores", "\(info.processorCount) (\(info.activeProcessorCount) active)")
        s.line("Memory", ByteCountFormatter.string(fromByteCount: Int64(info.physicalMemory), countStyle: .memory))
        let home = FileManager.default.homeDirectoryForCurrentUser
        if let values = try? home.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey, .volumeTotalCapacityKey]) {
            s.line("Disk free", "\(ByteCountFormatter.string(fromByteCount: values.volumeAvailableCapacityForImportantUsage ?? 0, countStyle: .file)) of \(ByteCountFormatter.string(fromByteCount: Int64(values.volumeTotalCapacity ?? 0), countStyle: .file))")
        }
        s.line("Thermal state", ["nominal", "fair", "serious", "critical"][min(info.thermalState.rawValue, 3)])
        s.line("Low Power Mode", info.isLowPowerModeEnabled ? "on" : "off")
        s.line("Up since", "\(Int(info.systemUptime / 3600)) h")
        s.line("Language", Locale.preferredLanguages.prefix(3).joined(separator: ", "))
        s.line("Region", Locale.current.identifier)
        s.line("Time zone", TimeZone.current.identifier)

        s.section("Permissions")
        s.line("Accessibility", AXIsProcessTrusted() ? "allowed" : "not allowed")
        s.line("Microphone", avStatus(AVCaptureDevice.authorizationStatus(for: .audio)))
        s.line("Screen Recording", CGPreflightScreenCaptureAccess() ? "allowed" : "not allowed")
        s.line("System Audio Recording", MeetingPermissions.usesAudioTap
            ? "macOS can't report it without asking; it is asked for the first time a meeting records call audio"
            : "not used on this macOS (Screen Recording instead)")
        s.line("Calendar", ekStatus(EKEventStore.authorizationStatus(for: .event)))
        s.line("Contacts", cnStatus(CNContactStore.authorizationStatus(for: .contacts)))
        s.line("Input Monitoring", hidAccess(IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)))
        s.line("Posting key events", CGPreflightPostEventAccess() ? "allowed" : "not allowed")

        s.section("Keyboard")
        let hiToolbox = UserDefaults(suiteName: "com.apple.HIToolbox")
        s.line("Press Globe key to", globeAction(hiToolbox?.object(forKey: "AppleFnUsageType") as? Int))
        s.line("Use F1, F2… as standard keys", (UserDefaults.standard.object(forKey: "com.apple.keyboard.fnState") as? Bool ?? false) ? "on" : "off")
        s.line("Keyboard type", keyboardType())
        let keyboards = AttachedKeyboard.read()
        for keyboard in keyboards {
            s.line("Keyboard", keyboard.summary)
            s.line("  HID descriptor", keyboard.descriptor?.text ?? "not readable")
        }
        s.line("Only non-Apple keyboards", AttachedKeyboard.onlyThirdParty(keyboards) ? "yes (macOS won't make their Fn a modifier)" : "no")
        s.line("Fn key seen on this Mac", FnKeyWatch.shared.seenText)
        s.line("Fn HID listener", FnHIDListener.shared.isRunning ? "running" : "not running")
        s.line("Input Monitoring (for reading Fn from HID)", InputMonitoring.status.rawValue)
        s.line("Secure input", SecureInput.describe())
        let hotkey = Preferences.shared.hotkey
        let shortcuts = SymbolicHotkeys.read()
        s.line("Dictation hotkey", HotkeyEnvironmentLog.bound(preset: Preferences.shared.hotkeyPreset, hotkey: hotkey, style: Preferences.shared.triggerStyle))
        s.line("macOS shortcuts on the hotkey", SymbolicHotkeys.describe(for: hotkey, in: shortcuts))
        if let shortcuts {
            for entry in shortcuts where SymbolicHotkeys.names[entry.id] != nil {
                s.line("macOS shortcut", SymbolicHotkeys.describe(entry))
            }
        } else {
            s.line("macOS shortcut", "couldn't read them")
        }
        s.line("Current input source", currentInputSource())
        for source in inputSources() { s.line("Input source", source) }

        s.section("Audio")
        let defaultIn = audioDefault(kAudioHardwarePropertyDefaultInputDevice)
        let defaultOut = audioDefault(kAudioHardwarePropertyDefaultOutputDevice)
        let systemOut = audioDefault(kAudioHardwarePropertyDefaultSystemOutputDevice)
        let chosen = Preferences.shared.microphoneId
        s.line("FnSpeak microphone", chosen.isEmpty ? "system default" : chosen)
        s.line("Keep Bluetooth headphones out of call mode", Preferences.shared.spareHeadsetMic ? "on" : "off")
        s.line("Recording from", AudioDevices.chosenInput().map { AudioDevices.transportCode(of: $0) } ?? "no microphone")
        for device in audioDevices() {
            var marks: [String] = []
            if device == defaultIn { marks.append("default input") }
            if device == defaultOut { marks.append("default output") }
            if device == systemOut { marks.append("system sounds") }
            s.line("Device", describeAudioDevice(device) + (marks.isEmpty ? "" : "  [\(marks.joined(separator: ", "))]"))
        }

        s.section("Sounds")
        let prefs = Preferences.shared
        s.line("Sounds", prefs.soundsEnabled ? "on" : "off")
        s.line("Start sound", prefs.startSound)
        s.line("Stop sound", prefs.stopSound)
        s.line("Volume", String(format: "%.2f", prefs.soundVolume))
        s.line("Start sound plays", Sounds.timingNow())
        s.line("Sounds on this Mac", Sounds.availability().map { "\($0.name) \($0.ms.map { "\($0) ms" } ?? "missing")" }.joined(separator: ", "))
        s.line("Last dictation", Sounds.lastLine ?? "none since FnSpeak started")

        s.section("App icon")
        for (label, value) in IconCheck.reportLines() { s.line(label, value) }

        s.section("Displays")
        for screen in NSScreen.screens {
            let size = screen.frame.size
            s.line("Display", "\(screen.localizedName): \(Int(size.width))x\(Int(size.height)) points at \(screen.backingScaleFactor)x\(screen == NSScreen.main ? ", main" : "")")
        }

        s.section("Models")
        s.line("Whisper model", ModelLocator.whisperModel?.lastPathComponent ?? "none")
        s.line("Older speech model", ModelLocator.parakeetModel?.lastPathComponent ?? "none")
        s.line("llama-server", ModelLocator.llamaServer?.path ?? "not found")
        let models = ModelLocator.modelsDirectory
        for name in ((try? FileManager.default.contentsOfDirectory(atPath: models.path)) ?? []).sorted() where !name.hasPrefix(".") {
            s.line("Installed", "\(name)  \(ByteCountFormatter.string(fromByteCount: treeSize(models.appendingPathComponent(name)), countStyle: .file))")
        }

        s.section("Account")
        let account = AccountController.shared
        s.line("FnSpeak Cloud", account.isSignedIn ? "signed in" : "signed out")
        s.line("Server", Preferences.shared.serverURL)
        if account.isSignedIn {
            s.line("Email", account.email ?? "?")
            s.line("Plan", [account.plan?.summary, account.plan?.detail].compactMap { $0 }.joined(separator: ", ").nonEmpty ?? "not known")
        }
        s.line("Sign-in token", Keychain.read(account: Preferences.accountKeychainAccount) == nil ? "not set" : "set")
        s.line("Own API key", (Preferences.shared.apiKey ?? "").isEmpty ? "not set" : "set")
        s.line("Sync", Preferences.shared.syncEnabled ? "on" : "off")
        s.line("Phone link", PhoneLink.shared.enabled ? "on" : "off")
        return s.text
    }

    // MARK: - Helpers

    /// When this process started. A `static let Date()` would be set the
    /// first time a report is made, and every report said 0 minutes.
    private static var launchedAt: Date { NSRunningApplication.current.launchDate ?? Date() }

    private struct Summary {
        var text = ""
        mutating func section(_ title: String) { text += (text.isEmpty ? "" : "\n") + "\(title)\n\(String(repeating: "-", count: title.count))\n" }
        mutating func line(_ label: String, _ value: String) { text += "\(label): \(value)\n" }
    }

    private static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
        return String(cString: buffer)
    }

    private static func treeSize(_ url: URL) -> Int64 {
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) else { return 0 }
        guard isDir.boolValue else { return ProblemReport.size(of: url) }
        var bytes: Int64 = 0
        if let walker = FileManager.default.enumerator(at: url, includingPropertiesForKeys: nil) {
            for case let file as URL in walker { bytes += ProblemReport.size(of: file) }
        }
        return bytes
    }

    private static func avStatus(_ status: AVAuthorizationStatus) -> String {
        switch status {
        case .authorized: return "allowed"
        case .denied: return "denied"
        case .restricted: return "restricted"
        case .notDetermined: return "not asked yet"
        @unknown default: return "unknown"
        }
    }

    private static func ekStatus(_ status: EKAuthorizationStatus) -> String {
        switch status {
        case .fullAccess: return "full access"
        case .writeOnly: return "add events only"
        case .denied: return "denied"
        case .restricted: return "restricted"
        case .notDetermined: return "not asked yet"
        @unknown default: return "unknown"
        }
    }

    private static func cnStatus(_ status: CNAuthorizationStatus) -> String {
        switch status {
        case .authorized: return "allowed"
        case .denied: return "denied"
        case .restricted: return "restricted"
        case .notDetermined: return "not asked yet"
        @unknown default: return "limited or unknown"
        }
    }

    private static func hidAccess(_ access: IOHIDAccessType) -> String {
        switch access {
        case kIOHIDAccessTypeGranted: return "allowed"
        case kIOHIDAccessTypeDenied: return "denied"
        default: return "not asked yet"
        }
    }

    private static func globeAction(_ value: Int?) -> String {
        switch value {
        case 0: return "Do Nothing (0)"
        case 1: return "Change Input Source (1)"
        case 2: return "Show Emoji & Symbols (2)"
        case 3: return "Start Dictation (3)"
        case let other?: return "unknown (\(other))"
        case nil: return "not set (the macOS default)"
        }
    }

    private static func keyboardType() -> String {
        let type = KBGetLayoutType(Int16(LMGetKbdType()))
        switch type {
        case OSType(kKeyboardISO): return "ISO (\(LMGetKbdType()))"
        case OSType(kKeyboardJIS): return "JIS (\(LMGetKbdType()))"
        default: return "ANSI (\(LMGetKbdType()))"
        }
    }

    private static func describeInputSource(_ source: TISInputSource) -> String {
        func property(_ key: CFString) -> String? {
            guard let raw = TISGetInputSourceProperty(source, key) else { return nil }
            return Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
        }
        return "\(property(kTISPropertyLocalizedName) ?? "?") (\(property(kTISPropertyInputSourceID) ?? "?"))"
    }

    private static func currentInputSource() -> String {
        guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue() else { return "?" }
        return describeInputSource(source)
    }

    private static func inputSources() -> [String] {
        let filter = [kTISPropertyInputSourceIsSelectCapable as String: true] as CFDictionary
        guard let list = TISCreateInputSourceList(filter, false)?.takeRetainedValue() as? [TISInputSource] else { return [] }
        return list.map(describeInputSource)
    }

    private static func address(_ selector: AudioObjectPropertySelector,
                                scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    private static func audioDefault(_ selector: AudioObjectPropertySelector) -> AudioDeviceID {
        var device = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = address(selector)
        AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &device)
        return device
    }

    private static func audioDevices() -> [AudioDeviceID] {
        var addr = address(kAudioHardwarePropertyDevices)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size) == noErr else { return [] }
        var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &devices) == noErr else { return [] }
        return devices
    }

    private static func audioString(_ device: AudioDeviceID, _ selector: AudioObjectPropertySelector) -> String? {
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var addr = address(selector)
        guard AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &value) == noErr, let value else { return nil }
        return value.takeRetainedValue() as String
    }

    private static func channels(_ device: AudioDeviceID, scope: AudioObjectPropertyScope) -> Int {
        var addr = address(kAudioDevicePropertyStreamConfiguration, scope: scope)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(device, &addr, 0, nil, &size) == noErr, size > 0 else { return 0 }
        let raw = UnsafeMutableRawPointer.allocate(byteCount: Int(size), alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { raw.deallocate() }
        guard AudioObjectGetPropertyData(device, &addr, 0, nil, &size, raw) == noErr else { return 0 }
        let list = UnsafeMutableAudioBufferListPointer(raw.assumingMemoryBound(to: AudioBufferList.self))
        return list.reduce(0) { $0 + Int($1.mNumberChannels) }
    }

    private static func describeAudioDevice(_ device: AudioDeviceID) -> String {
        var rate = Float64(0)
        var size = UInt32(MemoryLayout<Float64>.size)
        var addr = address(kAudioDevicePropertyNominalSampleRate)
        AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &rate)
        var transport = UInt32(0)
        size = UInt32(MemoryLayout<UInt32>.size)
        addr = address(kAudioDevicePropertyTransportType)
        AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &transport)
        let input = channels(device, scope: kAudioObjectPropertyScopeInput)
        let output = channels(device, scope: kAudioObjectPropertyScopeOutput)
        let name = audioString(device, kAudioObjectPropertyName) ?? "?"
        let maker = audioString(device, kAudioObjectPropertyManufacturer) ?? "?"
        let uid = audioString(device, kAudioDevicePropertyDeviceUID) ?? "?"
        return "\(name) by \(maker), \(fourCC(transport)), \(input) in / \(output) out, \(Int(rate)) Hz, uid \(uid)"
    }

    private static func fourCC(_ value: UInt32) -> String {
        let bytes = [24, 16, 8, 0].map { UInt8((value >> $0) & 0xFF) }
        let text = String(bytes: bytes, encoding: .ascii)?.trimmingCharacters(in: .whitespaces) ?? ""
        return text.isEmpty ? "unknown transport" : text
    }
}

private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
#endif
