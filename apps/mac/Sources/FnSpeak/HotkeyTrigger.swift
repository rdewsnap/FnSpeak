// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// A key event, cut down to what the hotkey logic needs, so it can be read
/// on the tap's thread, handled on the main one, and made up in tests.
struct HotkeyEvent {
    enum Kind { case flags, down, up }
    let kind: Kind
    /// Seen by the event tap, or by the NSEvent monitors. For the log.
    let fromTap: Bool
    let keyCode: UInt16
    let flags: NSEvent.ModifierFlags
    let isRepeat: Bool
    /// Seconds since boot, from the event itself.
    let time: TimeInterval

    init(_ kind: Kind, _ keyCode: UInt16, _ flags: NSEvent.ModifierFlags = [], at time: TimeInterval,
         isRepeat: Bool = false, fromTap: Bool = true) {
        self.kind = kind
        self.keyCode = keyCode
        self.flags = flags
        self.time = time
        self.isRepeat = isRepeat
        self.fromTap = fromTap
    }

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

/// What a press of the hotkey does: hold, toggle, double-tap, cancel. Kept
/// apart from the event tap so it can be driven by made-up events in tests.
/// Main thread only.
///
/// How a press behaves depends on the trigger style:
/// - hold: record while held, transcribe on release.
/// - toggle: press to start, press again to finish.
/// - both: hold to talk, or double-tap for hands-free and press again to finish.
///
/// A lone modifier key used as a modifier (Fn+arrow, Right ⌘+C) right after
/// it goes down cancels instead of dictating. Esc cancels a recording.
///
/// Some keyboards send a chord (⌃Space) for one key, often pressed and let
/// go by the keyboard itself within a few milliseconds whatever the finger
/// does. Such a press can't be held, so it acts as a toggle instead.
final class HotkeyTrigger {
    enum Style: String { case hold, toggle, both }

    var hotkey: Hotkey = .fn {
        didSet {
            // A held Fn won't send its release to a trigger that no longer
            // listens for Fn: end the press now.
            if oldValue.isFn && !hotkey.isFn { fnLost("the hotkey changed") }
        }
    }
    var style: Style = .both
    var escapeCancels = true

    /// Return false if recording didn't start (paused, excluded app, no mic).
    var onStart: (() -> Bool)?
    /// With when the key that ended it went, on the event's clock; nil when
    /// no key did (the Mac slept, the keyboard went away).
    var onFinish: ((TimeInterval?) -> Void)?
    var onCancel: (() -> Void)?
    /// A double-tap switched a running recording to hands-free.
    var onHandsFree: (() -> Void)?
    /// ⌃⌥Z: swap the last dictation for its raw transcript.
    var onSwapToRaw: (() -> Void)?
    /// Why the last `onStart` said no, for the log.
    var whyNotStarted: (() -> String)?
    /// Whether a recording this trigger started is running changed.
    var onActiveChange: ((Bool) -> Void)?
    /// A hotkey event worth a log line was seen (the monitor checks secure
    /// input and the like then). `press` is true for a press.
    var onHotkeyEvent: ((_ press: Bool) -> Void)?
    /// Runs `fire` after a delay, on the main thread. Tests fire it by hand.
    var schedule: (TimeInterval, @escaping () -> Void) -> Void = { delay, fire in
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: fire)
    }
    /// Where log lines go.
    var log: (String) -> Void = { Log.info($0) }
    /// The Globe key setting, for the Fn lines.
    var fnSetting: () -> String = { FnKeySetting.current.map(String.init) ?? "unknown" }

    /// Second tap must come within this long for a double-tap.
    static let doubleTapWindow: TimeInterval = 0.35
    /// A press shorter than this is a tap, not a hold.
    static let tapMax: TimeInterval = 0.25
    /// A key down this soon after the chord's modifiers went down came from
    /// one key: the keyboard sent both. A person pressing ⌃ then Space takes
    /// tens of milliseconds at the very least; a keyboard sends both in one
    /// report (0 ms) or in two back to back, one Bluetooth interval apart
    /// (7.5 to 15 ms usually). Unverified on a real keyboard of that kind.
    static let chordGap: TimeInterval = 0.025
    /// A chord let go this soon after it went down was let go by the
    /// keyboard, not the finger: people hold a key 60 ms or more.
    static let momentaryMax: TimeInterval = 0.05

