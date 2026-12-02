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
    private let tick = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    private var warn: Bool {
        FnKeyWatch.shouldWarn(hotkeyIsFn: prefs.hotkey.isFn, fnSeen: watch.fnSeen, firstKeyAt: firstKeyAt,
                              openedAt: openedAt, fallback: fallback, now: now)
    }

    var body: some View {
        Group {
            if warn {
                VStack(alignment: .leading, spacing: 8) {
                    Label(FnFallback.missingText, systemImage: "keyboard")
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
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
        }
        .onChange(of: prefs.hotkeyPreset) {
            // Back on Fn after trying something else: start afresh.
            openedAt = Date()
            firstKeyAt = nil
        }
        .onReceive(tick) { now = $0 }
    }
}
