// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

struct DictationTab: View {
    @ObservedObject var prefs = Preferences.shared
    @StateObject private var meter = MicLevelMeter()
    @State private var inputs = AudioDevices.inputs()
    @State private var micGranted = AudioRecorder.hasPermission

    var body: some View {
        KitForm {
            KitSection(title: "Hotkey") {
                HotkeyChooser(prefs: prefs, showsBehavior: false)
            }

            ChoiceCards(title: "How a press works", options: TriggerChoice.allCases, minWidth: 150) { choice in
                ChoiceCard(title: choice.title, detail: choice.detail(key: prefs.hotkey.displayName), symbol: choice.symbol,
                           selected: (TriggerChoice(rawValue: prefs.triggerStyle) ?? .both) == choice) {
                    prefs.triggerStyle = choice.rawValue
                }
            }

            KitSection(title: "While recording") {
                Toggle("Press Esc to cancel", isOn: $prefs.escapeCancels)
                Toggle("Stop after a pause in speech", isOn: $prefs.autoStopEnabled)
                if prefs.autoStopEnabled {
                    LabeledContent("Silence before stopping") {
                        HStack {
                            Slider(value: $prefs.autoStopSeconds, in: 1...10, step: 0.5)
                                .frame(width: 160)
                            Text("\(prefs.autoStopSeconds, specifier: "%.1f") s")
                                .monospacedDigit().frame(width: 44, alignment: .trailing)
                        }
                    }
                }
                Text("**⌃⌥Z** right after a dictation swaps it for exactly what you said.")
                    .font(.callout).foregroundStyle(.secondary)
            }

            KitSection(title: "Spoken commands") {
                Text("End a dictation with **scratch that** to drop the last sentence, or **new line** / **new paragraph** to add a break after the text. Pause before a command; in the middle of a sentence the words are typed as usual.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Toggle("Press Return when a dictation ends with “send it”", isOn: $prefs.allowSendCommand)
                Text("“Send it” or “send that” after a pause inserts the text, then presses Return. In chat apps that sends the message right away, so it's off unless you want it.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }

            KitSection(title: "Microphone") {
                KitPicker("Input", selection: $prefs.microphoneId) {
                    Text("System default").tag("")
                    ForEach(choices) { Text($0.name).tag($0.id) }
                }
                if prefs.microphoneId.isEmpty {
                    Toggle("Keep Bluetooth headphones sounding normal", isOn: $prefs.spareHeadsetMic)
                    Text(prefs.spareHeadsetMic
                         ? "When your headphones are the system microphone and another microphone is connected, FnSpeak records from that one. Headphones like AirPods drop to call quality while their microphone is on, so music and the dictation sounds break up."
                         : "System default follows whatever macOS is using, such as AirPods when they're in. Bluetooth headphones drop to call quality while their microphone is on, and music cuts out as it starts and stops.")
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let note = headsetNote {
                    Label(note, systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(Theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if micGranted {
                    LabeledContent("Level") { LevelMeterBar(level: meter.level) }
                } else {
                    HStack {
                        Text("Microphone access is off.").foregroundStyle(.secondary)
                        Spacer()
                        Button("Allow") {
                            AudioRecorder.requestPermission {
                                micGranted = $0
                                meter.start()
                            }
                        }
                    }
                }
            }
        }
        .onAppear {
            inputs = AudioDevices.inputs()
            micGranted = AudioRecorder.hasPermission
            meter.start()
        }
        .onDisappear { meter.stop() }
        .onChange(of: prefs.microphoneId) { meter.restart() }
        .onChange(of: prefs.spareHeadsetMic) { meter.restart() }
    }

    /// A plain warning when the microphone dictation would record from now
    /// (what the recorder itself picks) is a Bluetooth headset's.
    private var headsetNote: String? {
        let saved = prefs.microphoneId
        let picked: HeadsetMicNote.Picked = saved.isEmpty ? .system
            : AudioDevices.deviceID(forUID: saved) == nil ? .disconnected : .connected
        let recordsFromBluetooth = AudioDevices.chosenInput().map(AudioDevices.isBluetooth) ?? false
        return HeadsetMicNote.text(recordsFromBluetooth: recordsFromBluetooth, picked: picked, spareHeadsetMic: prefs.spareHeadsetMic)
    }

    /// Connected inputs, plus the saved one if it has been unplugged.
    private var choices: [AudioInput] {
        let saved = prefs.microphoneId
        if saved.isEmpty || inputs.contains(where: { $0.id == saved }) { return inputs }
        return inputs + [AudioInput(id: saved, name: "Disconnected microphone")]
    }
}

private struct LevelMeterBar: View {
    let level: Float

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Capsule().fill(Color.secondary.opacity(0.2))
                Capsule()
                    .fill(level > 0.85 ? Color.orange : Color.green)
                    .frame(width: max(4, proxy.size.width * CGFloat(level)))
                    .animation(.easeOut(duration: 0.08), value: level)
            }
        }
        .frame(width: 180, height: 6)
    }
}

/// What to say when dictation would record from a Bluetooth headset's
/// microphone. Words only: which microphone is used doesn't change.
enum HeadsetMicNote {
    /// What the Input picker is set to.
    enum Picked { case system, connected, disconnected }

    /// `recordsFromBluetooth`: the microphone dictation would use now, as
    /// `AudioDevices.chosenInput()` picks it, is a Bluetooth one.
    static func text(recordsFromBluetooth: Bool, picked: Picked, spareHeadsetMic: Bool) -> String? {
        guard recordsFromBluetooth else { return nil }
        let cost = "Your headphones' microphone records at call quality, so more words are misheard, and the start sound waits for them to switch over."
        switch picked {
        case .connected:
            return cost + " With System default, FnSpeak uses the Mac's microphone while sound keeps playing in your headphones."
        case .disconnected:
            return "The microphone you picked isn't connected, so FnSpeak is using your headphones'. " + cost
        case .system:
            return cost + (spareHeadsetMic ? " Pick another microphone above to avoid it." : " Turn on the switch above to use the Mac's microphone instead.")
        }
    }
}
