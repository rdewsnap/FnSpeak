// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ApplicationServices

/// Numbers the recordings, so a dictation still finishing when the next one
/// starts can tell it's no longer the newest and leave the pill alone.
struct NewestRecording {
    private(set) var current = 0

    /// A recording started.
    mutating func began() {
        current += 1
    }

    /// No recording has started since `turn`.
    func isNewest(_ turn: Int) -> Bool {
        turn == current
    }

    /// Whether the field in front is the one a dictation was started in:
    /// the same app, and the same element when both are known.
    static func sameField(startPid: pid_t?, nowPid: pid_t?, startElement: AXUIElement?, nowElement: AXUIElement?) -> Bool {
        guard let startPid, startPid == nowPid else { return false }
        guard let startElement, let nowElement else { return true }
        return CFEqual(startElement, nowElement)
    }
}