    private static let zKeyCode: UInt16 = 6
    private static let escKeyCode: UInt16 = 53

    private(set) var triggerDown = false
    /// A recording started by this trigger is running.
    private(set) var active = false {
        didSet { if active != oldValue { onActiveChange?(active) } }
    }
    /// When the key went down, on the event's own clock (seconds since boot).
    /// Events can sit in the queue while the microphone starts, so the time
    /// they are handled says nothing about how long the key was held.
    private var pressedAt: TimeInterval = 0
    private(set) var handsFree = false
    /// The running recording was started from the pill, not by this trigger.
    private var startedElsewhere = false
    private(set) var awaitingSecondTap = false
    private var usedAsModifier = false
    /// The current press was refused or cancelled; ignore it until released.
    private var ignoreUntilRelease = false
    /// Bumped whenever the double-tap wait starts or ends, so a stale timer
    /// does nothing.
    private var tapTimerGeneration = 0

    /// Chord hotkeys: whether all of the hotkey's modifiers are held, and
    /// since when (the event's clock).
    private var chordModifiersHeld = false
    private var chordModifiersAt: TimeInterval?
    /// The current press came from one key sending the whole chord.
    private var pressIsOneKeyChord = false
    /// When the current press went down, whatever the style.
    private var pressTime: TimeInterval = 0

    /// A flagsChanged event for Fn has been seen this run. Until one is,
    /// the Globe key's own key down and up stand in for it.
    private(set) var sawFnFlags = false
    private var fnLogsLeft = 40
    private var eventLog = LogBudget(first: 60, summaryEvery: 200)
    private var decisionLog = LogBudget(first: 60, summaryEvery: 100)
    /// The event clock of the last hotkey event logged.
    private var lastHotkeyEventAt: TimeInterval?
    /// When a modifier of a chord hotkey last went down, so a key down of
    /// the hotkey's key that arrives without its modifiers is still logged
    /// if it is part of the same press.
    private var lastHotkeyModifierAt: TimeInterval?

    init() {}

    /// A copy of `other` as it would be with its recording running, acting
    /// on nothing and logging nothing: to see what some events will do
    /// before they are handled.
    init(rehearsing other: HotkeyTrigger) {
        hotkey = other.hotkey
        style = other.style
        escapeCancels = other.escapeCancels
        triggerDown = other.triggerDown
        active = true
        pressedAt = other.pressedAt
        handsFree = other.handsFree
        startedElsewhere = other.startedElsewhere
        awaitingSecondTap = other.awaitingSecondTap
        usedAsModifier = other.usedAsModifier
        ignoreUntilRelease = other.ignoreUntilRelease
        chordModifiersHeld = other.chordModifiersHeld
        chordModifiersAt = other.chordModifiersAt
        pressIsOneKeyChord = other.pressIsOneKeyChord
        pressTime = other.pressTime
        sawFnFlags = other.sawFnFlags
        fnPaths = other.fnPaths
        schedule = { _, _ in }
        log = { _ in }
        fnSetting = { "" }
    }

    // MARK: - Pure rules

    /// Whether a press whose chord modifiers went down at `modifiersAt` and
    /// whose key went down at `keyAt` came from one key.
    static func cameAsOneKey(modifiersAt: TimeInterval?, keyAt: TimeInterval) -> Bool {
        guard let modifiersAt else { return false }
        let gap = keyAt - modifiersAt
        return gap >= 0 && gap <= chordGap
    }

    /// Whether a one-key chord press let go at `releasedAt` was let go by
    /// the keyboard rather than held.
    static func isMomentary(pressedAt: TimeInterval, releasedAt: TimeInterval) -> Bool {
        releasedAt - pressedAt <= momentaryMax
    }

