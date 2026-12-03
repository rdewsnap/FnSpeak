// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// The hotkey picker, shared by the Dictation tab and onboarding: a preset
/// list, the recorder for a custom key, and how a press behaves.
struct HotkeyChooser: View {
    @ObservedObject var prefs = Preferences.shared
    /// Open with the recorder already listening for a custom key, the
    /// hotkey unchanged until one is pressed.
    var recordAtOnce = false
    /// Settings shows how a press works as cards of its own (see
    /// `TriggerChoice`); onboarding keeps it here.
    var showsBehavior = true
    private var fnDoesSomethingElse: Bool { FnKeySetting.doesSomethingElse }
    /// The recorder is shown for a new key without switching to Custom
    /// first, which would make the old custom key live before one is pressed.
    @State private var recordingNewKey = false

    var body: some View {
        KitPicker("Dictate with", selection: $prefs.hotkeyPreset, width: 230) {
            ForEach(HotkeyPreset.allCases) { Text($0.label).tag($0.rawValue) }
        }
        // Input Monitoring may have been granted since the listener last looked.
        .onAppear { FnHIDListener.shared.refresh() }
        if prefs.hotkeyPreset == HotkeyPreset.custom.rawValue || recordingNewKey || recordAtOnce {
            LabeledContent("Shortcut") {
                HotkeyRecorder(hotkey: prefs.customHotkey, startsRecording: recordingNewKey || recordAtOnce,
                               onStop: { recordingNewKey = false }) {
                    recordingNewKey = false
                    prefs.useRecordedHotkey($0)
                }
            }
        }
        if case .on(let entry) = shortcutConflict {
            VStack(alignment: .leading, spacing: 6) {
                Label(HotkeyChooser.conflictText(hotkey: prefs.hotkey, entry: entry), systemImage: "exclamationmark.triangle.fill")
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Open Keyboard Settings") { FnKeySetting.openSettings() }
            }
        }
        if prefs.hotkeyPreset == HotkeyPreset.fn.rawValue {
            FnMissingNotice(prefs: prefs) { recordingNewKey = true }
            Toggle("Keep Fn for dictation", isOn: $prefs.keepFnKey)
            if prefs.keepFnKey {
                Text("While FnSpeak is running, a tap of Fn won't open the emoji picker or switch keyboards. Quit FnSpeak and Fn goes back to what it did.")
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else if fnDoesSomethingElse {
                // macOS acts on a tap of Fn by itself, and the picker it
                // opens then takes the dictated text.
                VStack(alignment: .leading, spacing: 6) {
                    Label("macOS also uses a tap of Fn, usually to open the emoji picker. It gets in the way of double-tapping and can swallow what you dictate.", systemImage: "exclamationmark.triangle.fill")
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                    Button("Open Keyboard Settings") { FnKeySetting.openSettings() }
                }
            }
        }

        if showsBehavior {
            KitPicker("Behavior", selection: $prefs.triggerStyle, width: 230) {
                Text("Hold to talk").tag("hold")
                Text("Press to start, press to stop").tag("toggle")
                Text("Both").tag("both")
            }
            Text(styleHelp).font(.callout).foregroundStyle(.secondary)
        }
    }

    /// Read when the view draws, which a change of hotkey causes.
    private var shortcutConflict: SymbolicHotkeys.Conflict { SymbolicHotkeys.conflict(for: prefs.hotkey) }

    static func conflictText(hotkey: Hotkey, entry: SymbolicHotkeys.Entry) -> String {
        // A shortcut missing from the settings file is assumed to be as
        // macOS ships it, so that is said with less certainty.
        let uses = entry.isDefault
            ? "macOS uses \(hotkey.displayName) to \(entry.name) unless that shortcut has been turned off"
            : "macOS also uses \(hotkey.displayName) to \(entry.name), and that shortcut is on"
        return "\(uses), so a press can do both. Pick another key, or turn the shortcut off in Keyboard Settings → Keyboard Shortcuts."
    }

    private var styleHelp: String {
        let key = prefs.hotkey.displayName
        switch prefs.triggerStyle {
        case "hold": return "Hold \(key) while you talk and let go to finish."
        case "toggle": return "Press \(key) to start and press it again to finish."
        default: return "Hold \(key) to talk. Double-tap it for hands-free, then press it again to finish."
        }
    }
}

