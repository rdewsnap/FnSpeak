// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import IOKit
import IOKit.hid

/// Whether this Mac has sent FnSpeak the Fn key at all this run. Some
/// keyboards never send it (a third-party keyboard's Globe key can send
/// ⌃Space instead), and then the Fn hotkey can't work whatever FnSpeak does.
final class FnKeyWatch: ObservableObject {
    static let shared = FnKeyWatch()

    /// Kept across launches, one per path: a Mac whose keyboard has sent
    /// Fn once isn't told it doesn't.
    @Published private(set) var seenByFlag = UserDefaults.standard.bool(forKey: FnKeyWatch.flagKey)
    @Published private(set) var seenByHID = UserDefaults.standard.bool(forKey: FnKeyWatch.hidKey)

    var fnSeen: Bool { seenByFlag || seenByHID }

    private static let flagKey = "fnKeySeen"
    private static let hidKey = "fnKeySeenHID"

    func sawFn(_ path: FnPath = .flag) {
        switch path {
        case .flag:
            guard !seenByFlag else { return }
            seenByFlag = true
            UserDefaults.standard.set(true, forKey: Self.flagKey)
        case .hid:
            guard !seenByHID else { return }
            seenByHID = true
            UserDefaults.standard.set(true, forKey: Self.hidKey)
        }
        Log.info("Fn key: first seen on this Mac by the \(path == .flag ? "Fn flag in the event tap" : "keyboard's HID values")")
    }

    /// For the report: by which paths Fn has been seen.
    var seenText: String {
        switch (seenByFlag, seenByHID) {
        case (true, true): return "yes, by the Fn flag and by HID"
        case (true, false): return "yes, by the Fn flag only"
        case (false, true): return "yes, by HID only (macOS doesn't make it a modifier for this keyboard)"
        case (false, false): return "no, by neither the Fn flag nor HID"
        }
    }

    /// What the hotkey picker says about Fn.
    enum Notice: Equatable {
        case none
        /// Both paths have had their chance and seen nothing.
        case missing
        /// The flag path saw nothing and HID can't be read without Input Monitoring.
        case needsInputMonitoring(InputMonitoring.Status)
    }

    static func notice(warn: Bool, hidRunning: Bool, inputMonitoring: InputMonitoring.Status) -> Notice {
        guard warn else { return .none }
        if hidRunning || inputMonitoring == .allowed { return .missing }
        return .needsInputMonitoring(inputMonitoring)
    }

    /// How long after a key that wasn't Fn the hotkey picker says Fn hasn't
    /// been seen: long enough for a slow second try.
    static let afterKeyDelay: TimeInterval = 3

    /// Whether an event is the Fn key (or a Globe key that sets the Fn flag).
    static func isFnEvent(_ key: HotkeyEvent) -> Bool {
        switch key.kind {
        case .flags:
            return HotkeyMonitor.readFn(keyCode: key.keyCode, flags: key.flags, wasDown: false) == .down
        case .down, .up:
            return HotkeyMonitor.fnKeyCodes.contains(key.keyCode)
        }
    }

    /// Whether an event looks like a try at the hotkey that wasn't Fn: a
    /// key down, not a repeat and not a ⌘ shortcut (⌘W, ⌘Tab). A modifier
    /// on its own doesn't count. A Globe key that sends ⌃Space does.
    static func isOtherKeyPress(_ key: HotkeyEvent) -> Bool {
        guard key.kind == .down, !key.isRepeat, !isFnEvent(key) else { return false }
        return !key.flags.contains(.command)
    }

    /// Whether to say Fn hasn't been seen: Fn is the hotkey, no Fn event has
    /// come, and either a key was pressed a few seconds ago, or (where a
    /// press is expected, like the try-it box) nothing at all has come for
    /// `fallback` seconds since the view opened.
    static func shouldWarn(hotkeyIsFn: Bool, fnSeen: Bool, firstKeyAt: Date?, openedAt: Date,
                           fallback: TimeInterval?, now: Date) -> Bool {
        guard hotkeyIsFn, !fnSeen else { return false }
        if let firstKeyAt, now.timeIntervalSince(firstKeyAt) >= afterKeyDelay { return true }
        if let fallback, now.timeIntervalSince(openedAt) >= fallback { return true }
        return false
    }
}

/// A keyboard from the I/O Registry, read without opening it, so there is
/// no Input Monitoring prompt.
struct AttachedKeyboard: Equatable {
    let name: String
    let maker: String
    let transport: String
    let vendor: Int
    let product: Int
    /// What its HID report descriptor declares, if the registry has it.
    var descriptor: HIDDescriptorSummary? = nil