    /// Whether an event is the hotkey's own key or one of its modifiers,
    /// so it may be logged. Other keys never are, and neither is the
    /// hotkey's key typed without its modifiers (Space, with ⌃Space as the
    /// hotkey), unless it is part of a hotkey press: the trigger is down,
    /// or a modifier of the chord went down just before.
    static func isLoggable(_ key: HotkeyEvent, hotkey: Hotkey, triggerDown: Bool,
                           lastModifierAt: TimeInterval?) -> Bool {
        if hotkey.isFn { return false } // Fn has lines of its own.
        if hotkey.isModifierOnly { return key.kind == .flags && key.keyCode == hotkey.keyCode }
        switch key.kind {
        case .flags:
            return isModifier(key.keyCode, of: hotkey)
        case .down, .up:
            guard key.keyCode == hotkey.keyCode else { return false }
            if key.flags.intersection(Hotkey.relevant) == hotkey.modifiers || triggerDown { return true }
            if let lastModifierAt, key.time - lastModifierAt >= 0, key.time - lastModifierAt < 0.05 { return true }
            return false
        }
    }

    /// Whether this modifier key's code sets one of the hotkey's modifiers.
    static func isModifier(_ keyCode: UInt16, of hotkey: Hotkey) -> Bool {
        guard let flag = Hotkey(keyCode: keyCode, modifiers: []).modifierFlag, !hotkey.isModifierOnly else { return false }
        return hotkey.modifiers.contains(flag)
    }

