// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// A field that captures the next shortcut you press: a key with modifiers, a
/// function key, or a lone modifier key tapped on its own. Esc stops recording.
struct HotkeyRecorder: View {
    let hotkey: Hotkey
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
        }
        .onAppear { model.onCapture = onChange }
        .onDisappear { model.stop() }
    }
}

private final class RecorderModel: ObservableObject {
    @Published var recording = false
    @Published var error: String?
    var onCapture: ((Hotkey) -> Void)?

    private var monitor: Any?
    private var capture = HotkeyCapture()

    func start() {
        guard !recording else { return }
        recording = true
        error = nil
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
        case .keyDown: outcome = capture.keyDown(keyCode: event.keyCode, flags: event.modifierFlags)
        case .flagsChanged: outcome = capture.flagsChanged(keyCode: event.keyCode, flags: event.modifierFlags)
        default: return event
        }
        switch outcome {
        case .nothing: break
        case .stop: stop()
        case .problem(let problem): error = problem
        case .captured(let hotkey):
            error = nil
            stop()
            onCapture?(hotkey)
        }
        return nil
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

    mutating func keyDown(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Outcome {
        // Some Macs send a key down for the Globe key alongside its flags
        // change, before or after it. It is the same press, not another key.
        if HotkeyMonitor.fnKeyCodes.contains(keyCode) { return .nothing }
        if let pending, HotkeyMonitor.isFnKeyCode(keyCode, hotkey: pending) { return .nothing }
        pending = nil
        if keyCode == 53 { return .stop }
        let mods = flags.intersection(Hotkey.relevant)
        if let problem = Hotkey.problem(keyCode: keyCode, modifiers: mods) { return .problem(problem) }
        return .captured(Hotkey(keyCode: keyCode, modifiers: mods))
    }

    mutating func flagsChanged(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Outcome {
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
}
