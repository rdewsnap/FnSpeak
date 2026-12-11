// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Runs `warm` a few seconds after the Mac wakes, once the wake's own rush is
/// over. A second wake in that time starts the wait again.
final class WakeWarmUp {
    private let center: NotificationCenter
    private var observer: NSObjectProtocol?
    private var pending: DispatchWorkItem?

    init(center: NotificationCenter = NSWorkspace.shared.notificationCenter, after delay: TimeInterval = 3, warm: @escaping () -> Void) {
        self.center = center
        observer = center.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            self.pending?.cancel()
            let work = DispatchWorkItem(block: warm)
            self.pending = work
            DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
        }
    }

    deinit {
        pending?.cancel()
        if let observer { center.removeObserver(observer) }
    }
}
