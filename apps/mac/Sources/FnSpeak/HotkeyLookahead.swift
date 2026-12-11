// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Sees the key that ends a recording as the event tap gets it, while the
/// main thread may still be busy (waiting on another app, for one) and the
/// microphone is still on. It only looks: the main thread handles the same
/// events in its own time, and what it decides is what happens.
final class HotkeyLookahead {
    /// When the recording is about to end, or nil when that turned out
    /// wrong. Any thread, and must not call back in here.
    var onEnd: ((TimeInterval?) -> Void)?

    private let lock = NSLock()
    /// Seen by the tap and not handled on the main thread yet.
    private var waiting: [HotkeyEvent] = []
    private var rehearsal: HotkeyRehearsal?

    /// The tap's thread: an event on its way to the main one.
    func saw(_ key: HotkeyEvent) {
        lock.withLock {
            waiting.append(key)
            guard let rehearsal else { return }
            rehearsal.handle(key)
            if let end = rehearsal.endedAt { onEnd?(end) }
        }
    }

    /// Main thread: the oldest of those is about to be handled.
    func handling() {
        lock.withLock { if !waiting.isEmpty { waiting.removeFirst() } }
    }

    /// Main thread: go on from where `trigger` is now. `starting`: it's
    /// about to have a recording running.
    func follow(_ trigger: HotkeyTrigger, starting: Bool = false) {
        lock.withLock {
            // With no recording there's nothing to say. Not even nil: the
            // one just over may still be handing its audio on.
            guard starting || trigger.active else { return rehearsal = nil }
            let next = HotkeyRehearsal(trigger)
            waiting.forEach(next.handle)
            rehearsal = next
            onEnd?(next.endedAt)
        }
    }

    /// Say again if an end has been seen.
    func report() {
        lock.withLock { if let end = rehearsal?.endedAt { onEnd?(end) } }
    }
}

/// A copy of a trigger, to find out what some events would do.
private final class HotkeyRehearsal {
    private(set) var endedAt: TimeInterval?
    private let copy: HotkeyTrigger

    init(_ trigger: HotkeyTrigger) {
        copy = HotkeyTrigger(rehearsing: trigger)
    }

    func handle(_ key: HotkeyEvent) {
        guard endedAt == nil else { return }
        copy.onFinish = { [unowned self] in endedAt = $0 ?? key.time }
        copy.onCancel = { [unowned self] in endedAt = key.time }
        copy.handle(key)
    }
}
