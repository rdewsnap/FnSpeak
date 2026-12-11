// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices
import Carbon
import Combine

/// Watches the dictation hotkey (Fn by default, see `Hotkey`) and hands its
/// events to a `HotkeyTrigger`, which decides what a press does.
///
/// Events come from an event tap when Accessibility is granted, which lets
/// the hotkey and Esc be consumed instead of reaching the frontmost app.
/// Without it, plain NSEvent monitors still observe them.
final class HotkeyMonitor {
    /// Return false if recording didn't start (paused, excluded app, no mic).
    var onStart: (() -> Bool)? {
        get { trigger.onStart }
        set {
            trigger.onStart = newValue.map { start in
                { [weak self] in
                    if let self { self.ahead.follow(self.trigger, starting: true) }
                    return start()
                }
            }
        }
    }
    /// With when the key that ended it went, in seconds since boot; nil when
    /// no key did.
    var onFinish: ((TimeInterval?) -> Void)? {
        get { trigger.onFinish }
        set { trigger.onFinish = newValue }
    }
    var onCancel: (() -> Void)? {
        get { trigger.onCancel }
        set { trigger.onCancel = newValue }
    }
    /// A double-tap switched a running recording to hands-free.
    var onHandsFree: (() -> Void)? {
        get { trigger.onHandsFree }
        set { trigger.onHandsFree = newValue }
    }
    /// ⌃⌥Z: swap the last dictation for its raw transcript.
    var onSwapToRaw: (() -> Void)? {
        get { trigger.onSwapToRaw }
        set { trigger.onSwapToRaw = newValue }
    }
    /// Why the last `onStart` said no, for the log.
    var whyNotStarted: (() -> String)? {
        get { trigger.whyNotStarted }
        set { trigger.whyNotStarted = newValue }
    }

    /// The key that ends the recording has been seen, ahead of `onFinish`, or
    /// (nil) it wasn't that after all. Any thread. Needs the event tap: an
    /// Fn read only from HID, or keys watched with monitors, come on the
    /// main thread like everything else.
    var onEndSeen: ((TimeInterval?) -> Void)? {
        get { ahead.onEnd }
        set { ahead.onEnd = newValue }
    }

    /// Call `onEndSeen` again if the end has been seen.
    func reportEndSeen() { ahead.report() }

    /// Set while the shortcut recorder is capturing keys.
    static var isSuspended = false

    private let prefs = Preferences.shared
    private let trigger = HotkeyTrigger()
    private let ahead = HotkeyLookahead()
    private var environment = HotkeyEnvironmentLog()
    private var monitors: [Any] = []
    private var tap: CFMachPort?
    private var tapSource: CFRunLoopSource?
    /// The run loop of the tap's own thread.
    private var tapLoop: CFRunLoop?
    private var prefsWatch: AnyCancellable?
    private var upgradeTimer: Timer?
    private var sleepWatch: Any?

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

    func start() {
        trigger.onActiveChange = { [weak self] _ in
            guard let self else { return }
            self.refreshTapView()
            self.ahead.follow(self.trigger)
        }
        // Looked at once the event has been handled, never ahead of it.
        trigger.onHotkeyEvent = { [weak self] press in
            DispatchQueue.main.async { self?.checkEnvironment(press: press) }
        }
        // The tap's thread works from a copy of the settings it needs.
        prefsWatch = prefs.objectWillChange.receive(on: DispatchQueue.main).sink { [weak self] in
            guard let self else { return }
            self.refreshTapView()
            // A hotkey change ends a press of the old one at once.
            self.syncTrigger()
            FnHIDListener.shared.use("hotkey", self.prefs.hotkey.isFn)
            self.checkEnvironment(press: false, settingsChanged: true)
        }
        FnHIDListener.shared.onFn = { [weak self] report in
            guard let self else { return }
            self.syncTrigger()
            self.trigger.handleHIDFn(down: report.down, at: report.time, page: report.page, usage: report.usage,
                                     vendor: report.vendor, product: report.product)
            self.ahead.follow(self.trigger)
        }
        FnHIDListener.shared.onLost = { [weak self] why in self?.trigger.fnLost(why) }
        FnHIDListener.shared.use("hotkey", prefs.hotkey.isFn)
        sleepWatch = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            self?.trigger.fnLost("the Mac went to sleep")
        }
        checkEnvironment(press: false)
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
    func recordingStartedElsewhere() { trigger.recordingStartedElsewhere() }

    /// The recording ended some way other than the hotkey (auto-stop, a menu action).
    func recordingEnded() { trigger.recordingEnded() }

