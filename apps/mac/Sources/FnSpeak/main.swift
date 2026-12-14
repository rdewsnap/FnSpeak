// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

// First, before anything reads or writes: a stand-in data folder that is
// really the real one, or snapshots without a stand-in, stop here. Nothing
// has touched the FnSpeak folder, the Keychain or the logs yet.
let environment = ProcessInfo.processInfo.environment
if let refusal = TestData.launchRefusal(environment: environment, mode: TestData.current) {
    FileHandle.standardError.write(Data(refusal.utf8))
    // Leave a note beside the pictures, unless that folder is itself real.
    if let dir = TestData.refusalNoteFolder(environment: environment) {
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? refusal.write(to: dir.appendingPathComponent("refused.txt"), atomically: true, encoding: .utf8)
    }
    exit(2)
}
// AppKit waits 1.5 s before a tooltip (`.help`, `toolTip`), long enough
// that people think there isn't one. Match the kit's own hover labels
// (KitTip, 0.35 s). Registered, so a delay set with `defaults` still wins,
// and before anything shows a tooltip: AppKit reads it once.
UserDefaults.standard.register(defaults: ["NSInitialToolTipDelay": 350])
if ModelLocator.runsLegacyMigration(mode: TestData.current) {
    LegacyMigration.run()
}
let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
