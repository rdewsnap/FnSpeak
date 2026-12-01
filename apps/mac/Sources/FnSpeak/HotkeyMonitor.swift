// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices
import Combine

/// Watches the dictation hotkey (Fn by default, see `Hotkey`).
///
/// How a press behaves depends on the trigger style in settings:
/// - hold: record while held, transcribe on release.
/// - toggle: press to start, press again to finish.
/// - both: hold to talk, or double-tap for hands-free and press again to finish.
///
/// A lone modifier key used as a modifier (Fn+arrow, Right ⌘+C) right after
/// it goes down cancels instead of dictating. Esc cancels a recording.
///
/// Events come from an event tap when Accessibility is granted, which lets
/// the hotkey and Esc be consumed instead of reaching the frontmost app.
/// Without it, plain NSEvent monitors still observe them.
final class HotkeyMonitor {
    /// Return false if recording didn't start (paused, excluded app, no mic).
    var onStart: (() -> Bool)?
    var onFinish: (() -> Void)?
    var onCancel: (() -> Void)?
    /// A double-tap switched a running recording to hands-free.
    var onHandsFree: (() -> Void)?
    /// ⌃⌥Z: swap the last dictation for its raw transcript.
    var onSwapToRaw: (() -> Void)?

    /// Set while the shortcut recorder is capturing keys.
    static var isSuspended = false

    private static let zKeyCode: UInt16 = 6
    private static let escKeyCode: UInt16 = 53
    /// Second tap must come within this long for a double-tap.
    private let doubleTapWindow: TimeInterval = 0.35
    /// A press shorter than this is a tap, not a hold.
    private let tapMax: TimeInterval = 0.25

    private let prefs = Preferences.shared
    private var monitors: [Any] = []
    private var tap: CFMachPort?
    private var tapSource: CFRunLoopSource?
    /// The run loop of the tap's own thread.
    private var tapLoop: CFRunLoop?
    private var prefsWatch: AnyCancellable?
    private var upgradeTimer: Timer?

    private var triggerDown = false
    /// A recording started by this monitor is running.
    private var active = false { didSet { refreshTapView() } }
    /// When the key went down, on the event's own clock (seconds since boot).
    /// Events can sit in the queue while the microphone starts, so the time
    /// they are handled says nothing about how long the key was held.
    private var pressedAt: TimeInterval = 0
    private var handsFree = false
    /// The running recording was started from the pill, not by this monitor.
    private var startedElsewhere = false
    private var awaitingSecondTap = false
    private var usedAsModifier = false
    /// The current press was refused or cancelled; ignore it until released.
    private var ignoreUntilRelease = false
    private var tapTimer: Timer?

    /// How long after the dictation key goes down another key still makes
    /// the press a shortcut. Fn+arrow lands within a few hundred milliseconds.
    static let shortcutWindow: TimeInterval = 0.7

    /// Whether a key pressed at `keyAt` while the dictation key (down since
    /// `pressedAt`) is held makes that press a shortcut, not a dictation.
    static func isShortcut(keyAt: TimeInterval, pressedAt: TimeInterval) -> Bool {
        keyAt - pressedAt < shortcutWindow
    }

    // MARK: - Fn (Globe)

    /// Key codes the Fn / Globe key is reported with: 63 is kVK_Function,
    /// 179 is what Globe keyboards send on some macOS versions.
    static let fnKeyCodes: Set<UInt16> = [63, 179]

    enum FnReading: Equatable {
        case down, up
        /// The event says nothing about Fn.
        case notFn
        /// An Fn key event whose flags don't say which way it went.
        case unclear
    }

