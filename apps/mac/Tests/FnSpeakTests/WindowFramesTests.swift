// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// A stand-in run keeps window positions in its own settings; a real run
/// keeps AppKit's autosave names, so existing positions survive an upgrade.
final class WindowFramesTests: XCTestCase {
    /// A path, as a stand-in's own settings are: a named suite would leave
    /// an empty plist in ~/Library/Preferences after every run.
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("windowframes-\(UUID().uuidString)")
    private var suiteName: String { folder.appendingPathComponent("settings").path }

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: folder)
    }

    func testTheSettingsStayOutOfThePreferencesFolder() {
        XCTAssertFalse(suiteName.contains("/Library/Preferences"))
        XCTAssertTrue(suiteName.hasPrefix("/"))
    }

    private func window() -> NSWindow {
        NSWindow(contentRect: NSRect(x: 100, y: 100, width: 400, height: 300), styleMask: [.titled, .resizable],
                 backing: .buffered, defer: true)
    }

    func testAStandInNeverAutosavesToTheAppsDefaults() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        let standIn = TestData.Mode.standIn(URL(fileURLWithPath: "/tmp/standin"))
        let first = window()
        WindowFrames.remember(first, as: "FnSpeakMain", mode: standIn, defaults: defaults)
        XCTAssertEqual(first.frameAutosaveName, "")
        first.setFrame(NSRect(x: 220, y: 180, width: 500, height: 360), display: false)
        XCTAssertNotNil(defaults.string(forKey: WindowFrames.key("FnSpeakMain")))

        let second = window()
        WindowFrames.remember(second, as: "FnSpeakMain", mode: standIn, defaults: defaults)
        XCTAssertEqual(second.frame.size, NSSize(width: 500, height: 360))
        XCTAssertEqual(second.frameAutosaveName, "")
    }

    func testAStandInFrameLandsInItsOwnSettingsOnly() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        let name = "FnSpeakTestsStandIn-\(UUID().uuidString)"
        let w = window()
        WindowFrames.remember(w, as: name, mode: .standIn(URL(fileURLWithPath: "/tmp/standin")), defaults: defaults)
        w.setFrame(NSRect(x: 240, y: 200, width: 520, height: 380), display: false)
        XCTAssertNotNil(defaults.string(forKey: WindowFrames.key(name)))
        XCTAssertNil(UserDefaults.standard.object(forKey: WindowFrames.key(name)), "a stand-in frame reached the standard defaults")
        XCTAssertTrue(defaults.synchronize())
        XCTAssertTrue(FileManager.default.fileExists(atPath: suiteName + ".plist"), "the frame isn't in the stand-in's settings file")
    }

    func testARealRunKeepsTheAutosaveName() {
        let name = "FnSpeakTestsWindow-\(UUID().uuidString)"
        let real = window()
        WindowFrames.remember(real, as: name, mode: .real)
        XCTAssertEqual(real.frameAutosaveName, name)
        real.setFrameAutosaveName("")
        UserDefaults.standard.removeObject(forKey: WindowFrames.key(name))
    }

    /// Every window that remembers its place goes through WindowFrames,
    /// under the names it always had.
    func testTheWindowsKeepTheirNames() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FnSpeak")
        var names: [String] = []
        let walk = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        for case let file as URL in walk where file.pathExtension == "swift" && file.lastPathComponent != "WindowFrames.swift" {
            let text = try String(contentsOf: file, encoding: .utf8)
            XCTAssertFalse(text.contains("setFrameAutosaveName"), file.lastPathComponent)
            names += text.components(separatedBy: "WindowFrames.remember(window, as: \"").dropFirst()
                .map { $0.components(separatedBy: "\"")[0] }
        }
        XCTAssertEqual(Set(names), ["FnSpeakMain", "FnSpeakSettingsWindow", "FnSpeakNotes", "FnSpeakMeetings"])
    }
}
