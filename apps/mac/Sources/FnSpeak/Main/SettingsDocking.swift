// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Keeps the Settings window on top of the main window, so the two move
/// together, whenever both are out on the same screen. With no main window
/// to sit on (Settings opened from the menu bar, the main window closed,
/// minimised, in full screen or on another Space), Settings is a window of
/// its own, as before, and it docks once the main window comes back.
final class SettingsDocking {
    private weak var main: NSWindow?
    private weak var settings: NSWindow?
    private var observers: [NSObjectProtocol] = []

    deinit { observers.forEach(NotificationCenter.default.removeObserver) }

    /// What the main window is doing, for `shouldDock`.
    struct MainState: Equatable {
        var visible: Bool
        var miniaturized: Bool
        var fullScreen: Bool
        var onActiveSpace: Bool
    }

    /// Settings sits on the main window only while that's out on the Space
    /// in front, and not in full screen: a child window follows its parent
    /// into full screen's own Space and is laid out against the whole
    /// display, so Settings stays a window of its own then.
    static func shouldDock(main: MainState, settingsVisible: Bool) -> Bool {
        settingsVisible && main.visible && !main.miniaturized && !main.fullScreen && main.onActiveSpace
    }

    /// Where Settings goes on the main window: centred on it, then moved
    /// back onto `screen` (the visible part of the main window's display).
    /// Too big for the screen, it keeps to the top left.
    static func frame(size: NSSize, over main: NSRect, screen: NSRect) -> NSRect {
        var origin = NSPoint(x: (main.midX - size.width / 2).rounded(), y: (main.midY - size.height / 2).rounded())
        origin.x = max(min(origin.x, screen.maxX - size.width), screen.minX)
        origin.y = min(max(origin.y, screen.minY), screen.maxY - size.height)
        return NSRect(origin: origin, size: size)
    }

    /// `frame` made to fit on `screen`: no bigger than it, though never
    /// under `minSize`, then moved fully onto it.
    static func fitted(_ frame: NSRect, minSize: NSSize, screen: NSRect) -> NSRect {
        let size = NSSize(width: max(minSize.width, min(frame.width, screen.width)),
                          height: max(minSize.height, min(frame.height, screen.height)))
        return Self.frame(size: size, over: frame, screen: screen)
    }

    /// The main window exists now, or was made again.
    func setMain(_ window: NSWindow) {
        guard window !== main else { return }
        main = window
        observe()
    }

    func setSettings(_ window: NSWindow) {
        guard window !== settings else { return }
        settings = window
        observe()
    }

    /// Settings is about to be brought up. Off a main window that's gone
    /// (put away without closing, say), so it can come up on its own.
    func settingsWillShow() {
        if let main, isDocked, !Self.shouldDock(main: mainState(main), settingsVisible: true) { undock() }
        if !isDocked { keepOnScreen() }
    }

    /// Settings was just brought up: dock it if the main window is there.
    func settingsShown() {
        update(place: true)
    }

    /// The main window was just brought up: Settings, if it's open, docks.
    func mainShown() {
        update(place: true)
    }

    /// The main window is about to be put away without closing: Settings
    /// comes off it first, or it would go too.
    func mainWillHide() {
        undock()
    }

    private var isDocked: Bool {
        guard let main, let settings else { return false }
        return settings.parent === main
    }

    private func mainState(_ main: NSWindow) -> MainState {
        MainState(visible: main.isVisible, miniaturized: main.isMiniaturized,
                  fullScreen: main.styleMask.contains(.fullScreen), onActiveSpace: main.isOnActiveSpace)
    }

    /// Dock or undock to suit how things are now. `place`: centre Settings
    /// on the main window if it's newly docked.
    private func update(place: Bool) {
        guard let main, let settings else { return }
        let dock = Self.shouldDock(main: mainState(main), settingsVisible: settings.isVisible)
        if dock, !isDocked {
            if place, let screen = (main.screen ?? NSScreen.main)?.visibleFrame {
                settings.setFrame(Self.frame(size: settings.frame.size, over: main.frame, screen: screen), display: false)
            }
            main.addChildWindow(settings, ordered: .above)
        } else if !dock {
            undock()
        }
    }

    /// Settings stands on its own, where it is, or as near as keeps it
    /// all on screen: the main window may have been hanging off the edge.
    private func undock() {
        guard let settings, let parent = settings.parent else { return }
        parent.removeChildWindow(settings)
        keepOnScreen()
    }

    /// Fit Settings onto the screen it's mostly on, and move it fully on.
    private func keepOnScreen() {
        guard let settings, let screen = (settings.screen ?? NSScreen.main)?.visibleFrame else { return }
        let contentMin = settings.frameRect(forContentRect: NSRect(origin: .zero, size: settings.contentMinSize)).size
        let minSize = NSSize(width: max(settings.minSize.width, contentMin.width),
                             height: max(settings.minSize.height, contentMin.height))
        let frame = Self.fitted(settings.frame, minSize: minSize, screen: screen)
        if frame != settings.frame { settings.setFrame(frame, display: false) }
    }

    private func observe() {
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        let center = NotificationCenter.default
        if let main {
            // Before the main window goes, Settings comes off it and stays
            // on screen: a child is hidden along with its parent.
            for name in [NSWindow.willCloseNotification, NSWindow.willMiniaturizeNotification,
                         NSWindow.willEnterFullScreenNotification] {
                observers.append(center.addObserver(forName: name, object: main, queue: .main) { [weak self] _ in
                    self?.undock()
                })
            }
            for name in [NSWindow.didDeminiaturizeNotification, NSWindow.didExitFullScreenNotification] {
                observers.append(center.addObserver(forName: name, object: main, queue: .main) { [weak self] _ in
                    self?.update(place: true)
                })
            }
        }
        if let settings {
            // A closed child would come back with its parent; a minimised
            // one goes its own way in the Dock.
            for name in [NSWindow.willCloseNotification, NSWindow.willMiniaturizeNotification] {
                observers.append(center.addObserver(forName: name, object: settings, queue: .main) { [weak self] _ in
                    self?.undock()
                })
            }
            // Brought back on its own, after the main window came back
            // without it: it docks then.
            for name in [NSWindow.didDeminiaturizeNotification, NSWindow.didBecomeKeyNotification] {
                observers.append(center.addObserver(forName: name, object: settings, queue: .main) { [weak self] _ in
                    self?.update(place: true)
                })
            }
        }
    }
}
