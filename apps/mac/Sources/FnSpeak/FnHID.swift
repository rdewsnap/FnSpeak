// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import IOKit
import IOKit.hid

/// The HID usages a keyboard can send for its Fn or Globe key.
///
/// macOS turns Apple's vendor Fn usage into the Fn modifier flag only for
/// keyboards with an Apple vendor and product id, so a third-party keyboard
/// that sends the same usage never shows up as Fn in an event tap. Reading
/// the keyboard's HID values directly sees it anyway (this needs Input
/// Monitoring).
enum FnHIDUsage {
    /// kHIDPage_AppleVendorTopCase / kHIDUsage_AV_TopCase_KeyboardFn, what
    /// Apple keyboards send for Fn (AppleHIDUsageTables.h).
    static let topCasePage: UInt32 = 0xFF
    /// kHIDPage_AppleVendorKeyboard / kHIDUsage_AppleVendorKeyboard_Function.
    static let vendorKeyboardPage: UInt32 = 0xFF01
    static let fnUsage: UInt32 = 0x03
    /// Consumer page AC Next Keyboard Layout Select, Apple's Globe usage
    /// for accessories.
    static let consumerPage: UInt32 = 0x0C
    static let globeUsage: UInt32 = 0x29D

    /// The usages listened for. Everything else is dropped by IOKit before
    /// it reaches FnSpeak.
    static let matched: [(page: UInt32, usage: UInt32)] = [
        (topCasePage, fnUsage), (vendorKeyboardPage, fnUsage), (consumerPage, globeUsage),
    ]

    static func isFn(page: UInt32, usage: UInt32) -> Bool {
        matched.contains { $0.page == page && $0.usage == usage }
    }

    /// For the tester's raw HID log: whether an element may be written down
    /// at all. An allowlist: on the keyboard page only the eight modifiers
    /// (0xE0 to 0xE7), since every other usage there, international and
    /// keypad keys included, can say what was typed. Other pages may be.
    static func isLoggableRaw(page: UInt32, usage: UInt32) -> Bool {
        if page == 0x07 { return (0xE0...0xE7).contains(usage) }
        // A mouse or trackpad on the same Mac: its movement, wheel and
        // buttons said nothing about a key and used up the log's budget.
        if page == 0x01 { return !(0x30...0x38).contains(usage) }
        if page == 0x09 { return false }
        if page == consumerPage, usage == 0x238 { return false }
        return true
    }

    /// Whether the value may be written too, not just the page and usage.
    /// Only on Apple's two Fn pages and the consumer page: some keyboards
    /// report key codes as values on a vendor page.
    static func logsRawValue(page: UInt32) -> Bool {
        page == topCasePage || page == vendorKeyboardPage || page == consumerPage
    }
}

/// Where a report of the Fn key came from.
enum FnPath: String {
    /// The Fn modifier flag (or the Globe key's own key event) in the event tap.
    case flag
    /// The keyboard's HID values, read with Input Monitoring.
    case hid
}

/// Joins Fn reports from the event tap and from HID into one press, so an
/// Apple keyboard, which shows up on both, doesn't press twice. The first
/// down starts the press and the first up ends it; a down from the other
/// path that happened before the last release (it arrived late) is the same
/// press and is dropped.
struct FnPaths {
    enum Outcome: Equatable { case press, release, none }

    /// Reports this close after a release, on the event clock, are echoes.
    static let echo: TimeInterval = 0.03

    private(set) var down = false
    private var releasedAt: TimeInterval?
    private var pressedAt: TimeInterval?
    /// The path that started the current press.
    private(set) var pressedBy: FnPath?

    mutating func report(_ path: FnPath, down isDown: Bool, at time: TimeInterval) -> Outcome {
        if isDown {
            if down { return .none }
            if let releasedAt, time < releasedAt + Self.echo { return .none }
            down = true
            pressedBy = path
            pressedAt = time
            return .press
        }
        guard down else { return .none }
        // An up from before this press went down belongs to the last one:
        // it was queued behind the other path. Both clocks are seconds
        // since boot (mach_absolute_time, which stops during sleep): HID
        // values' timestamps converted with the timebase, and the tap's
        // CGEvent and NSEvent timestamps.
        if let pressedAt, time < pressedAt { return .none }
        down = false
        releasedAt = time
        return .release
    }