    /// What a flagsChanged event says about Fn, given whether it was down.
    /// The Fn key's own code, with the function flag for its state; any
    /// other modifier key says nothing about Fn; and a code that isn't a
    /// known modifier (a newer keyboard's Globe key) counts if it flips the
    /// function flag.
    static func readFn(keyCode: UInt16, flags: NSEvent.ModifierFlags, wasDown: Bool) -> FnReading {
        let flagged = flags.contains(.function)
        if fnKeyCodes.contains(keyCode) {
            if flagged { return .down }
            return wasDown ? .up : .unclear
        }
        if Hotkey.isModifierKey(keyCode) { return .notFn }
        if flagged == wasDown { return .notFn }
        return flagged ? .down : .up
    }

    /// Whether a key pressed while a lone modifier hotkey is held can make
    /// that press a shortcut (Fn+arrow). The Globe key's own key events,
    /// which some macOS versions send alongside the flags change, can't.
    static func makesShortcut(keyCode: UInt16, hotkey: Hotkey) -> Bool {
        !isFnKeyCode(keyCode, hotkey: hotkey)
    }

    /// Whether a key event with this code is the Globe key itself, with Fn
    /// as the hotkey: one of the usual codes, or the one Fn was recorded
    /// with, unless that is an ordinary key's code (a remapper can send
    /// Fn's flags change as code 0, which is also A).
    static func isFnKeyCode(_ keyCode: UInt16, hotkey: Hotkey) -> Bool {
        guard hotkey.isFn else { return false }
        return fnKeyCodes.contains(keyCode) || (keyCode == hotkey.keyCode && !Hotkey.isTypingKey(keyCode))
    }

    /// A flagsChanged event for Fn has been seen this run. Until one is,
    /// the Globe key's own key down and up stand in for it.
    private var sawFnFlags = false
    private var fnLogsLeft = 40

    /// One line per Fn event, so a report from a Mac we can't test on says
    /// which path saw the key and what was made of it. Never other keys.
    private func logFn(_ key: Key, _ outcome: String) {
        guard fnLogsLeft > 0 else { return }
        fnLogsLeft -= 1
        let kind: String
        switch key.kind {
        case .flags: kind = "flags change"
        case .down: kind = "key down"
        case .up: kind = "key up"
        }
        let setting = FnKeySetting.current.map(String.init) ?? "unknown"
        Log.info("Fn key: \(key.fromTap ? "tap" : "monitor") saw \(kind) code \(key.keyCode), fn flag \(key.flags.contains(.function) ? "on" : "off"), Globe setting \(setting): \(outcome)\(fnLogsLeft == 0 ? " (no more of these this run)" : "")")
    }

    private enum Style: String { case hold, toggle, both }
    private var style: Style { Style(rawValue: prefs.triggerStyle) ?? .both }

