// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

final class SettingsDockingTests: XCTestCase {
    private let screen = NSRect(x: 0, y: 0, width: 1512, height: 920)
    private let size = NSSize(width: 820, height: 620)

    func testSettingsSitsCentredOnTheMainWindow() {
        let main = NSRect(x: 200, y: 100, width: 1000, height: 700)
        let frame = SettingsDocking.frame(size: size, over: main, screen: screen)
        XCTAssertEqual(frame.midX, main.midX, accuracy: 1)
        XCTAssertEqual(frame.midY, main.midY, accuracy: 1)
        XCTAssertEqual(frame.size, size)
    }

    func testSettingsStaysOnScreenWhenTheMainWindowHangsOff() {
        for main in [NSRect(x: -700, y: 100, width: 1000, height: 700), NSRect(x: 1200, y: -500, width: 1000, height: 700),
                     NSRect(x: 900, y: 600, width: 1000, height: 700)] {
            let frame = SettingsDocking.frame(size: size, over: main, screen: screen)
            XCTAssertTrue(screen.contains(frame), "\(main) put Settings at \(frame)")
        }
    }

    func testTooBigForTheScreenKeepsItsTopLeftOnScreen() {
        let small = NSRect(x: 0, y: 0, width: 700, height: 500)
        let frame = SettingsDocking.frame(size: size, over: NSRect(x: 300, y: 300, width: 1000, height: 700), screen: small)
        XCTAssertEqual(frame.minX, small.minX)
        XCTAssertEqual(frame.maxY, small.maxY)
    }

    func testDocksOnlyOntoAMainWindowThatsOutOnThisSpace() {
        let out = SettingsDocking.MainState(visible: true, miniaturized: false, fullScreen: false, onActiveSpace: true)
        XCTAssertTrue(SettingsDocking.shouldDock(main: out, settingsVisible: true))
        XCTAssertFalse(SettingsDocking.shouldDock(main: out, settingsVisible: false))
        var state = out
        state.visible = false
        XCTAssertFalse(SettingsDocking.shouldDock(main: state, settingsVisible: true), "closed")
        state = out
        state.miniaturized = true
        XCTAssertFalse(SettingsDocking.shouldDock(main: state, settingsVisible: true), "minimised")
        state = out
        state.fullScreen = true
        XCTAssertFalse(SettingsDocking.shouldDock(main: state, settingsVisible: true), "full screen")
        state = out
        state.onActiveSpace = false
        XCTAssertFalse(SettingsDocking.shouldDock(main: state, settingsVisible: true), "another Space")
    }

    /// Real windows: Settings docks, moves with the main window, and comes
    /// off it before the main window closes or minimises, and when it closes.
    func testDockingRealWindows() {
        _ = NSApplication.shared
        let main = window(NSRect(x: 100, y: 100, width: 1000, height: 700))
        let settings = window(NSRect(x: 0, y: 0, width: 820, height: 620))
        defer { [settings, main].forEach { $0.orderOut(nil) } }
        let docking = SettingsDocking()

        // Settings on its own, with no main window out.
        docking.setSettings(settings)
        settings.orderFrontRegardless()
        docking.settingsShown()
        XCTAssertNil(settings.parent)

        // The main window comes up: Settings docks onto it.
        main.orderFrontRegardless()
        docking.setMain(main)
        docking.mainShown()
        XCTAssertTrue(settings.parent === main)
        XCTAssertEqual(settings.frame.midX, main.frame.midX, accuracy: 1)

        // They move together.
        let before = settings.frame.origin
        main.setFrameOrigin(NSPoint(x: main.frame.minX + 40, y: main.frame.minY + 30))
        XCTAssertEqual(settings.frame.origin.x, before.x + 40, accuracy: 1)
        XCTAssertEqual(settings.frame.origin.y, before.y + 30, accuracy: 1)

        // Minimising the main window leaves Settings out on its own.
        NotificationCenter.default.post(name: NSWindow.willMiniaturizeNotification, object: main)
        XCTAssertNil(settings.parent)
        XCTAssertTrue(settings.isVisible)
        docking.mainShown()
        XCTAssertTrue(settings.parent === main)

        // So does closing it.
        NotificationCenter.default.post(name: NSWindow.willCloseNotification, object: main)
        XCTAssertNil(settings.parent)
        docking.mainShown()

        // Full screen: Settings comes off and stays a window of its own.
        NotificationCenter.default.post(name: NSWindow.willEnterFullScreenNotification, object: main)
        XCTAssertNil(settings.parent)
        docking.mainShown()

        // The main window put away without closing: Settings can still come up.
        main.orderOut(nil)
        docking.settingsWillShow()
        XCTAssertNil(settings.parent)
        settings.orderFrontRegardless()
        docking.settingsShown()
        XCTAssertTrue(settings.isVisible)
        XCTAssertNil(settings.parent)

        // Closing Settings takes it off, so it doesn't come back with the main window.
        main.orderFrontRegardless()
        docking.mainShown()
        XCTAssertTrue(settings.parent === main)
        NotificationCenter.default.post(name: NSWindow.willCloseNotification, object: settings)
        XCTAssertNil(settings.parent)
    }

