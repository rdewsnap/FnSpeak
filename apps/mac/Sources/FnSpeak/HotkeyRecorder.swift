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

    /// When HID last said Fn went down, to catch a chord that arrived just
    /// before it from the same key.
    private var lastHIDFnDownAt: TimeInterval?
    /// The last key up seen while recording.
    private var lastKeyUp: (keyCode: UInt16, at: TimeInterval)?
    /// A chord waiting a moment in case HID says it was the Fn key.
    private var held: (hotkey: Hotkey, at: TimeInterval, oneKey: Bool)?

    func start() {
        guard !recording else { return }
        recording = true
        lastHIDFnDownAt = nil
        lastKeyUp = nil
        held = nil
        FnHIDListener.shared.use("recorder", true)
        FnHIDListener.shared.rawLogging(true)
        SystemDefinedLog.shared.use(true)
        FnHIDListener.shared.onRecorderFn = { [weak self] report in self?.hid(report) }
        error = nil
        notice = nil
        endReleaseWatch()
        capture = HotkeyCapture()
        HotkeyMonitor.isSuspended = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged, .keyUp]) { [weak self] event in
            self?.handle(event)
        }
    }

    func stop() {
        guard recording else { return }
        recording = false
        held = nil
        FnHIDListener.shared.onRecorderFn = nil
        FnHIDListener.shared.rawLogging(false)
        SystemDefinedLog.shared.use(false)
        FnHIDListener.shared.use("recorder", false)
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
        case .keyUp:
            // Kept for a chord still waiting on HID: a keyboard that lets go
            // at once does so before the release watch below is up.
            lastKeyUp = (event.keyCode, event.timestamp)
            return event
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
            if HotkeyCapture.sameKeyAsFn(keyAt: event.timestamp, fnAt: lastHIDFnDownAt) {
                // HID already said this press is the Fn key.
                finish(.fn, oneKey: false, at: event.timestamp)
            } else if !hotkey.modifiers.isEmpty && FnHIDListener.shared.isRunning {
                // HID may say so a moment later: wait for it before deciding.
                held = (hotkey, event.timestamp, oneKey)
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in
                    guard let self, let held = self.held else { return }
                    self.held = nil
                    self.finish(held.hotkey, oneKey: held.oneKey, at: held.at)
                }
            } else {
                finish(hotkey, oneKey: oneKey, at: event.timestamp)
            }
        }
        return nil
    }

    private func finish(_ hotkey: Hotkey, oneKey: Bool, at time: TimeInterval) {
        stop()
        onCapture?(hotkey)
        if hotkey.isFn && FnKeyWatch.shared.seenByHID && !FnKeyWatch.shared.seenByFlag {
            notice = "FnSpeak reads Fn on this keyboard from the keyboard itself (Input Monitoring), since macOS doesn't treat it as Fn."
        }
        if oneKey { explainChord(hotkey, downAt: time) }
    }

    /// Fn read from HID while recording.
    private func hid(_ report: FnHIDListener.Report) {
        guard recording else { return }
        if report.down {
            lastHIDFnDownAt = report.time
            if let held, HotkeyCapture.sameKeyAsFn(keyAt: held.at, fnAt: report.time) {
                // The chord just captured came with Fn from the same key: it is Fn.
                self.held = nil
                Log.info("Hotkey recorder: \(held.hotkey.displayName) came with the HID Fn usage from the same key; recording Fn")
                _ = capture.hidFn(down: true, at: report.time)
                finish(.fn, oneKey: false, at: report.time)
                return
            }
        }
        if case .captured(let hotkey) = capture.hidFn(down: report.down, at: report.time) {
            finish(hotkey, oneKey: false, at: report.time)
        }
    }

    /// A chord that came from one key: say so, then watch briefly for its
    /// key up to tell whether the keyboard let go of it by itself.
    private func explainChord(_ hotkey: Hotkey, downAt: TimeInterval) {
        let conflict = SymbolicHotkeys.conflict(for: hotkey)
        Log.info("Hotkey recorder: \(hotkey.displayName) came from one key (modifiers and key within \(Int(HotkeyTrigger.chordGap * 1000)) ms); macOS shortcuts on it: \(SymbolicHotkeys.describe(for: hotkey))")
        if let up = lastKeyUp, up.keyCode == hotkey.keyCode, up.at >= downAt {
            Log.info("Hotkey recorder: its key up came \(Int(((up.at - downAt) * 1000).rounded())) ms after the key down")
            notice = HotkeyCapture.chordNotice(hotkey, momentary: HotkeyTrigger.isMomentary(pressedAt: downAt, releasedAt: up.at), conflict: conflict)
            return
        }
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
    /// The keyboard's HID values say Fn is down (event clock), when Fn is
    /// read that way: see `FnHIDListener`.
    private(set) var hidFnDownAt: TimeInterval?

    /// Fn read from the keyboard's HID values. A press and release records
    /// Fn, whatever chord the same key also sends meanwhile.
    mutating func hidFn(down: Bool, at time: TimeInterval) -> Outcome {
        if down {
            hidFnDownAt = time
            pending = nil
            return .nothing
        }
        guard hidFnDownAt != nil else { return .nothing }
        hidFnDownAt = nil
        return .captured(.fn)
    }

    /// Whether a key that arrived at `keyAt` came from the same physical
    /// press as an Fn read from HID at `fnAt`, in either order.
    static func sameKeyAsFn(keyAt: TimeInterval, fnAt: TimeInterval?) -> Bool {
        guard let fnAt else { return false }
        return abs(keyAt - fnAt) <= HotkeyTrigger.momentaryMax
    }

    mutating func keyDown(keyCode: UInt16, flags: NSEvent.ModifierFlags, at time: TimeInterval? = nil) -> Outcome {
        // Some Macs send a key down for the Globe key alongside its flags
        // change, before or after it. It is the same press, not another key.
        if HotkeyMonitor.fnKeyCodes.contains(keyCode) { return .nothing }
        if let pending, HotkeyMonitor.isFnKeyCode(keyCode, hotkey: pending) { return .nothing }
        // Fn is held, read from HID: whatever else the key sends is part of it.
        if hidFnDownAt != nil { return .nothing }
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
        if hidFnDownAt != nil { return .nothing }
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
        let spoken = hotkey.spokenName
        var text = "Your keyboard sends \(name)\(spoken == name ? "" : " (\(spoken))") for that key. It will work as the hotkey"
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
            text += " The keyboard lets go of it straight away, so press it once to start and again to stop. To hold a key while you talk, pick Right Option."
        }
        return text
    }
}
