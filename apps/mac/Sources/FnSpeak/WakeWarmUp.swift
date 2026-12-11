// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Runs `warm` a few seconds after the Mac wakes, once the wake's own rush is
/// over. A second wake in that time starts the wait again, and a dictation
/// calls it off: nobody who is talking should wait on a warm-up.
final class WakeWarmUp {
    private let center: NotificationCenter
    private var observer: NSObjectProtocol?
    private var pending: DispatchWorkItem?

    /// `warm` gets something to ask, from any thread, whether the warm-up is
    /// still wanted. Main thread, like everything else here.
    init(center: NotificationCenter = NSWorkspace.shared.notificationCenter, after delay: TimeInterval = 3, warm: @escaping (_ wanted: @escaping () -> Bool) -> Void) {
        self.center = center
        observer = center.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            self.pending?.cancel()
            // Never run: it's the switch that calls the warm-up off.
            let off = DispatchWorkItem {}
            self.pending = off
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                if !off.isCancelled { warm { !off.isCancelled } }
            }
        }
    }

    /// A dictation has begun: drop the warm-up, waiting or running.
    func dictationBegan() {
        pending?.cancel()
        pending = nil
    }

    deinit {
        pending?.cancel()
        if let observer { center.removeObserver(observer) }
    }
}
