// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation
import Network

/// Tells the core when this Mac has no network at all (Wi-Fi off, no
/// cable), so a FnSpeak Cloud dictation goes to this Mac at once rather than
/// after the connection timeouts. A slow network still counts as one.
enum NetworkWatch {
    private static let monitor = NWPathMonitor()
    private static var started = false

    /// Only a path that can't be used at all. `requiresConnection` (a VPN on
    /// demand, say) can come up when asked, so it's left to try.
    static func isDown(_ status: NWPath.Status) -> Bool {
        status == .unsatisfied
    }

    /// Main thread, once at launch.
    static func start() {
        guard !started else { return }
        started = true
        monitor.pathUpdateHandler = { path in
            setNetworkAvailable(available: !isDown(path.status))
        }
        monitor.start(queue: DispatchQueue(label: "com.fnspeak.network", qos: .utility))
    }
}
