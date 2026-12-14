// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

// AppKit waits 1.5 s before a tooltip (`.help`, `toolTip`), long enough
// that people think there isn't one. Match the kit's own hover labels
// (KitTip, 0.35 s). Registered, so a delay set with `defaults` still wins,
// and before anything shows a tooltip: AppKit reads it once.
UserDefaults.standard.register(defaults: ["NSInitialToolTipDelay": 350])
if ModelLocator.runsLegacyMigration(environment: ProcessInfo.processInfo.environment) {
    LegacyMigration.run()
}
let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
