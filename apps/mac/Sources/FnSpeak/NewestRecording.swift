// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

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
}
