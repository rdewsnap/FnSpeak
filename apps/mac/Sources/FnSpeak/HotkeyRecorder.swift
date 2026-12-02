// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// A field that captures the next shortcut you press: a key with modifiers, a
/// function key, or a lone modifier key tapped on its own. Esc stops recording.
struct HotkeyRecorder: View {
    let hotkey: Hotkey
    /// Start listening as soon as it appears.
    var startsRecording = false
    /// Listening stopped without a key (Esc, or it went away).
    var onStop: () -> Void = {}
    let onChange: (Hotkey) -> Void

    @StateObject private var model = RecorderModel()

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            Button {
                model.recording ? model.stop() : model.start()
            } label: {
                Text(model.recording ? "Press a shortcut…" : hotkey.displayName)
                    .frame(minWidth: 130)
                    .foregroundStyle(model.recording ? Theme.accent : Color.primary)
            }
            if let error = model.error {
                Text(error).font(.caption).foregroundStyle(.orange)
            }
            if let notice = model.notice {
                Text(notice).font(.caption).foregroundStyle(.secondary)
                    .multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .onAppear {
            model.onCapture = onChange
            model.onStop = onStop
            if startsRecording { model.start() }
        }
        .onDisappear { model.stop() }
    }
}

private final class RecorderModel: ObservableObject {
    @Published var recording = false
    @Published var error: String?
    /// What happened with the key just recorded, when it needs saying: a
    /// keyboard that sends a whole chord for one key.
    @Published var notice: String?
    var onCapture: ((Hotkey) -> Void)?
    var onStop: (() -> Void)?

    private var monitor: Any?
    private var capture = HotkeyCapture()
    /// Watches for the key up of a chord just recorded, to tell whether the
    /// keyboard let go of it at once.
    private var releaseWatch: Any?

    func start() {
        guard !recording else { return }
        recording = true
        error = nil
        notice = nil
        endReleaseWatch()
        capture = HotkeyCapture()
        HotkeyMonitor.isSuspended = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged]) { [weak self] event in
            self?.handle(event)
        }
    }

    func stop() {
        guard recording else { return }
        recording = false
        capture = HotkeyCapture()
        HotkeyMonitor.isSuspended = false
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }

    private func handle(_ event: NSEvent) -> NSEvent? {
        let outcome: HotkeyCapture.Outcome
        switch event.type {
        case .keyDown: outcome = capture.keyDown(keyCode: event.keyCode, flags: event.modifierFlags, at: event.timestamp)
        case .flagsChanged: outcome = capture.flagsChanged(keyCode: event.keyCode, flags: event.modifierFlags, at: event.timestamp)
        default: return event
        }
        switch outcome {
        case .nothing: break
        case .stop:
            stop()
            onStop?()
        case .problem(let problem): error = problem
        case .captured(let hotkey):
            error = nil
            let oneKey = capture.lastCaptureCameAsOneKey
            stop()
            onCapture?(hotkey)
            if oneKey { explainChord(hotkey, downAt: event.timestamp) }
        }
        return nil
    }

    /// A chord that came from one key: say so, then watch briefly for its
    /// key up to tell whether the keyboard let go of it by itself.
    private func explainChord(_ hotkey: Hotkey, downAt: TimeInterval) {
        let conflict = SymbolicHotkeys.conflict(for: hotkey)
        Log.info("Hotkey recorder: \(hotkey.displayName) came from one key (modifiers and key within \(Int(HotkeyTrigger.chordGap * 1000)) ms); macOS shortcuts on it: \(SymbolicHotkeys.describe(for: hotkey))")
        notice = HotkeyCapture.chordNotice(hotkey, momentary: false, conflict: conflict)
        releaseWatch = NSEvent.addLocalMonitorForEvents(matching: .keyUp) { [weak self] event in
            if let self, event.keyCode == hotkey.keyCode {
                let held = event.timestamp - downAt
                Log.info("Hotkey recorder: its key up came \(Int((held * 1000).rounded())) ms after the key down")
                if HotkeyTrigger.isMomentary(pressedAt: downAt, releasedAt: event.timestamp) {
                    self.notice = HotkeyCapture.chordNotice(hotkey, momentary: true, conflict: conflict)
                }
                self.endReleaseWatch()
            }
            return event
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.endReleaseWatch() }
    }

    private func endReleaseWatch() {
        if let releaseWatch { NSEvent.removeMonitor(releaseWatch) }
        releaseWatch = nil
    }
}