    func start() {
        // The tap's thread works from a copy of the settings it needs.
        prefsWatch = prefs.objectWillChange.receive(on: DispatchQueue.main).sink { [weak self] in self?.refreshTapView() }
        if installTap() { return }
        installMonitors()
        // Accessibility is often granted after launch; switch to the tap when it is.
        upgradeTimer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] timer in
            guard let self, AXIsProcessTrusted(), self.installTap() else { return }
            self.removeMonitors()
            timer.invalidate()
        }
    }

    func stop() {
        upgradeTimer?.invalidate()
        removeMonitors()
        if let tap { CFMachPortInvalidate(tap) }
        if let tapLoop { CFRunLoopStop(tapLoop) }
        tap = nil
        tapSource = nil
        tapLoop = nil
    }

    /// A recording was started some other way (the pill's menu) and runs
    /// hands-free: the next press of the hotkey finishes it.
    func recordingStartedElsewhere() {
        active = true
        startedElsewhere = true
    }

    /// The recording ended some way other than the hotkey (auto-stop, a menu action).
    func recordingEnded() {
        startedElsewhere = false
        active = false
        handsFree = false
        awaitingSecondTap = false
        tapTimer?.invalidate()
        if triggerDown { ignoreUntilRelease = true }
    }

    // MARK: - Event sources

    /// A key event, cut down to what the monitor needs, so it can be read
    /// on the tap's thread and handled on the main one.
    private struct Key {
        enum Kind { case flags, down, up }
        let kind: Kind
        /// Seen by the event tap, or by the NSEvent monitors. For the log.
        let fromTap: Bool
        let keyCode: UInt16
        let flags: NSEvent.ModifierFlags
        let isRepeat: Bool
        /// Seconds since boot, from the event itself.
        let time: TimeInterval

        init?(_ event: NSEvent) {
            switch event.type {
            case .flagsChanged: kind = .flags
            case .keyDown: kind = .down
            case .keyUp: kind = .up
            default: return nil
            }
            fromTap = false
            keyCode = event.keyCode
            flags = event.modifierFlags
            isRepeat = kind == .down && event.isARepeat
            time = event.timestamp
        }

        init?(_ type: CGEventType, _ event: CGEvent) {
            switch type {
            case .flagsChanged: kind = .flags
            case .keyDown: kind = .down
            case .keyUp: kind = .up
            default: return nil
            }
            fromTap = true
            keyCode = UInt16(truncatingIfNeeded: event.getIntegerValueField(.keyboardEventKeycode))
            flags = NSEvent.ModifierFlags(rawValue: UInt(event.flags.rawValue))
            isRepeat = event.getIntegerValueField(.keyboardEventAutorepeat) != 0
            time = TimeInterval(event.timestamp) / 1_000_000_000
        }
    }

    /// What the tap's thread needs to decide on the spot whether an event
    /// is kept from other apps. Written on the main thread.
    private struct TapView {
        var hotkeyCode: UInt16 = Hotkey.fn.keyCode
        var hotkeyModifiers: NSEvent.ModifierFlags = []
        var modifierOnly = true
        var escapeCancels = true
        var active = false
    }

    private let viewLock = NSLock()
    private var tapView = TapView()
    /// Only touched on the tap's thread.
    private var tapComboDown = false

    private func refreshTapView() {
        let hotkey = prefs.hotkey
        let view = TapView(hotkeyCode: hotkey.keyCode, hotkeyModifiers: hotkey.modifiers, modifierOnly: hotkey.isModifierOnly,
                           escapeCancels: prefs.escapeCancels, active: active)
        viewLock.withLock { tapView = view }
    }

    private func installMonitors() {
        guard monitors.isEmpty else { return }
        Log.info("Hotkey: no event tap (Accessibility is off), watching keys with event monitors")
        let handler: (NSEvent) -> Void = { [weak self] in
            if let key = Key($0) { self?.handle(key) }
        }
        let types: [NSEvent.EventTypeMask] = [.flagsChanged, .keyDown, .keyUp]
        for type in types {
            monitors.append(NSEvent.addGlobalMonitorForEvents(matching: type, handler: handler) as Any)
            monitors.append(NSEvent.addLocalMonitorForEvents(matching: type) { handler($0); return $0 } as Any)
        }
    }

    private func removeMonitors() {
        monitors.forEach { NSEvent.removeMonitor($0) }
        monitors.removeAll()
    }

    /// The tap listens on a thread of its own. On the main thread it has to
    /// wait its turn behind whatever the app is doing, and opening a
    /// microphone can take seconds (AirPods switching to their call mode).
    /// macOS switches off a tap that keeps it waiting, and the presses made
    /// meanwhile are lost: Fn does nothing, or a release is never seen.
    private func installTap() -> Bool {
        guard tap == nil else { return true }
        let mask: CGEventMask = (1 << CGEventType.keyDown.rawValue)
            | (1 << CGEventType.keyUp.rawValue)
            | (1 << CGEventType.flagsChanged.rawValue)
        let callback: CGEventTapCallBack = { _, type, event, refcon in
            guard let refcon else { return Unmanaged.passUnretained(event) }
            return Unmanaged<HotkeyMonitor>.fromOpaque(refcon).takeUnretainedValue().tapped(type, event)
        }
        guard let port = CGEvent.tapCreate(
            tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap,
            eventsOfInterest: mask, callback: callback, userInfo: Unmanaged.passUnretained(self).toOpaque()
        ) else { return false }
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, port, 0)
        tap = port
        tapSource = source
        refreshTapView()
        let thread = Thread { [weak self] in
            let loop = CFRunLoopGetCurrent()
            CFRunLoopAddSource(loop, source, .commonModes)
            CGEvent.tapEnable(tap: port, enable: true)
            Log.info("Hotkey tap listening on \(Thread.isMainThread ? "the main thread" : "its own thread")")
            DispatchQueue.main.async { self?.tapLoop = loop }
            CFRunLoopRun()
        }
        thread.name = "com.fnspeak.hotkey-tap"
        thread.qualityOfService = .userInteractive
        thread.start()
        return true
    }

    /// Runs on the tap's thread: decide whether the event is ours to keep,
    /// hand it to the main thread, and return at once.
    private func tapped(_ type: CGEventType, _ event: CGEvent) -> Unmanaged<CGEvent>? {
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            Log.error("Hotkey tap was switched off by macOS (\(type == .tapDisabledByTimeout ? "too slow" : "by input")); switching it back on")
            if let tap { CGEvent.tapEnable(tap: tap, enable: true) }
            return Unmanaged.passUnretained(event)
        }
        guard !Self.isSuspended, let key = Key(type, event) else { return Unmanaged.passUnretained(event) }
        let view = viewLock.withLock { tapView }
        let mods = key.flags.intersection(Hotkey.relevant)
        var consume = false
        switch key.kind {
        case .flags:
            break
        case .down:
            if key.keyCode == Self.escKeyCode && mods.isEmpty && view.escapeCancels && view.active {
                consume = true
            } else if !view.modifierOnly && key.keyCode == view.hotkeyCode && mods == view.hotkeyModifiers {
                tapComboDown = true
                consume = true
            }
        case .up:
            if !view.modifierOnly && key.keyCode == view.hotkeyCode {
                consume = tapComboDown
                tapComboDown = false
            }
        }
        DispatchQueue.main.async { [weak self] in self?.handle(key) }
        return consume ? nil : Unmanaged.passUnretained(event)
    }

    // MARK: - Events

    /// Main thread. Events arrive in order, possibly a while after they
    /// happened; `time` says when.
    private func handle(_ key: Key) {
        guard !Self.isSuspended else { return }
        switch key.kind {
        case .flags: handleFlags(key)
        case .down: handleKeyDown(key)
        case .up: handleKeyUp(key)
        }
    }

    private func handleFlags(_ key: Key) {
        let hotkey = prefs.hotkey
        if hotkey.isFn {
            switch Self.readFn(keyCode: key.keyCode, flags: key.flags, wasDown: triggerDown) {
            case .notFn:
                break
            case .unclear:
                logFn(key, "no fn flag on an Fn event, not treated as a press")
            case .down:
                sawFnFlags = true
                logFn(key, triggerDown ? "already down" : "press")
                setTrigger(true, at: key.time)
            case .up:
                sawFnFlags = true
                logFn(key, triggerDown ? "release" : "already up")
                setTrigger(false, at: key.time)
            }
        } else if hotkey.isModifierOnly {
            if key.keyCode == hotkey.keyCode {
                setTrigger(hotkey.isDown(in: key.flags), at: key.time)
            }
        } else if triggerDown {
            // Let go of the modifiers before the key: that ends the press too.
            let held = key.flags.intersection(Hotkey.relevant)
            if !held.isSuperset(of: hotkey.modifiers) { setTrigger(false, at: key.time) }
        }
    }

    private func handleKeyDown(_ key: Key) {
        let mods = key.flags.intersection(Hotkey.relevant)
        if key.keyCode == Self.escKeyCode && mods.isEmpty && prefs.escapeCancels && active {
            return cancel()
        }
        if key.keyCode == Self.zKeyCode && mods == [.control, .option] {
            onSwapToRaw?()
            return
        }

        let hotkey = prefs.hotkey
        if Self.isFnKeyCode(key.keyCode, hotkey: hotkey) {
            if !sawFnFlags && !key.isRepeat {
                logFn(key, "no flags change seen for Fn yet, using the key down as the press")
                setTrigger(true, at: key.time)
            } else {
                logFn(key, "ignored, the flags change is the press")
            }
            return
        }
        if hotkey.isModifierOnly {
            // Fn+arrow and the like: the key was a modifier, not a dictation.
            // Only right after the press, though. A key tapped well into a
            // dictation (space, to move off the last sentence) is typing,
            // and the dictation carries on. The recording stops at once, so
            // the pill never says Listening over a press that will be dropped.
            if triggerDown && !handsFree && active && style != .toggle && Self.makesShortcut(keyCode: key.keyCode, hotkey: hotkey)
                && Self.isShortcut(keyAt: key.time, pressedAt: pressedAt) {
                usedAsModifier = true
                cancel()
            }
            return
        }
        guard key.keyCode == hotkey.keyCode, mods == hotkey.modifiers else { return }
        if !key.isRepeat { setTrigger(true, at: key.time) }
    }

    private func handleKeyUp(_ key: Key) {
        let hotkey = prefs.hotkey
        if Self.isFnKeyCode(key.keyCode, hotkey: hotkey) {
            if !sawFnFlags {
                logFn(key, "no flags change seen for Fn yet, using the key up as the release")
                setTrigger(false, at: key.time)
            } else {
                logFn(key, "ignored, the flags change is the release")
            }
            return
        }
        guard !hotkey.isModifierOnly, key.keyCode == hotkey.keyCode else { return }
        setTrigger(false, at: key.time)
    }

    // MARK: - Trigger

    private func setTrigger(_ down: Bool, at time: TimeInterval) {
        guard down != triggerDown else { return }
        triggerDown = down
        down ? pressed(at: time) : released(at: time)
    }

    private func pressed(at time: TimeInterval) {
        usedAsModifier = false
        ignoreUntilRelease = false
        if startedElsewhere {
            startedElsewhere = false
            ignoreUntilRelease = true
            return finish()
        }
        switch style {
        case .toggle:
            active ? finish() : begin()
        case .hold:
            pressedAt = time
            begin()
        case .both:
            if handsFree {
                finish()
            } else if awaitingSecondTap {
                // Double-tap: recording is already running from the first tap.
                awaitingSecondTap = false
                tapTimer?.invalidate()
                handsFree = true
                Log.debug("Hotkey: double-tap, hands-free")
                onHandsFree?()
            } else {
                pressedAt = time
                begin()
            }
        }
    }

    private func released(at time: TimeInterval) {
        if ignoreUntilRelease {
            ignoreUntilRelease = false
            return
        }
        guard active else { return }
        switch style {
        case .toggle:
            return
        case .hold:
            usedAsModifier ? cancel() : finish()
        case .both:
            if handsFree { return }
            if usedAsModifier {
                cancel()
            } else if time - pressedAt >= tapMax {
                finish()
            } else {
                // A quick tap: wait to see whether it's the first half of a double-tap.
                awaitingSecondTap = true
                tapTimer?.invalidate()
                tapTimer = Timer.scheduledTimer(withTimeInterval: doubleTapWindow, repeats: false) { [weak self] _ in
                    guard let self, self.awaitingSecondTap else { return }
                    self.cancel()
                }
            }
        }
    }

    private func begin() {
        if onStart?() == true {
            active = true
        } else {
            Log.info("Hotkey: press seen, dictation didn't start (paused, an excluded app, or no microphone)")
            ignoreUntilRelease = true
        }
    }

    private func finish() {
        active = false
        handsFree = false
        onFinish?()
    }

    private func cancel() {
        recordingEnded()
        onCancel?()
    }
}