    mutating func reset() {
        down = false
        pressedBy = nil
        pressedAt = nil
    }
}

/// Input Monitoring, which reading a keyboard's HID values needs.
enum InputMonitoring {
    enum Status: String { case allowed, denied, notAsked = "not asked" }

    static var status: Status {
        switch IOHIDCheckAccess(kIOHIDRequestTypeListenEvent) {
        case kIOHIDAccessTypeGranted: return .allowed
        case kIOHIDAccessTypeDenied: return .denied
        default: return .notAsked
        }
    }

    /// Asks macOS (the system prompt, the first time only). It can block,
    /// so it runs off the main thread.
    static func request(done: @escaping (Bool) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            let granted = IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)
            DispatchQueue.main.async { done(granted) }
        }
    }

    static func openSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent") {
            NSWorkspace.shared.open(url)
        }
    }
}

/// Reads the Fn / Globe usages straight from attached keyboards. Runs while
/// something needs it (Fn is the hotkey, the recorder is open) and Input
/// Monitoring is allowed. Main thread.
final class FnHIDListener {
    static let shared = FnHIDListener()

    /// IOReturn codes (IOKit's are macros Swift doesn't import).
    static let ioReturnError = Int32(bitPattern: 0xE000_02BC)
    static let ioReturnExclusiveAccess = Int32(bitPattern: 0xE000_02C5)
    static let ioReturnNotPermitted = Int32(bitPattern: 0xE000_02E2)

    /// Whether to keep listening after `IOHIDManagerOpen` returned this.
    /// It reports a single keyboard's failure (one another tool holds
    /// exclusively) for the whole manager, and the other keyboards are
    /// open and working. Only a refusal of the whole thing stops it.
    static func keepsListening(after result: IOReturn) -> Bool {
        result != ioReturnNotPermitted
    }

    /// How long to wait before trying again after `failures` refusals in a
    /// row; then nothing until a setting changes.
    static func retryDelay(afterFailures failures: Int) -> TimeInterval? {
        switch failures {
        case 1: return 1
        case 2: return 5
        case 3: return 30
        default: return nil
        }
    }

