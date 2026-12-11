// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices

/// Apps that have just let an Accessibility call time out. A dictation
/// makes a dozen calls in a row as it starts; to an app that has hung, each
/// would wait its full time (see `ContextReader.limitWaits`) and the hotkey
/// would be dead for all of them added up. After the first one times out the
/// rest of that run fail at once, which is the answer they'd have got.
struct StalledApps {
    /// Long enough to cover one run of calls, short enough that the next
    /// thing the user does asks the app again.
    static let window: TimeInterval = 0.3
    /// A call refused straight away (a process that quit) isn't a stall.
    static let slow: TimeInterval = 0.2

    private var until: [pid_t: Date] = [:]

    func isStalled(_ pid: pid_t, now: Date = Date()) -> Bool {
        until[pid].map { now < $0 } ?? false
    }

    /// Note how a call to `pid` went, `took` seconds after it was made.
    mutating func note(_ pid: pid_t, code: AXError, took: TimeInterval, now: Date = Date()) {
        until = until.filter { now < $0.value }
        guard code == .cannotComplete, took >= Self.slow else { return }
        until[pid] = now.addingTimeInterval(Self.window)
    }

    var isEmpty: Bool { until.isEmpty }
}

/// Accessibility calls that give up early on an app that isn't answering.
/// Only calls on the main thread are watched: off it nobody is kept waiting.
enum AXCalls {
    private static var stalled = StalledApps()

    static func copy(_ element: AXUIElement, _ name: String) -> (value: CFTypeRef?, code: AXError) {
        var value: CFTypeRef?
        let code = watched(element) { AXUIElementCopyAttributeValue(element, name as CFString, &value) }
        return (code == .success ? value : nil, code)
    }

    static func set(_ element: AXUIElement, _ name: String, _ value: CFTypeRef) -> AXError {
        watched(element) { AXUIElementSetAttributeValue(element, name as CFString, value) }
    }

    /// The process an element belongs to; nil for the system-wide one.
    static func pid(of element: AXUIElement) -> pid_t? {
        var pid: pid_t = 0
        return AXUIElementGetPid(element, &pid) == .success ? pid : nil
    }

    private static func watched(_ element: AXUIElement, _ call: () -> AXError) -> AXError {
        guard Thread.isMainThread else { return call() }
        if !stalled.isEmpty, let pid = target(element), stalled.isStalled(pid) { return .cannotComplete }
        let start = Date()
        let code = call()
        if code == .cannotComplete, let pid = target(element) {
            stalled.note(pid, code: code, took: Date().timeIntervalSince(start))
        }
        return code
    }

    /// A system-wide question is answered by the app in front.
    private static func target(_ element: AXUIElement) -> pid_t? {
        pid(of: element) ?? NSWorkspace.shared.frontmostApplication?.processIdentifier
    }
}