    /// The meeting flow puts the main window away without closing it:
    /// Settings comes off first and stays out.
    func testPuttingTheMainWindowAwayLeavesSettingsOut() {
        let (main, settings, docking) = docked()
        defer { [settings, main].forEach { $0.orderOut(nil) } }
        docking.mainWillHide()
        main.orderOut(nil)
        XCTAssertNil(settings.parent)
        XCTAssertTrue(settings.isVisible)
    }

    /// Coming off a main window that hangs off the screen, Settings is
    /// brought back fully onto it.
    func testComingOffAMainWindowOffScreenBringsSettingsBack() throws {
        let (main, settings, docking) = docked()
        defer { [settings, main].forEach { $0.orderOut(nil) } }
        let screen = try XCTUnwrap(NSScreen.main?.visibleFrame)
        main.setFrameOrigin(NSPoint(x: screen.minX - 950, y: main.frame.minY))
        XCTAssertLessThan(settings.frame.minX, screen.minX, "it went with the main window")
        NotificationCenter.default.post(name: NSWindow.willCloseNotification, object: main)
        XCTAssertNil(settings.parent)
        let visible = try XCTUnwrap((settings.screen ?? NSScreen.main)?.visibleFrame)
        XCTAssertTrue(visible.contains(settings.frame), "\(settings.frame) not in \(visible)")
        _ = docking
    }

    func testWiderThanTheScreenShrinksToFitNoSmallerThanItsMinimum() {
        let wide = NSRect(x: -200, y: 50, width: screen.width + 400, height: 700)
        let fitted = SettingsDocking.fitted(wide, minSize: NSSize(width: 760, height: 500), screen: screen)
        XCTAssertTrue(screen.contains(fitted), "\(fitted)")
        XCTAssertEqual(fitted.width, screen.width)
        XCTAssertEqual(fitted.height, 700)
        let tiny = NSRect(x: 0, y: 0, width: 600, height: 400)
        let atLeast = SettingsDocking.fitted(wide, minSize: NSSize(width: 760, height: 500), screen: tiny)
        XCTAssertEqual(atLeast.size, NSSize(width: 760, height: 500), "never under its minimum")
    }

    /// A real Settings window wider than the screen, coming off the main
    /// window, ends up fully on screen.
    func testComingOffWiderThanTheScreenFitsIt() throws {
        let (main, settings, docking) = docked()
        defer { [settings, main].forEach { $0.orderOut(nil) } }
        defer { withExtendedLifetime(docking) {} }
        let visible = try XCTUnwrap((settings.screen ?? NSScreen.main)?.visibleFrame)
        settings.setFrame(NSRect(x: visible.minX - 100, y: visible.minY + 20, width: visible.width + 300, height: 500), display: false)
        NotificationCenter.default.post(name: NSWindow.willCloseNotification, object: main)
        XCTAssertNil(settings.parent)
        XCTAssertTrue(visible.contains(settings.frame), "\(settings.frame) not in \(visible)")
    }

    /// Settings minimised, then the main window minimised and restored
    /// first: restoring Settings puts it back on the main window.
    func testSettingsRestoredLaterDocksAgain() {
        let (main, settings, docking) = docked()
        defer { [settings, main].forEach { $0.orderOut(nil) } }
        let center = NotificationCenter.default
        center.post(name: NSWindow.willMiniaturizeNotification, object: settings)
        settings.orderOut(nil)
        XCTAssertNil(settings.parent)
        center.post(name: NSWindow.willMiniaturizeNotification, object: main)
        center.post(name: NSWindow.didDeminiaturizeNotification, object: main)
        XCTAssertNil(settings.parent, "Settings is still in the Dock")
        settings.orderFrontRegardless()
        center.post(name: NSWindow.didDeminiaturizeNotification, object: settings)
        XCTAssertTrue(settings.parent === main)

        // Brought forward any other way, it docks too.
        docking.mainWillHide()
        XCTAssertNil(settings.parent)
        center.post(name: NSWindow.didBecomeKeyNotification, object: settings)
        XCTAssertTrue(settings.parent === main)
    }

