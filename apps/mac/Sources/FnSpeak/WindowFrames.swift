// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Where a window opens and remembers its place. A real run uses AppKit's
/// autosave under the same names as always, so existing positions carry
/// over. AppKit keeps those in the app's own defaults, which a stand-in run
/// never touches, so there the frame goes through AppDefaults instead, under
/// the key AppKit would have used.
enum WindowFrames {
    private static var watchers: [ObjectIdentifier: [NSObjectProtocol]] = [:]

    static func key(_ name: String) -> String { "NSWindow Frame \(name)" }

    static func remember(_ window: NSWindow, as name: String, mode: TestData.Mode = TestData.current,
                         defaults: UserDefaults = AppDefaults.shared) {
        if mode == .real {
            if !window.setFrameUsingName(name) { window.center() }
            window.setFrameAutosaveName(name)
            return
        }
        if let saved = defaults.string(forKey: key(name)) {
            window.setFrame(from: saved)
        } else {
            window.center()
        }
        let save: (Notification) -> Void = { [weak window] _ in
            guard let window else { return }
            defaults.set(window.frameDescriptor, forKey: key(name))
        }
        let center = NotificationCenter.default
        watchers[ObjectIdentifier(window)] = [NSWindow.didMoveNotification, NSWindow.didResizeNotification, NSWindow.willCloseNotification]
            .map { center.addObserver(forName: $0, object: window, queue: nil, using: save) }
    }
}
