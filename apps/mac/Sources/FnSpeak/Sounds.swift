// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// The short sounds played when dictation starts and stops, if enabled.
/// They are the ones macOS ships, so there is nothing to bundle.
enum Sounds {
    /// What the pickers offer: the gentler system sounds, shortest first.
    static let choices = ["Tink", "Pop", "Bottle", "Purr", "Morse", "Ping", "Glass", "Frog", "Funk", "Submarine", "Blow", "Hero"]
    /// A choice that plays nothing, for a sound at one end only.
    static let none = "None"
    static let defaultStart = "Tink"
    static let defaultStop = "Pop"

    /// Whether the start sound is waiting for the microphone. Main thread.
    struct StartCue {
        private var armed = false
        mutating func arm() { armed = true }
        mutating func disarm() { armed = false }
        /// The microphone is delivering audio: true once if the sound is due.
        mutating func microphoneLive() -> Bool {
            defer { armed = false }
            return armed
        }
    }

    private static var cue = StartCue()

    /// Dictation is starting. The sound waits until the microphone is
    /// actually delivering audio (`microphoneLive`). Played as the key went
    /// down, it went out while the microphone was opening, and a Bluetooth
    /// headset drops its sound while it switches to its call mode: the start
    /// sound was never heard, only the stop sound at release.
    static func start() {
        guard Preferences.shared.soundsEnabled else { return }
        cue.arm()
    }

    /// From `AudioRecorder`, on the main thread, when a recording's first
    /// real audio arrives.
    static func microphoneLive() {
        if cue.microphoneLive(), Preferences.shared.soundsEnabled {
            play(Preferences.shared.startSound)
        }
    }

    static func stop() {
        // Released before the microphone opened: no start sound after the stop.
        cue.disarm()
        if Preferences.shared.soundsEnabled { play(Preferences.shared.stopSound) }
    }

    /// Plays a sound by name whether or not sounds are on, so a picker can
    /// let you hear a choice.
    static func play(_ name: String) {
        guard name != none else { return }
        let volume = Float(Preferences.shared.soundVolume)
        // Never on the main thread. Starting a sound waits for the output
        // device, and AirPods take a second or two to come back from their
        // call mode when the microphone closes: played inline, the stop
        // sound held up the text by that long.
        queue.async {
            guard let sound = NSSound(named: name) else { return }
            sound.volume = volume
            sound.stop()
            sound.play()
        }
    }

    private static let queue = DispatchQueue(label: "com.fnspeak.sounds", qos: .userInitiated)
}
