// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import XCTest
@testable import FnSpeak

/// Draws every onboarding step to PNGs, light and dark, with made-up
/// states. Only runs with FNSPEAK_RENDER_ONBOARDING set to a folder.
final class OnboardingRenderTests: XCTestCase {
    func testRenderSteps() throws {
        guard let folder = ProcessInfo.processInfo.environment["FNSPEAK_RENDER_ONBOARDING"] else {
            throw XCTSkip("set FNSPEAK_RENDER_ONBOARDING to a folder to draw onboarding")
        }
        // Draws with stored settings, models and the account: only ever from
        // a stand-in (the test run's own, unless FNSPEAK_DATA_DIR names one).
        guard TestData.standIn != nil, TestData.isScratch(ModelLocator.supportDirectory),
              !(AppDefaults.shared === UserDefaults.standard) else {
            return XCTFail("needs a stand-in data folder and settings, not \(ModelLocator.supportDirectory.path)")
        }
        let directory = URL(fileURLWithPath: folder, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let engine = EngineController()
        let big = Hardware(totalMemoryGb: 16, appleSilicon: true, gpuMemoryGb: nil, recommendedMode: .local)
        let small = Hardware(totalMemoryGb: 8, appleSilicon: true, gpuMemoryGb: nil, recommendedMode: .cloud)
        let plan = CloudPlanState.plan(summary: "Example plan (preview data)",
                                       actions: [.init(id: "change", title: "Change plan")])
        #if FNSPEAK_TESTER
        let flavour = "tester-"
        #else
        let flavour = ""
        #endif
        let shots: [(String, OnboardingStep, OnboardingPreview)] = [
            ("1-permissions", .permissions, OnboardingPreview(hardware: big)),
            ("2-mode-recommended-local", .cleanup, OnboardingPreview(choice: nil, hardware: big)),
            ("2-mode-local-chosen-meetings", .cleanup, OnboardingPreview(choice: "local", meetings: true, hardware: big)),
            ("2-mode-recommended-cloud-signed-out", .cleanup, OnboardingPreview(choice: "cloud", meetings: false, hardware: small)),
            ("2-mode-cloud-plan-meetings", .cleanup, OnboardingPreview(choice: "cloud", meetings: true, plan: plan, hardware: small)),
            ("3-models-local", .models, OnboardingPreview(choice: "local", meetings: true, hardware: big)),
            ("4-connectors-meetings", .connectors, OnboardingPreview(choice: "local", meetings: true, connectors: [
                .appleCalendar: .connected(["iCloud"]), .google: .connected(["sam@example.com"]), .outlook: .notConnected,
                .contacts: .notConnected, .notesFolder: .connected(["Notes"]), .appleNotes: .notConnected,
            ], hardware: big)),
            ("4-connectors-mixed", .connectors, OnboardingPreview(choice: "local", meetings: true, connectors: [
                .appleCalendar: .connected([]), .google: .off(["sam@example.com"]), .outlook: .notConnected,
                .contacts: .connected([]), .notesFolder: .problem(["Vault"], "The folder is missing."), .appleNotes: .denied,
            ], hardware: big)),
            ("4-connectors-no-meetings", .connectors, OnboardingPreview(choice: "cloud", meetings: false, connectors: [
                .contacts: .denied, .notesFolder: .notConnected, .appleNotes: .connected(["FnSpeak"]),
            ], hardware: small)),
            ("4-connectors-words-none", .connectors, OnboardingPreview(choice: "cloud", meetings: false, hardware: small)),
            ("4-connectors-words-three", .connectors, OnboardingPreview(choice: "cloud", meetings: false,
                words: ["Zorbex", "Plinth Quay", "Quillfeather"], hardware: small)),
            ("4-connectors-words-meetings-three", .connectors, OnboardingPreview(choice: "local", meetings: true, connectors: [
                .appleCalendar: .connected(["iCloud"]),
            ], words: ["Zorbex", "Plinth Quay", "Quillfeather"], hardware: big)),
            ("5-hotkey", .hotkey, OnboardingPreview(choice: "local", hardware: big)),
            ("6-try-it", .tryIt, OnboardingPreview(choice: "local", hardware: big)),
        ]
        for (name, step, preview) in shots {
            for dark in [false, true] {
                let view = OnboardingView(engine: engine, hardware: preview.hardware ?? big, prepare: { _ in }, onDone: {},
                                          startAt: step.rawValue, preview: preview)
                let host = NSHostingView(rootView: view)
                host.frame = NSRect(origin: .zero, size: OnboardingView.size)
                let window = NSWindow(contentRect: host.frame, styleMask: [.titled], backing: .buffered, defer: false)
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                window.backgroundColor = Theme.pageNSColor
                window.contentView = host
                window.orderFront(nil)
                RunLoop.main.run(until: Date().addingTimeInterval(0.5))
                host.layoutSubtreeIfNeeded()
                let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
                host.cacheDisplay(in: host.bounds, to: rep)
                let url = directory.appendingPathComponent("\(flavour)\(name)\(dark ? "-dark" : "").png")
                try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
                window.orderOut(nil)
            }
        }
    }
}