    init(notifications: NotificationCenter = .default) {
        // Input Monitoring is granted in System Settings: look again when
        // the user comes back.
        notifications.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: nil) { [weak self] _ in
            self?.refresh()
        }
    }

    /// Fn was down on a keyboard that went away, or the listener stopped
    /// mid-press: no release will come. Says why.
    var onLost: ((String) -> Void)?
    /// Keyboards whose Fn is down, by device.
    private var fnHeld: Set<Int> = []
    private(set) var refreshCount = 0
    private var failures = 0
    private var retryAt: TimeInterval?
    private var loggedOpenResults: Set<Int32> = []

    func track(fnDown: Bool, device: Int) {
        if fnDown { fnHeld.insert(device) } else { fnHeld.remove(device) }
    }

    func deviceRemoved(_ device: Int) {
        guard fnHeld.remove(device) != nil else { return }
        onLost?("the keyboard holding Fn went away")
    }

    func forgetHeldKeys(because why: String) {
        guard !fnHeld.isEmpty else { return }
        fnHeld.removeAll()
        onLost?(why)
    }

    /// An Fn usage went down or up. `time` is seconds since boot.
    struct Report {
        let down: Bool
        let time: TimeInterval
        let page: UInt32
        let usage: UInt32
        let vendor: Int
        let product: Int
    }

    /// The hotkey monitor's handler.
    var onFn: ((Report) -> Void)?
    /// The shortcut recorder's handler, while it is listening.
    var onRecorderFn: ((Report) -> Void)?

    private var manager: IOHIDManager?
    private var users: Set<String> = []
    private(set) var isRunning = false
    private var lastLoggedState: String?
    /// Tester builds: raw values are logged while this is above zero.
    private var rawLogUsers = 0
    private var rawLog = LogBudget(first: 200, summaryEvery: 500)
    private var lastRawAt: TimeInterval?

    /// Something needs (or no longer needs) the listener.
    func use(_ user: String, _ wanted: Bool) {
        if wanted { users.insert(user) } else { users.remove(user) }
        // A change of setting is worth another try after refusals.
        failures = 0
        retryAt = nil
        refresh()
    }

    /// Start or stop to match who needs it and whether it may run. Cheap;
    /// called again when permission may have changed.
    func refresh() {
        refreshCount += 1
        let want = !users.isEmpty
        guard want || isRunning else { return } // nothing to do, and nothing to ask macOS
        let access = InputMonitoring.status
        let waiting = retryAt.map { ProcessInfo.processInfo.systemUptime < $0 } ?? false
        if want && access == .allowed && !isRunning && !waiting { start() }
        if (!want || access != .allowed) && isRunning { stop() }
        let state = isRunning ? "running" : want ? "not running, Input Monitoring is \(access.rawValue)" : "off"
        if state != lastLoggedState {
            lastLoggedState = state
            Log.info("Fn HID listener: \(state)")
        }
    }

    private func start() {
        let manager = IOHIDManagerCreate(kCFAllocatorDefault, IOOptionBits(kIOHIDOptionsTypeNone))
        let devices: [[String: Any]] = [
            [kIOHIDDeviceUsagePageKey: kHIDPage_GenericDesktop, kIOHIDDeviceUsageKey: kHIDUsage_GD_Keyboard],
            [kIOHIDDeviceUsagePageKey: kHIDPage_Consumer, kIOHIDDeviceUsageKey: kHIDUsage_Csmr_ConsumerControl],
        ]
        IOHIDManagerSetDeviceMatchingMultiple(manager, devices as CFArray)
        let context = Unmanaged.passUnretained(self).toOpaque()
        IOHIDManagerRegisterInputValueCallback(manager, { context, _, _, value in
            guard let context else { return }
            Unmanaged<FnHIDListener>.fromOpaque(context).takeUnretainedValue().received(value)
        }, context)
        // IOKit sends no release for a key held on a keyboard that goes away.
        IOHIDManagerRegisterDeviceRemovalCallback(manager, { context, _, _, device in
            guard let context else { return }
            Unmanaged<FnHIDListener>.fromOpaque(context).takeUnretainedValue().deviceRemoved(FnHIDListener.id(device))
        }, context)
        IOHIDManagerScheduleWithRunLoop(manager, CFRunLoopGetMain(), CFRunLoopMode.defaultMode.rawValue)
        self.manager = manager
        applyValueMatching()
        let result = IOHIDManagerOpen(manager, IOOptionBits(kIOHIDOptionsTypeNone))
        let code = "0x" + String(UInt32(bitPattern: result), radix: 16)
        if Self.keepsListening(after: result) {
            if result != kIOReturnSuccess, loggedOpenResults.insert(result).inserted {
                Log.error("Fn HID listener: a keyboard didn't open (IOReturn \(code)); listening to the others")
            }
            failures = 0
            retryAt = nil
            isRunning = true
            return
        }
        failures += 1
        retryAt = Self.retryDelay(afterFailures: failures).map { ProcessInfo.processInfo.systemUptime + $0 } ?? .infinity
        if loggedOpenResults.insert(result).inserted {
            Log.error("Fn HID listener: macOS refused the keyboards (IOReturn \(code)); trying again later")
        }
        teardown()
    }

    private func stop() {
        forgetHeldKeys(because: "the Fn listener stopped")
        teardown()
        isRunning = false
    }

    static func id(_ device: IOHIDDevice) -> Int {
        Int(bitPattern: Unmanaged.passUnretained(device).toOpaque())
    }

    private func teardown() {
        guard let manager else { return }
        IOHIDManagerUnscheduleFromRunLoop(manager, CFRunLoopGetMain(), CFRunLoopMode.defaultMode.rawValue)
        IOHIDManagerClose(manager, IOOptionBits(kIOHIDOptionsTypeNone))
        self.manager = nil
    }

    /// Only the Fn usages reach FnSpeak, unless a tester build is logging
    /// raw values for a report.
    private func applyValueMatching() {
        guard let manager else { return }
        if rawLogUsers > 0 {
            IOHIDManagerSetInputValueMatchingMultiple(manager, nil)
        } else {
            let matching = FnHIDUsage.matched.map { [kIOHIDElementUsagePageKey: $0.page, kIOHIDElementUsageKey: $0.usage] as [String: Any] }
            IOHIDManagerSetInputValueMatchingMultiple(manager, matching as CFArray)
        }
    }

    // MARK: - Values

    private static let ticksPerSecond: Double = {
        var info = mach_timebase_info_data_t()
        mach_timebase_info(&info)
        return 1_000_000_000 * Double(info.denom) / Double(info.numer)
    }()

    private func received(_ value: IOHIDValue) {
        let element = IOHIDValueGetElement(value)
        let page = IOHIDElementGetUsagePage(element)
        let usage = IOHIDElementGetUsage(element)
        let isFn = FnHIDUsage.isFn(page: page, usage: usage)
        #if FNSPEAK_TESTER
        if rawLogUsers > 0 { logRaw(value, page: page, usage: usage) }
        #endif
        // Anything else is dropped here and never looked at.
        guard isFn else { return }
        let device = IOHIDElementGetDevice(element)
        let report = Report(down: IOHIDValueGetIntegerValue(value) != 0,
                            time: Double(IOHIDValueGetTimeStamp(value)) / Self.ticksPerSecond,
                            page: page, usage: usage,
                            vendor: Self.number(device, kIOHIDVendorIDKey), product: Self.number(device, kIOHIDProductIDKey))
        track(fnDown: report.down, device: Self.id(device))
        FnKeyWatch.shared.sawFn(.hid)
        onRecorderFn?(report)
        onFn?(report)
    }

    private static func number(_ device: IOHIDDevice, _ key: String) -> Int {
        (IOHIDDeviceGetProperty(device, key as CFString) as? NSNumber)?.intValue ?? 0
    }

    // MARK: - Tester: raw values for a report

    /// Tester builds: while the recorder is open or the "Fn hasn't been
    /// seen" notice shows, every keyboard HID value other than typing keys
    /// is logged as numbers, so one report says what the Fn key sends.
    func rawLogging(_ on: Bool) {
        #if FNSPEAK_TESTER
        rawLogUsers = max(0, rawLogUsers + (on ? 1 : -1))
        if on && rawLogUsers == 1 { Log.info("HID raw: logging keyboard values other than typing keys while the recorder or Fn notice is open") }
        applyValueMatching()
        #endif
    }

    #if FNSPEAK_TESTER
    private func logRaw(_ value: IOHIDValue, page: UInt32, usage: UInt32) {
        guard FnHIDUsage.isLoggableRaw(page: page, usage: usage) else { return }
        let time = Double(IOHIDValueGetTimeStamp(value)) / Self.ticksPerSecond
        let since = lastRawAt.map { "\(Int(((time - $0) * 1000).rounded())) ms since the last" } ?? "first"
        lastRawAt = time
        let device = IOHIDElementGetDevice(IOHIDValueGetElement(value))
        let shown = FnHIDUsage.logsRawValue(page: page) ? " value \(IOHIDValueGetIntegerValue(value))" : ""
        let line = "HID raw: page 0x\(String(page, radix: 16)) usage 0x\(String(usage, radix: 16))\(shown), device vendor \(Self.number(device, kIOHIDVendorIDKey)) product \(Self.number(device, kIOHIDProductIDKey)), \(since)"
        switch rawLog.take() {
        case .write: Log.info(line)
        case .summary(let n): Log.info("HID raw: \(n) more values not logged")
        case .skip: break
        }
    }
    #endif
}

