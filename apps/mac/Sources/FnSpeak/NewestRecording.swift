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
    /// the same app and the same element, both known.
    /// Whether a finished dictation may be typed where focus is now. A
    /// private one only into the field it began in.
    static func mayType(newest: Bool, secure: Bool, sameField: Bool) -> Bool {
        sameField || (newest && !secure)
    }

    static func sameField(startPid: pid_t?, nowPid: pid_t?, startElement: AXUIElement?, nowElement: AXUIElement?) -> Bool {
        guard let startPid, startPid == nowPid, let startElement, let nowElement else { return false }
        return CFEqual(startElement, nowElement)
    }
}

/// Cards from older dictations held while a newer one records: only the
/// newest is ever shown, so no other's text reaches the clipboard.
struct NewestCard {
    private var text: String?

    mutating func wait(_ text: String) { self.text = text }

    /// The card to show now, once; nil when a newer one replaced or beat it.
    mutating func take() -> String? {
        defer { text = nil }
        return text
    }

    /// The newest dictation showed its own card: older ones are dropped.
    mutating func shownNewer() { text = nil }
}