    /// Apple's own: they send Fn. 1452 is Apple's USB vendor id, 76 its
    /// Bluetooth one.
    var isApple: Bool { vendor == 1452 || vendor == 76 || maker.localizedCaseInsensitiveContains("Apple") }

    var summary: String { "\(name) by \(maker), \(transport), vendor \(vendor) product \(product)" }

    /// Only keyboards that aren't Apple's are attached. Then Fn may never
    /// arrive, so the picker suggests another key first. Never used to stop
    /// anyone choosing Fn.
    static func onlyThirdParty(_ keyboards: [AttachedKeyboard]) -> Bool {
        !keyboards.isEmpty && !keyboards.contains(where: \.isApple)
    }

    static func read() -> [AttachedKeyboard] {
        guard let matching = IOServiceMatching(kIOHIDDeviceKey) as NSMutableDictionary? else { return [] }
        matching[kIOHIDPrimaryUsagePageKey] = kHIDPage_GenericDesktop
        matching[kIOHIDPrimaryUsageKey] = kHIDUsage_GD_Keyboard
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, matching, &iterator) == KERN_SUCCESS else { return [] }
        defer { IOObjectRelease(iterator) }
        var found: [AttachedKeyboard] = []
        var service = IOIteratorNext(iterator)
        while service != 0 {
            func property(_ key: String) -> Any? {
                IORegistryEntryCreateCFProperty(service, key as CFString, kCFAllocatorDefault, 0)?.takeRetainedValue()
            }
            let keyboard = AttachedKeyboard(name: property(kIOHIDProductKey) as? String ?? "Unnamed",
                                            maker: property(kIOHIDManufacturerKey) as? String ?? "?",
                                            transport: property(kIOHIDTransportKey) as? String ?? "?",
                                            vendor: property(kIOHIDVendorIDKey) as? Int ?? 0,
                                            product: property(kIOHIDProductIDKey) as? Int ?? 0,
                                            descriptor: (property(kIOHIDReportDescriptorKey) as? Data).map { HIDDescriptorSummary.read([UInt8]($0)) })
            if !found.contains(keyboard) { found.append(keyboard) }
            IOObjectRelease(service)
            service = IOIteratorNext(iterator)
        }
        return found.sorted { $0.summary < $1.summary }
    }
}

/// The keys offered instead of Fn, best first.
enum FnFallback {
    /// Right ⌥ first when only other makers' keyboards are attached: most
    /// have a right Alt (⌥), and many compact ones no right Windows key (⌘).
    static func suggestions(onlyThirdParty: Bool) -> [HotkeyPreset] {
        onlyThirdParty ? [.rightOption, .rightCommand] : [.rightCommand, .rightOption]
    }

    /// The key a first run starts on: Right ⌥ when only other makers'
    /// keyboards are attached and Fn has never been seen, since their Fn
    /// rarely reaches the Mac (one tester's sent ⌃Space, tap only). Nil
    /// keeps what's there: a key already chosen is never changed.
    static func firstRunPreset(stored: String?, onlyThirdParty: Bool, fnSeen: Bool) -> HotkeyPreset? {
        stored == nil && onlyThirdParty && !fnSeen ? .rightOption : nil
    }

    /// The order of the key cards in onboarding: Fn last but one when it
    /// probably won't work.
    static func cardOrder(onlyThirdParty: Bool) -> [HotkeyPreset] {
        onlyThirdParty ? [.rightOption, .rightCommand, .fn, .controlSpace] : [.fn, .rightOption, .rightCommand, .controlSpace]
    }

    static let missingText = "FnSpeak hasn't seen the Fn key. Some keyboards don't send it to the Mac. Pick another key."
    static let needsInputMonitoringText = "FnSpeak hasn't seen the Fn key yet. On some keyboards it can only be read with Input Monitoring. Allow it, or pick another key."
    static let thirdPartyText = "This keyboard isn't an Apple one, and some keyboards don't send Fn to the Mac. If holding Fn does nothing, pick another key."
}
