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

    /// One run of an app. Process ids are reused, so when it started counts too.
    struct Process: Hashable {
        let pid: pid_t
        let started: UInt64

        init(pid: pid_t, started: UInt64) {
            self.pid = pid
            self.started = started
        }

        /// Nil when there's no such process, or macOS won't say.
        init?(pid: pid_t) {
            var info = proc_bsdinfo()
            let size = Int32(MemoryLayout<proc_bsdinfo>.size)
            guard pid > 0, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return nil }
            self.init(pid: pid, started: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
        }
    }

    private var until: [Process: Date] = [:]

    func isStalled(_ process: Process, now: Date = Date()) -> Bool {
        until[process].map { now < $0 } ?? false
    }

    /// Note how a call to `process` went, `took` seconds after it was made.
    mutating func note(_ process: Process, code: AXError, took: TimeInterval, now: Date = Date()) {
        until = until.filter { now < $0.value }
        guard code == .cannotComplete, took >= Self.slow else { return }
        until[process] = now.addingTimeInterval(Self.window)
    }

    var isEmpty: Bool { until.isEmpty }
}

/// Makes calls, sparing apps that have just stalled. Which app a call goes
/// to is settled before it's made: by the time one times out the user may
/// have switched, and the app in front then isn't the one that hung.
final class StallGuard {
    private var stalled = StalledApps()
    private let now: () -> Date

    init(now: @escaping () -> Date = Date.init) { self.now = now }

    func call(to target: () -> StalledApps.Process?, _ work: () -> AXError) -> AXError {
        guard let process = target() else { return work() }
        let start = now()
        if stalled.isStalled(process, now: start) { return .cannotComplete }
        let code = work()
        let end = now()
        stalled.note(process, code: code, took: end.timeIntervalSince(start), now: end)
        return code
    }
}

/// Accessibility calls that give up early on an app that isn't answering.
/// Only calls on the main thread are watched: off it nobody is kept waiting.
enum AXCalls {
    private static let guarded = StallGuard()

    static func copy(_ element: AXUIElement, _ name: String) -> (value: CFTypeRef?, code: AXError) {
        var value: CFTypeRef?
        let code = watched(element) { AXUIElementCopyAttributeValue(element, name as CFString, &value) }
        return (code == .success ? value : nil, code)
    }

    static func copy(_ element: AXUIElement, _ name: String, for parameter: CFTypeRef) -> CFTypeRef? {
        var value: CFTypeRef?
        let code = watched(element) { AXUIElementCopyParameterizedAttributeValue(element, name as CFString, parameter, &value) }
        return code == .success ? value : nil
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
        return guarded.call(to: { target(element) }, call)
    }

    /// A system-wide question is answered by the app in front.
    private static func target(_ element: AXUIElement) -> StalledApps.Process? {
        (pid(of: element) ?? NSWorkspace.shared.frontmostApplication?.processIdentifier).flatMap(StalledApps.Process.init(pid:))
    }
}