/// What a keyboard's HID report descriptor declares, read from the I/O
/// Registry for the problem report: its usage pages, and whether it can
/// send Apple's Fn usage or the Globe usage at all.
struct HIDDescriptorSummary: Equatable {
    var pages: [UInt32] = []
    var appleFn = false
    var globe = false

    /// Walks the short items of a report descriptor. Usage pages are global;
    /// usages and usage ranges are local and count once a main item uses them.
    static func read(_ bytes: [UInt8]) -> HIDDescriptorSummary {
        var summary = HIDDescriptorSummary()
        var page: UInt32 = 0
        var usages: [UInt32] = [] // full 32-bit usages, page in the high half
        var minimum: UInt32?
        var maximum: UInt32?
        var i = 0
        func full(_ value: UInt32, _ size: Int) -> UInt32 { size == 4 ? value : (page << 16) | value }
        while i < bytes.count {
            let prefix = bytes[i]
            if prefix == 0xFE { // long item: skip it
                guard i + 2 < bytes.count else { break }
                i += 3 + Int(bytes[i + 1])
                continue
            }
            let size = [0, 1, 2, 4][Int(prefix & 0x03)]
            guard i + 1 + size <= bytes.count else { break }
            var value: UInt32 = 0
            for b in 0..<size { value |= UInt32(bytes[i + 1 + b]) << (8 * b) }
            switch prefix & 0xFC {
            case 0x04: // Usage Page
                page = value
                if !summary.pages.contains(value) { summary.pages.append(value) }
            case 0x08: usages.append(full(value, size))   // Usage
            case 0x18: minimum = full(value, size)        // Usage Minimum
            case 0x28: maximum = full(value, size)        // Usage Maximum
            case 0x80, 0x90, 0xB0, 0xA0: // Input, Output, Feature, Collection
                var all = usages
                if let minimum, let maximum, minimum <= maximum, maximum - minimum < 0x10000 {
                    let fnFull = (FnHIDUsage.topCasePage << 16) | FnHIDUsage.fnUsage
                    let vendorFull = (FnHIDUsage.vendorKeyboardPage << 16) | FnHIDUsage.fnUsage
                    let globeFull = (FnHIDUsage.consumerPage << 16) | FnHIDUsage.globeUsage
                    all += [fnFull, vendorFull, globeFull].filter { (minimum...maximum).contains($0) }
                }
                if prefix & 0xFC != 0xA0 {
                    for u in all {
                        let p = u >> 16, n = u & 0xFFFF
                        if (p == FnHIDUsage.topCasePage || p == FnHIDUsage.vendorKeyboardPage) && n == FnHIDUsage.fnUsage { summary.appleFn = true }
                        if p == FnHIDUsage.consumerPage && n == FnHIDUsage.globeUsage { summary.globe = true }
                    }
                }
                usages = []
                minimum = nil
                maximum = nil
            default:
                break
            }
            i += 1 + size
        }
        return summary
    }

