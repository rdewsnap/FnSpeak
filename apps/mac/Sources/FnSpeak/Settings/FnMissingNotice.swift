// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// With Fn as the hotkey: says so when keys are pressed in FnSpeak's
/// window but no Fn ever arrives, and offers other keys in one click.
/// Shown in the hotkey picker (Settings and onboarding) and the try-it box.
struct FnMissingNotice: View {
    @ObservedObject var prefs = Preferences.shared
    /// Where a press is expected (the try-it box): say it after this many
    /// seconds even if no key was seen, since a keyboard can send nothing.
    var fallback: TimeInterval?
    /// Custom… was picked.
    var onCustom: () -> Void

    @ObservedObject private var watch = FnKeyWatch.shared
    @State private var openedAt = Date()
    @State private var firstKeyAt: Date?
    @State private var now = Date()
    @State private var monitor: Any?
    @State private var onlyThirdParty = false
    @State private var inputMonitoring = InputMonitoring.status
    @State private var hidRunning = false
    @State private var rawLogging = false
    private let tick = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    private var warn: Bool {
        FnKeyWatch.shouldWarn(hotkeyIsFn: prefs.hotkey.isFn, fnSeen: watch.fnSeen, firstKeyAt: firstKeyAt,
                              openedAt: openedAt, fallback: fallback, now: now)
    }

    private var notice: FnKeyWatch.Notice {
        FnKeyWatch.notice(warn: warn, hidRunning: hidRunning, inputMonitoring: inputMonitoring)
    }

    var body: some View {
        Group {
            if notice != .none {
                VStack(alignment: .leading, spacing: 8) {
                    if case .needsInputMonitoring(let status) = notice {
                        Label(FnFallback.needsInputMonitoringText, systemImage: "keyboard")
                            .font(.callout)
                            .fixedSize(horizontal: false, vertical: true)
                        if status == .notAsked {
                            Button("Allow Input Monitoring") {
                                InputMonitoring.request { _ in refreshHID() }
                            }
                        } else {
                            Button("Open Input Monitoring Settings") { InputMonitoring.openSettings() }
                        }
                    } else {
                        Label(FnFallback.missingText, systemImage: "keyboard")
                            .font(.callout)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    HStack {
                        ForEach(FnFallback.suggestions(onlyThirdParty: onlyThirdParty)) { preset in
                            Button("Use \(preset.label)") { prefs.hotkeyPreset = preset.rawValue }
                        }
                        Button("Custom…") { onCustom() }
                    }
                }
            } else if prefs.hotkey.isFn && onlyThirdParty && !watch.fnSeen {
                Text(FnFallback.thirdPartyText)
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .onAppear {
            FnHIDListener.shared.use("fn notice", true)
            refreshHID()
            openedAt = Date()
            firstKeyAt = nil
            let keyboards = AttachedKeyboard.read()
            onlyThirdParty = AttachedKeyboard.onlyThirdParty(keyboards)
            // Keys pressed in this window, Fn or not. Only whether a key went
            // down is kept, never which.
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged]) { event in
                if let key = HotkeyEvent(event) {
                    if FnKeyWatch.isFnEvent(key) {
                        FnKeyWatch.shared.sawFn()
                    } else if firstKeyAt == nil, FnKeyWatch.isOtherKeyPress(key) {
                        firstKeyAt = Date()
                    }
                }
                return event
            }
        }
        .onDisappear {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            FnHIDListener.shared.use("fn notice", false)
            setRawLogging(false)
        }
        .onChange(of: prefs.hotkeyPreset) {
            // Back on Fn after trying something else: start afresh.
            openedAt = Date()
            firstKeyAt = nil
        }
        .onReceive(tick) {
            now = $0
            refreshHID()
            setRawLogging(notice != .none)
        }
    }

    /// Input Monitoring can be turned on in System Settings at any time.
    private func refreshHID() {
        FnHIDListener.shared.refresh()
        inputMonitoring = InputMonitoring.status
        hidRunning = FnHIDListener.shared.isRunning
    }

    /// Tester builds log raw keyboard values while the notice shows.
    private func setRawLogging(_ on: Bool) {
        guard on != rawLogging else { return }
        rawLogging = on
        FnHIDListener.shared.rawLogging(on)
        SystemDefinedLog.shared.use(on)
    }
}