    // MARK: - Event sources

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
                           escapeCancels: prefs.escapeCancels, active: trigger.active)
        viewLock.withLock { tapView = view }
    }

    private func installMonitors() {
        guard monitors.isEmpty else { return }
        Log.info("Hotkey: no event tap (Accessibility is off), watching keys with event monitors")
        let handler: (NSEvent) -> Void = { [weak self] in
            if let key = HotkeyEvent($0) { self?.handle(key) }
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
        guard let key = HotkeyEvent(type, event) else { return Unmanaged.passUnretained(event) }
        if Self.isSuspended {
            if key.kind == .flags { pass(key) }
            return Unmanaged.passUnretained(event)
        }
        let view = viewLock.withLock { tapView }
        let mods = key.flags.intersection(Hotkey.relevant)
        var consume = false
        switch key.kind {
        case .flags:
            break
        case .down:
            if key.keyCode == 53 && mods.isEmpty && view.escapeCancels && view.active {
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
        pass(key)
        return consume ? nil : Unmanaged.passUnretained(event)
    }

    /// The tap's thread: hand an event to the main one.
    private func pass(_ key: HotkeyEvent) {
        ahead.saw(key)
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.ahead.handling()
            self.handle(key)
        }
    }

    // MARK: - Events

    /// Main thread. Events arrive in order, possibly a while after they
    /// happened; `time` says when.
    private func handle(_ key: HotkeyEvent) {
        // Fn pressed into the shortcut recorder still shows this keyboard sends it.
        if FnKeyWatch.isFnEvent(key) { FnKeyWatch.shared.sawFn() }
        // The look-ahead saw this key too, and may have taken it for the end
        // of a recording. It wasn't: put it right before leaving.
        guard !Self.isSuspended else { return ahead.follow(trigger) }
        syncTrigger()
        trigger.handle(key)
        ahead.follow(trigger)
    }

    private func syncTrigger() {
        trigger.hotkey = prefs.hotkey
        trigger.style = HotkeyTrigger.Style(rawValue: prefs.triggerStyle) ?? .both
        trigger.escapeCancels = prefs.escapeCancels
    }

    // MARK: - What else is going on

    /// Secure input, the frontmost app at a press, and macOS's own use of
    /// the same shortcut: each logged once, then again only when it changes.
    /// macOS's shortcuts are read again at a press or when the hotkey
    /// changes, not for every modifier key or other setting. A lone modifier
    /// key can't clash with one.
    private func checkEnvironment(press: Bool, settingsChanged: Bool = false) {
        let hotkey = prefs.hotkey
        if hotkey.isModifierOnly {
            shortcutCache = "none (a lone modifier key)"
        } else if press || shortcutCache == nil || (settingsChanged && hotkey != shortcutHotkey) {
            shortcutCache = SymbolicHotkeys.describe(for: hotkey)
        }
        shortcutHotkey = hotkey
        let lines = environment.update(
            secureInput: SecureInput.describe(),
            frontmost: press ? (NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "unknown") : nil,
            shortcut: shortcutCache ?? "unknown",
            hotkeyName: hotkey.displayName,
            bound: HotkeyEnvironmentLog.bound(preset: prefs.hotkeyPreset, hotkey: hotkey, style: prefs.triggerStyle))
        lines.forEach { Log.info($0) }
    }

    private var shortcutCache: String?
    private var shortcutHotkey: Hotkey?
}

/// Whether some app has secure input on, which keeps key presses (though
/// not modifier keys) from every other app, FnSpeak's event tap included.
enum SecureInput {
    static var isOn: Bool { IsSecureEventInputEnabled() }

    /// The app holding it, if macOS says.
    static var holder: String? {
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any],
              let pid = session["kCGSSessionSecureInputPID"] as? Int32, pid > 0 else { return nil }
        return NSRunningApplication(processIdentifier: pid)?.bundleIdentifier ?? "process \(pid)"
    }

    static func describe() -> String {
        guard isOn else { return "off" }
        return "on" + (holder.map { ", held by \($0)" } ?? "")
    }
}

/// Logs the hotkey's surroundings only when they change, so one line says
/// it once per run.
struct HotkeyEnvironmentLog {
    private var secureInput: String?
    private var frontmost: String?
    private var shortcut: String?
    private var bound: String?

    /// Which hotkey is bound, in full, so a log always says what a press
    /// was made with.
    static func bound(preset: String, hotkey: Hotkey, style: String) -> String {
        "preset \(preset), \(hotkey.displayName), key code \(hotkey.keyCode), modifiers 0x\(String(hotkey.modifiers.rawValue, radix: 16)) (\(HotkeyTrigger.flagNames(hotkey.modifiers))), behaviour \(style)"
    }

    /// The lines to log for what changed since the last call. A nil
    /// `frontmost` means there was no press to look at it for.
    mutating func update(secureInput: String, frontmost: String?, shortcut: String, hotkeyName: String, bound: String) -> [String] {
        var lines: [String] = []
        if bound != self.bound {
            self.bound = bound
            lines.append("Hotkey bound: \(bound)")
        }
        if secureInput != self.secureInput {
            self.secureInput = secureInput
            lines.append("Hotkey: secure input is \(secureInput)\(secureInput == "off" ? "" : " (keys other than modifiers can't reach FnSpeak while it is)")")
        }
        if let frontmost, frontmost != self.frontmost {
            self.frontmost = frontmost
            lines.append("Hotkey: frontmost app at the press: \(frontmost)")
        }
        if shortcut != self.shortcut {
            self.shortcut = shortcut
            lines.append("Hotkey: \(hotkeyName); macOS shortcuts on the same keys: \(shortcut)")
        }
        return lines
    }
}