    var text: String {
        let list = pages.map { "0x" + String($0, radix: 16) }.joined(separator: " ")
        return "usage pages \(list.isEmpty ? "none" : list); Apple Fn usage \(appleFn ? "yes" : "no"); Globe usage \(globe ? "yes" : "no")"
    }
}

/// Tester builds: `systemDefined` events (media keys, some vendor keys) seen
/// while the recorder or the Fn notice is open, as numbers: subtype and
/// data1. A Globe key some keyboards send this way would show here.
final class SystemDefinedLog {
    static let shared = SystemDefinedLog()
    private var users = 0
    private var monitors: [Any] = []
    private var budget = LogBudget(first: 100, summaryEvery: 500)
    private var lastAt: TimeInterval?

    func use(_ on: Bool) {
        #if FNSPEAK_TESTER
        users = max(0, users + (on ? 1 : -1))
        if users > 0 && monitors.isEmpty {
            let handler: (NSEvent) -> Void = { [weak self] in self?.log($0) }
            monitors.append(NSEvent.addGlobalMonitorForEvents(matching: .systemDefined, handler: handler) as Any)
            monitors.append(NSEvent.addLocalMonitorForEvents(matching: .systemDefined) { handler($0); return $0 } as Any)
        } else if users == 0 && !monitors.isEmpty {
            monitors.forEach { NSEvent.removeMonitor($0) }
            monitors.removeAll()
        }
        #endif
    }

    private func log(_ event: NSEvent) {
        let since = lastAt.map { "\(Int(((event.timestamp - $0) * 1000).rounded())) ms since the last" } ?? "first"
        lastAt = event.timestamp
        switch budget.take() {
        case .write: Log.info("System event: subtype \(event.subtype.rawValue) data1 0x\(String(event.data1, radix: 16)) data2 0x\(String(event.data2, radix: 16)), \(since)")
        case .summary(let n): Log.info("System event: \(n) more not logged")
        case .skip: break
        }
    }
}