/// What the recorder makes of each key event, kept apart from NSEvent so it
/// can be tested.
struct HotkeyCapture {
    enum Outcome: Equatable {
        case nothing
        /// Esc: stop recording.
        case stop
        /// That key can't be the hotkey; says why.
        case problem(String)
        case captured(Hotkey)
    }

    /// A lone modifier key that is down on its own; it becomes the shortcut
    /// if released without anything else.
    private var pending: Hotkey?
    /// The Fn flag as of the last flags change.
    private var fnFlag = false
    /// The ⌘ ⌥ ⌃ ⇧ held as of the last flags change, and when the last of
    /// them went down (the event's clock), if known.
    private var heldModifiers: NSEvent.ModifierFlags = []
    private var modifiersDownAt: TimeInterval?
    /// The shortcut just captured came as one press: its modifiers and key
    /// within `HotkeyTrigger.chordGap` of each other, as a keyboard that
    /// sends ⌃Space for its Globe key does.
    private(set) var lastCaptureCameAsOneKey = false

    mutating func keyDown(keyCode: UInt16, flags: NSEvent.ModifierFlags, at time: TimeInterval? = nil) -> Outcome {
        // Some Macs send a key down for the Globe key alongside its flags
        // change, before or after it. It is the same press, not another key.
        if HotkeyMonitor.fnKeyCodes.contains(keyCode) { return .nothing }
        if let pending, HotkeyMonitor.isFnKeyCode(keyCode, hotkey: pending) { return .nothing }
        pending = nil
        if keyCode == 53 { return .stop }
        let mods = flags.intersection(Hotkey.relevant)
        if let problem = Hotkey.problem(keyCode: keyCode, modifiers: mods) { return .problem(problem) }
        lastCaptureCameAsOneKey = !mods.isEmpty && time.map { HotkeyTrigger.cameAsOneKey(modifiersAt: modifiersDownAt, keyAt: $0) } == true
        return .captured(Hotkey(keyCode: keyCode, modifiers: mods))
    }

    mutating func flagsChanged(keyCode: UInt16, flags: NSEvent.ModifierFlags, at time: TimeInterval? = nil) -> Outcome {
        let held = flags.intersection(Hotkey.relevant)
        if !held.subtracting(heldModifiers).isEmpty { modifiersDownAt = time }
        if held.isEmpty { modifiersDownAt = nil }
        heldModifiers = held
        let wasFn = fnFlag
        fnFlag = flags.contains(.function)
        let key: Hotkey
        if Hotkey.isModifierKey(keyCode) {
            key = Hotkey(keyCode: keyCode, modifiers: [])
        } else if fnFlag != wasFn {
            // A code that isn't in the modifier table but turns the Fn flag
            // on or off is this Mac's Fn key. Keep the code it sent.
            key = .fnKey(code: keyCode)
        } else {
            // Something else (Caps Lock): says nothing about the key held.
            return .nothing
        }
        if key.isDown(in: flags) {
            let others = flags.intersection(Hotkey.relevant).subtracting(key.modifierFlag ?? [])
            pending = others.isEmpty ? key : nil
        } else if pending == key {
            pending = nil
            return .captured(key)
        }
        return .nothing
    }

    /// What to tell someone whose keyboard sent a whole chord for one key.
    /// `momentary`: the keyboard let go of it at once, so it can't be held.
    static func chordNotice(_ hotkey: Hotkey, momentary: Bool, conflict: SymbolicHotkeys.Conflict) -> String {
        let name = hotkey.displayName
        var text = "Your keyboard sends \(name) for that key. It will work as the hotkey"
        switch conflict {
        case .on(let entry) where entry.isDefault:
            text += ", but macOS may also use \(name)."
        case .on:
            // The hotkey picker says what macOS does with it, just below.
            text += ", but macOS uses \(name) too."
        case .unknown where SymbolicHotkeys.isInputSourceKeys(hotkey):
            text += ", but macOS may also use \(name) to switch input sources."
        default:
            text += "."
        }
        if momentary {
            text += " The keyboard lets go of it straight away, so press it once to start and again to stop."
        }
        return text
    }
}