    // MARK: - Outside events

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
        stopWaitingForSecondTap()
        if triggerDown { ignoreUntilRelease = true }
    }

    // MARK: - Events

    /// Events arrive in order, possibly a while after they happened; `time` says when.
    func handle(_ key: HotkeyEvent) {
        noteChordModifiers(key)
        if Self.isLoggable(key, hotkey: hotkey, triggerDown: triggerDown, lastModifierAt: lastHotkeyModifierAt) {
            logEvent(key)
        }
        switch key.kind {
        case .flags: handleFlags(key)
        case .down: handleKeyDown(key)
        case .up: handleKeyUp(key)
        }
    }

    private func handleFlags(_ key: HotkeyEvent) {
        if hotkey.isFn {
            switch HotkeyMonitor.readFn(keyCode: key.keyCode, flags: key.flags, wasDown: triggerDown) {
            case .notFn:
                break
            case .unclear:
                logFn(key, "no fn flag on an Fn event, not treated as a press")
            case .down:
                sawFnFlags = true
                logFn(key, triggerDown ? "already down" : "press")
                fnReport(.flag, down: true, at: key.time)
            case .up:
                sawFnFlags = true
                logFn(key, triggerDown ? "release" : "already up")
                fnReport(.flag, down: false, at: key.time)
            }
        } else if hotkey.isModifierOnly {
            if key.keyCode == hotkey.keyCode {
                setTrigger(hotkey.isDown(in: key.flags), at: key.time)
            }
        } else if triggerDown {
            // Let go of the modifiers before the key: that ends the press too.
            let held = key.flags.intersection(Hotkey.relevant)
            if !held.isSuperset(of: hotkey.modifiers) {
                decide("modifier let go before the key, that ends the press")
                setTrigger(false, at: key.time)
            }
        }
    }

    private func handleKeyDown(_ key: HotkeyEvent) {
        let mods = key.flags.intersection(Hotkey.relevant)
        if key.keyCode == Self.escKeyCode && mods.isEmpty && escapeCancels && active {
            decide("Esc, cancelled")
            return cancel()
        }
        if key.keyCode == Self.zKeyCode && mods == [.control, .option] {
            onSwapToRaw?()
            return
        }

        if HotkeyMonitor.isFnKeyCode(key.keyCode, hotkey: hotkey) {
            if !sawFnFlags && !key.isRepeat {
                logFn(key, "no flags change seen for Fn yet, using the key down as the press")
                fnReport(.flag, down: true, at: key.time)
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
            if triggerDown && !handsFree && active && style != .toggle && HotkeyMonitor.makesShortcut(keyCode: key.keyCode, hotkey: hotkey)
                && HotkeyMonitor.isShortcut(keyAt: key.time, pressedAt: pressedAt) && !isSamePhysicalKey(key) {
                usedAsModifier = true
                decide("another key went down \(ms(key.time - pressedAt)) ms into the press: used as a modifier, cancelled")
                cancel()
            }
            return
        }
        guard key.keyCode == hotkey.keyCode, mods == hotkey.modifiers else { return }
        if key.isRepeat { return }
        if triggerDown {
            // A fresh key down while the last press never saw its key up:
            // the up was lost (the tap was switched off, another app took
            // it). Without this the hotkey would stay down and the next
            // press would only end the old one.
            decide("key down while the last press is still down, its key up was missed: ending that press first")
            setTrigger(false, at: key.time)
        }
        setTrigger(true, at: key.time)
    }

    private func handleKeyUp(_ key: HotkeyEvent) {
        if HotkeyMonitor.isFnKeyCode(key.keyCode, hotkey: hotkey) {
            if !sawFnFlags {
                logFn(key, "no flags change seen for Fn yet, using the key up as the release")
                fnReport(.flag, down: false, at: key.time)
            } else {
                logFn(key, "ignored, the flags change is the release")
            }
            return
        }
        guard !hotkey.isModifierOnly, key.keyCode == hotkey.keyCode else { return }
        setTrigger(false, at: key.time)
    }

    // MARK: - Fn from two paths

    /// Fn reports from the flag path and from HID, joined into one press.
    private var fnPaths = FnPaths()
    private var hidLogsLeft = 40

    /// The keyboard's HID values say the Fn / Globe usage went down or up.
    /// Only acted on with Fn as the hotkey.
    func handleHIDFn(down: Bool, at time: TimeInterval, page: UInt32, usage: UInt32, vendor: Int, product: Int) {
        guard hotkey.isFn else { return }
        // While the recorder listens a new press is its, but the release of
        // a press made before it opened still ends that press.
        if HotkeyMonitor.isSuspended && down { return }
        let outcome = fnPaths.report(.hid, down: down, at: time)
        if hidLogsLeft > 0 {
            hidLogsLeft -= 1
            let what: String
            switch outcome {
            case .press: what = "press"
            case .release: what = "release"
            case .none: what = down ? "already down (the Fn flag got there first)" : "already up"
            }
            log("Fn key: HID saw page 0x\(String(page, radix: 16)) usage 0x\(String(usage, radix: 16)) \(down ? "down" : "up") from vendor \(vendor) product \(product): \(what)\(hidLogsLeft == 0 ? " (no more of these this run)" : "")")
        }
        apply(outcome, at: time)
    }

    /// Fn's release will never come (its keyboard went away, the listener
    /// stopped, the Mac slept, the hotkey changed). A recording held open
    /// by it finishes as if released; hands-free carries on.
    func fnLost(_ why: String) {
        guard fnPaths.down else { return }
        fnPaths.reset()
        decide("Fn released because \(why)")
        guard triggerDown else { return }
        triggerDown = false
        if ignoreUntilRelease {
            ignoreUntilRelease = false
            return
        }
        stopWaitingForSecondTap()
        if active && !handsFree && style != .toggle { finish(at: nil) }
    }

    private func fnReport(_ path: FnPath, down: Bool, at time: TimeInterval) {
        apply(fnPaths.report(path, down: down, at: time), at: time)
    }

    private func apply(_ outcome: FnPaths.Outcome, at time: TimeInterval) {
        switch outcome {
        case .press: setTrigger(true, at: time)
        case .release: setTrigger(false, at: time)
        case .none: break
        }
    }

    /// ⌃Space arriving with an Fn press read from HID, within a few
    /// milliseconds, is the same physical key (a keyboard that sends ⌃Space
    /// alongside its Fn usage), not Fn used as a modifier. Only ⌃Space:
    /// Fn+arrow or Fn+Delete pressed quickly on an Apple keyboard, seen by
    /// HID first, still counts as Fn used as a modifier.
    private func isSamePhysicalKey(_ key: HotkeyEvent) -> Bool {
        hotkey.isFn && fnPaths.pressedBy == .hid && key.keyCode == 49 && key.flags.contains(.control)
            && abs(key.time - pressTime) <= Self.momentaryMax
    }

    /// Keeps track of when a chord hotkey's modifiers went down, to tell a
    /// keyboard-made chord from a person pressing ⌃ then Space.
    private func noteChordModifiers(_ key: HotkeyEvent) {
        guard key.kind == .flags, !hotkey.isModifierOnly, !hotkey.modifiers.isEmpty else { return }
        let held = key.flags.intersection(Hotkey.relevant).isSuperset(of: hotkey.modifiers)
        if held && !chordModifiersHeld { chordModifiersAt = key.time }
        if !held { chordModifiersAt = nil }
        chordModifiersHeld = held
        if Self.isModifier(key.keyCode, of: hotkey) { lastHotkeyModifierAt = key.time }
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
        pressTime = time
        pressIsOneKeyChord = !hotkey.isModifierOnly && Self.cameAsOneKey(modifiersAt: chordModifiersAt, keyAt: time)
        // After the press has been acted on: nothing slows the microphone.
        defer { onHotkeyEvent?(true) }
        if pressIsOneKeyChord, let at = chordModifiersAt {
            decide("the chord came from one key (key \(ms(time - at)) ms after its modifiers)")
        }
        if startedElsewhere {
            startedElsewhere = false
            ignoreUntilRelease = true
            decide("press finishes the recording started elsewhere")
            return finish(at: time)
        }
        switch style {
        case .toggle:
            if active {
                decide("press, finishing (press to start, press to stop)")
                finish(at: time)
            } else {
                decide("press accepted, starting (press to start, press to stop)")
                begin()
            }
        case .hold:
            if handsFree {
                // Only a one-key chord the keyboard let go of puts hold
                // style hands-free: this is its second press.
                decide("press, finishing the recording the last press started")
                finish(at: time)
            } else {
                pressedAt = time
                decide("press accepted, starting (hold to talk)")
                begin()
            }
        case .both:
            if handsFree {
                decide("press, finishing the hands-free recording")
                finish(at: time)
            } else if awaitingSecondTap {
                // Double-tap: recording is already running from the first tap.
                stopWaitingForSecondTap()
                handsFree = true
                decide("double-tap, hands-free")
                onHandsFree?()
            } else {
                pressedAt = time
                decide("press accepted, starting (hold, or double-tap for hands-free)")
                begin()
            }
        }
    }

    private func released(at time: TimeInterval) {
        let held = ms(time - pressTime)
        if ignoreUntilRelease {
            ignoreUntilRelease = false
            decide("release after \(held) ms ignored, that press was refused, cancelled or already used")
            return
        }
        guard active else {
            decide("release after \(held) ms, no recording running")
            return
        }
        switch style {
        case .toggle:
            decide("release after \(held) ms, the recording carries on (press to start, press to stop)")
            return
        case .hold, .both:
            if handsFree {
                decide("release after \(held) ms, hands-free carries on")
                return
            }
            if usedAsModifier {
                decide("release after \(held) ms of a press used as a modifier, cancelled")
                return cancel()
            }
            if pressIsOneKeyChord && Self.isMomentary(pressedAt: pressTime, releasedAt: time) {
                // The keyboard let go of the chord itself: holding can't
                // work, so this press turned dictation on and the next
                // turns it off.
                stopWaitingForSecondTap()
                handsFree = true
                decide("released after \(held) ms by the keyboard itself (a one-key chord): treated as a tap, recording until the next press")
                onHandsFree?()
                return
            }
            if style == .hold {
                decide("release after \(held) ms, finishing")
                return finish(at: time)
            }
            if time - pressedAt >= Self.tapMax {
                decide("release after \(held) ms, finishing")
                finish(at: time)
            } else {
                // A quick tap: wait to see whether it's the first half of a double-tap.
                decide("release after \(held) ms, a quick tap: waiting \(ms(Self.doubleTapWindow)) ms for a second tap")
                awaitingSecondTap = true
                tapTimerGeneration += 1
                let generation = tapTimerGeneration
                schedule(Self.doubleTapWindow) { [weak self] in
                    guard let self, self.awaitingSecondTap, self.tapTimerGeneration == generation else { return }
                    self.decide("no second tap, cancelled")
                    self.cancel()
                }
            }
        }
    }

    private func stopWaitingForSecondTap() {
        awaitingSecondTap = false
        tapTimerGeneration += 1
    }

    private func begin() {
        if onStart?() == true {
            active = true
        } else {
            let why = whyNotStarted?() ?? "paused, an excluded app, or no microphone"
            decide("press seen, dictation didn't start (\(why))")
            ignoreUntilRelease = true
        }
    }

    private func finish(at time: TimeInterval?) {
        active = false
        handsFree = false
        onFinish?(time)
    }

    private func cancel() {
        recordingEnded()
        onCancel?()
    }

    // MARK: - Log

    private func ms(_ seconds: TimeInterval) -> Int { Int((seconds * 1000).rounded()) }

    /// One line per decision, numbers only.
    private func decide(_ what: String) {
        switch decisionLog.take() {
        case .write: log("Hotkey: \(what)\(decisionLog.left == 0 ? " (no more of these this run, a count every \(decisionLog.summaryEvery))" : "")")
        case .summary(let n): log("Hotkey: \(n) more decisions not logged")
        case .skip: break
        }
    }

    /// One line per event of the hotkey's own key or its modifiers. Never
    /// any other key.
    private func logEvent(_ key: HotkeyEvent) {
        if eventLog.left > 0 { onHotkeyEvent?(false) }
        let since = lastHotkeyEventAt.map { "\(ms(key.time - $0)) ms since the last" } ?? "first this run"
        lastHotkeyEventAt = key.time
        switch eventLog.take() {
        case .write:
            log("Hotkey key: \(Self.describe(key)), \(since)\(eventLog.left == 0 ? " (no more of these this run, a count every \(eventLog.summaryEvery))" : "")")
        case .summary(let n):
            log("Hotkey key: \(n) more hotkey key events not logged")
        case .skip:
            break
        }
    }

    /// The event as numbers: which path saw it, what kind, key code, the
    /// raw modifier bits and their names, and whether it was a repeat.
    static func describe(_ key: HotkeyEvent) -> String {
        let kind: String
        switch key.kind {
        case .flags: kind = "flags change"
        case .down: kind = "key down"
        case .up: kind = "key up"
        }
        let raw = String(key.flags.rawValue & 0xFFFF_FFFF, radix: 16)
        return "\(key.fromTap ? "tap" : "monitor") saw \(kind) code \(key.keyCode), flags 0x\(raw) (\(flagNames(key.flags))), repeat \(key.isRepeat ? "yes" : "no")"
    }

    static func flagNames(_ flags: NSEvent.ModifierFlags) -> String {
        let names = [(NSEvent.ModifierFlags.control, "control"), (.option, "option"), (.shift, "shift"),
                     (.command, "command"), (.function, "fn"), (.capsLock, "caps lock")]
            .filter { flags.contains($0.0) }.map(\.1)
        return names.isEmpty ? "none" : names.joined(separator: " ")
    }

    /// One line per Fn event, so a report from a Mac we can't test on says
    /// which path saw the key and what was made of it. Never other keys.
    private func logFn(_ key: HotkeyEvent, _ outcome: String) {
        guard fnLogsLeft > 0 else { return }
        onHotkeyEvent?(false)
        fnLogsLeft -= 1
        let kind: String
        switch key.kind {
        case .flags: kind = "flags change"
        case .down: kind = "key down"
        case .up: kind = "key up"
        }
        log("Fn key: \(key.fromTap ? "tap" : "monitor") saw \(kind) code \(key.keyCode), fn flag \(key.flags.contains(.function) ? "on" : "off"), Globe setting \(fnSetting()): \(outcome)\(fnLogsLeft == 0 ? " (no more of these this run)" : "")")
    }
}

/// A cap on a kind of log line: the first few are written, then only a
/// count now and then, so a busy key can't flood the log.
struct LogBudget {
    enum Verdict: Equatable { case write, summary(Int), skip }
    private(set) var left: Int
    let summaryEvery: Int
    private var skipped = 0

    init(first: Int, summaryEvery: Int) {
        left = first
        self.summaryEvery = summaryEvery
    }

    mutating func take() -> Verdict {
        if left > 0 {
            left -= 1
            return .write
        }
        skipped += 1
        if skipped % summaryEvery == 0 { return .summary(summaryEvery) }
        return .skip
    }
}
