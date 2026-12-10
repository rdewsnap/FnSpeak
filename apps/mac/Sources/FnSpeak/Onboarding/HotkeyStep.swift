// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// Onboarding's hotkey step: the keys as cards, the recorder for a key of
/// your own, and how a press behaves as cards. Same settings and warnings as
/// the Dictation settings' `HotkeyChooser` (the Fn notice and its one-click
/// alternatives included), drawn for a first run.
struct HotkeyStep: View {
    @ObservedObject var prefs = Preferences.shared
    /// Open with the recorder listening (Custom… picked in the try-it box).
    var recordAtOnce = false

    /// The recorder is up for a new key without switching to Custom first,
    /// which would make the old custom key live before one is pressed.
    @State private var recordingNewKey = false

    private static let cards: [HotkeyPreset: (key: String, caption: String)] = [
        .fn: ("fn", "Globe key"),
        .rightOption: ("⌥", "Right Option"),
        .rightCommand: ("⌘", "Right Command"),
        .controlSpace: ("⌃ Space", "Control-Space"),
    ]

    /// Only other makers' keyboards attached: Right ⌥ comes first.
    @State private var onlyThirdParty = false

    private var keys: [(preset: HotkeyPreset, key: String, caption: String)] {
        FnFallback.cardOrder(onlyThirdParty: onlyThirdParty).compactMap { preset in
            Self.cards[preset].map { (preset, $0.key, $0.caption) }
        }
    }

    private static let behaviors: [(value: String, title: String, detail: String)] = [
        ("hold", "Hold to talk", "Talk while it's down."),
        ("toggle", "Press, then press", "Once to start, again to stop."),
        ("both", "Both", "Hold, or double-tap for hands-free."),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Space.l) {
            HStack(spacing: Theme.Space.s) {
                ForEach(keys, id: \.preset) { key in
                    KeyChoiceCard(key: key.key, caption: key.caption, selected: prefs.hotkeyPreset == key.preset.rawValue && !recording) {
                        recordingNewKey = false
                        prefs.hotkeyPreset = key.preset.rawValue
                    }
                }
                KeyChoiceCard(key: isCustom ? prefs.customHotkey.displayName : "…", caption: "Your own",
                              selected: isCustom || recording) {
                    recordingNewKey = true
                }
            }
            .frame(height: 84)
            // Input Monitoring may have been granted since the listener last looked.
            .onAppear { FnHIDListener.shared.refresh() }

            if isCustom || recording {
                KitSection {
                    LabeledContent("Your shortcut") {
                        HotkeyRecorder(hotkey: prefs.customHotkey, startsRecording: recording,
                                       onStop: { recordingNewKey = false }) {
                            recordingNewKey = false
                            prefs.useRecordedHotkey($0)
                        }
                    }
                }
            }

            if case .on(let entry) = SymbolicHotkeys.conflict(for: prefs.hotkey) {
                HStack(alignment: .firstTextBaseline) {
                    Label(HotkeyChooser.conflictText(hotkey: prefs.hotkey, entry: entry), systemImage: "exclamationmark.triangle.fill")
                        .font(Theme.Fonts.support).foregroundStyle(Theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: Theme.Space.s)
                    Button("Open Keyboard Settings") { FnKeySetting.openSettings() }
                }
            }

            if prefs.hotkeyPreset == HotkeyPreset.fn.rawValue && !recording {
                FnMissingNotice(prefs: prefs) { recordingNewKey = true }
                fnOptions
            }

            VStack(alignment: .leading, spacing: Theme.Space.s) {
                Text("When you press it").font(Theme.Fonts.heading).foregroundStyle(Theme.text).padding(.leading, 2)
                HStack(spacing: Theme.Space.s) {
                    ForEach(Self.behaviors, id: \.value) { behavior in
                        Button { prefs.triggerStyle = behavior.value } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                HStack {
                                    Text(behavior.title).font(.system(size: 13, weight: .semibold)).foregroundStyle(Theme.text)
                                    Spacer(minLength: 4)
                                    SelectionMark(selected: prefs.triggerStyle == behavior.value)
                                }
                                Text(behavior.detail).font(.system(size: 12)).foregroundStyle(Theme.textSoft)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            .padding(Theme.Space.m)
                        }
                        .buttonStyle(CardButtonStyle(selected: prefs.triggerStyle == behavior.value))
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(prefs.triggerStyle == behavior.value ? [.isSelected] : [])
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                Text(styleHelp).font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 2)
            }
        }
        // Custom… from the try-it box: listen once, then behave as usual.
        .onAppear {
            if recordAtOnce { recordingNewKey = true }
            onlyThirdParty = AttachedKeyboard.onlyThirdParty(AttachedKeyboard.read())
            let stored = UserDefaults.standard.string(forKey: "hotkeyPreset")
            if let preset = FnFallback.firstRunPreset(stored: stored, onlyThirdParty: onlyThirdParty, fnSeen: FnKeyWatch.shared.fnSeen) {
                Log.info("Hotkey: only non-Apple keyboards and Fn never seen, so onboarding starts on \(preset.rawValue)")
                prefs.hotkeyPreset = preset.rawValue
            }
        }
        .onDisappear { recordingNewKey = false }
    }

    private var isCustom: Bool { prefs.hotkeyPreset == HotkeyPreset.custom.rawValue }
    private var recording: Bool { recordingNewKey }

    /// Keeping Fn from opening the emoji picker, as in the Dictation settings.
    @ViewBuilder private var fnOptions: some View {
        Toggle(isOn: $prefs.keepFnKey) {
            Text("Keep Fn for dictation").font(.system(size: 13))
        }
        .toggleStyle(.kitCheckbox)
        if prefs.keepFnKey {
            Text("While FnSpeak is running, a tap of Fn won't open the emoji picker or switch keyboards. Quit FnSpeak and Fn goes back to what it did.")
                .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                .fixedSize(horizontal: false, vertical: true)
        } else if FnKeySetting.doesSomethingElse {
            HStack(alignment: .firstTextBaseline) {
                Label("macOS also uses a tap of Fn, usually to open the emoji picker. It gets in the way of double-tapping and can swallow what you dictate.",
                      systemImage: "exclamationmark.triangle.fill")
                    .font(Theme.Fonts.support).foregroundStyle(Theme.warning)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: Theme.Space.s)
                Button("Open Keyboard Settings") { FnKeySetting.openSettings() }
            }
        }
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
