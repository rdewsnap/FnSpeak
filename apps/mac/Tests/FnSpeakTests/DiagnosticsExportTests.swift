// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Settings → Advanced → Export diagnostics, which every flavour has: the zip
/// holds the logs, a redacted settings snapshot and a system summary, and
/// nothing a user dictated or said in a meeting.
final class DiagnosticsExportTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("diag-test-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    /// The snapshot is a fixed list of settings. Adding one is a decision:
    /// none of them may hold dictated text, meeting content or a key.
    func testTheSettingsSnapshotHasOnlyTheKnownSettings() {
        let keys = Set(Diagnostics.settingsSnapshot(apiKeySet: { false }).keys)
        XCTAssertEqual(keys, [
            "runsOn", "mode", "speechEngine", "cloudProvider", "cloudModel", "cloudLightModel", "customEndpoint",
            "apiKeySet", "hotkey", "triggerStyle", "escapeCancels", "autoStopEnabled", "autoStopSeconds",
            "customMicrophoneSelected", "overlayPosition", "overlaySize", "soundsEnabled", "showInMenuBar",
            "showInDock", "historyDays", "indexContacts", "indexCalendar", "readFocusedField",
            "learnFromCorrections", "projectsFolder", "excludedApps", "insertionOverrides", "categoryStyles",
            "styleOverrides", "logLevel",
        ])
        XCTAssertTrue(Diagnostics.settingsSnapshot(apiKeySet: { false })["apiKeySet"] is Bool, "the API key is only ever set or not set")
    }

    /// The zip holds the two log files, settings.json and system.txt, and
    /// nothing else from the folders around them.
    func testTheExportHoldsOnlyLogsSettingsAndSystem() throws {
        let logs = root.appendingPathComponent("logs", isDirectory: true)
        try FileManager.default.createDirectory(at: logs, withIntermediateDirectories: true)
        try "2026-01-01T00:00:00Z [INFO] synthetic log line\n".write(to: logs.appendingPathComponent("fnspeak.log"), atomically: true, encoding: .utf8)
        try "older synthetic log line\n".write(to: logs.appendingPathComponent("fnspeak.log.1"), atomically: true, encoding: .utf8)
        // Things a careless export might sweep up next to the logs.
        let canary = "synthetic dictated words that must stay home"
        try canary.write(to: logs.appendingPathComponent("history.txt"), atomically: true, encoding: .utf8)
        try FileManager.default.createDirectory(at: logs.appendingPathComponent("Capture"), withIntermediateDirectories: true)
        try canary.write(to: logs.appendingPathComponent("Capture/index.jsonl"), atomically: true, encoding: .utf8)

        let zip = root.appendingPathComponent("out.zip")
        try Diagnostics.build(settings: Diagnostics.settingsSnapshot(apiKeySet: { false }), system: "synthetic system summary", destination: zip, logDirectory: logs)

        let unpacked = root.appendingPathComponent("unpacked", isDirectory: true)
        let ditto = Process()
        ditto.executableURL = URL(fileURLWithPath: "/usr/bin/ditto")
        ditto.arguments = ["-x", "-k", zip.path, unpacked.path]
        try ditto.run()
        ditto.waitUntilExit()
        XCTAssertEqual(ditto.terminationStatus, 0)

        var files: [String] = []
        var contents = ""
        let walker = try XCTUnwrap(FileManager.default.enumerator(at: unpacked, includingPropertiesForKeys: nil))
        for case let file as URL in walker {
            var dir: ObjCBool = false
            guard FileManager.default.fileExists(atPath: file.path, isDirectory: &dir), !dir.boolValue else { continue }
            files.append(file.lastPathComponent)
            contents += (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        }
        XCTAssertEqual(Set(files), ["fnspeak.log", "fnspeak.log.1", "settings.json", "system.txt"])
        XCTAssertFalse(contents.contains(canary))
    }
}