    private func docked() -> (NSWindow, NSWindow, SettingsDocking) {
        _ = NSApplication.shared
        let main = window(NSRect(x: 100, y: 100, width: 1000, height: 700))
        let settings = window(NSRect(x: 0, y: 0, width: 820, height: 620))
        let docking = SettingsDocking()
        main.orderFrontRegardless()
        settings.orderFrontRegardless()
        docking.setMain(main)
        docking.setSettings(settings)
        docking.settingsShown()
        XCTAssertTrue(settings.parent === main)
        return (main, settings, docking)
    }

    /// A PNG of the real main and Settings windows, docked, drawn where they
    /// sit on a stand-in for the screen. Skipped unless FNSPEAK_RENDER_OUT
    /// names a folder; needs FNSPEAK_PREVIEW_SIGNIN and a scratch
    /// FNSPEAK_DATA_DIR, as in SettingsRenderTests.
    func testDrawDocked() throws {
        let env = ProcessInfo.processInfo.environment
        guard let out = env["FNSPEAK_RENDER_OUT"] else { throw XCTSkip("set FNSPEAK_RENDER_OUT") }
        guard env["FNSPEAK_PREVIEW_SIGNIN"] != nil || env["FNSPEAK_PREVIEW_PLAN"] != nil else {
            throw XCTSkip("set FNSPEAK_PREVIEW_SIGNIN, so the account never reads the Keychain")
        }
        _ = NSApplication.shared
        let engine = EngineController()
        let indexer = PersonalIndexer(engine: engine)
        let main = try XCTUnwrap(MainWindowController(engine: engine, indexer: indexer, actions: MainWindowActions()).window)
        let settings = try XCTUnwrap(SettingsWindowController(engine: engine, indexer: indexer).window)
        defer { [settings, main].forEach { $0.orderOut(nil) } }
        SettingsRouter.shared.tab = .general
        let screenFrame = try XCTUnwrap(NSScreen.main?.visibleFrame)
        main.setFrame(NSRect(x: screenFrame.minX + 160, y: screenFrame.maxY - 760, width: 1000, height: 700), display: false)
        let docking = SettingsDocking()
        main.orderFrontRegardless()
        docking.setMain(main)
        docking.setSettings(settings)
        settings.orderFrontRegardless()
        docking.settingsShown()
        XCTAssertTrue(settings.parent === main)
        RunLoop.main.run(until: Date().addingTimeInterval(1))

        // Both windows over a grey screen, the main one then Settings on it.
        let area = main.frame.union(settings.frame).insetBy(dx: -60, dy: -60)
        let image = NSImage(size: area.size)
        image.lockFocus()
        NSColor(white: 0.82, alpha: 1).setFill()
        NSRect(origin: .zero, size: area.size).fill()
        for window in [main, settings] {
            guard let view = window.contentView?.superview ?? window.contentView,
                  let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { continue }
            view.cacheDisplay(in: view.bounds, to: rep)
            let frame = window.frame.offsetBy(dx: -area.minX, dy: -area.minY)
            let shadow = NSShadow()
            shadow.shadowBlurRadius = 24
            shadow.shadowColor = NSColor.black.withAlphaComponent(0.35)
            shadow.shadowOffset = NSSize(width: 0, height: -8)
            NSGraphicsContext.saveGraphicsState()
            shadow.set()
            NSBezierPath(roundedRect: frame, xRadius: 10, yRadius: 10).fill()
            NSGraphicsContext.restoreGraphicsState()
            NSGraphicsContext.saveGraphicsState()
            NSBezierPath(roundedRect: frame, xRadius: 10, yRadius: 10).addClip()
            rep.draw(in: frame)
            NSGraphicsContext.restoreGraphicsState()
        }
        image.unlockFocus()
        let folder = URL(fileURLWithPath: out, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let tiff = try XCTUnwrap(image.tiffRepresentation)
        let png = try XCTUnwrap(NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]))
        try png.write(to: folder.appendingPathComponent("settings-docked-on-main.png"))
    }

    private func window(_ frame: NSRect) -> NSWindow {
        let window = NSWindow(contentRect: frame, styleMask: [.titled, .closable, .miniaturizable, .resizable],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        return window
    }
}
