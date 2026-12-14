// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import AppKit
import SwiftUI

/// The developer build's capture settings. Kept under their own keys, which
/// a customer build never reads.
final class CaptureSettings: ObservableObject {
    static let shared = CaptureSettings()

    private let defaults: UserDefaults

    @Published var paused: Bool { didSet { defaults.set(paused, forKey: "capture.paused") } }
    /// Days to keep; 0 keeps everything.
    @Published var retentionDays: Int { didSet { defaults.set(retentionDays, forKey: "capture.retentionDays") } }
    @Published var excludedApps: [String] { didSet { defaults.set(excludedApps, forKey: "capture.excludedApps") } }

    init(defaults: UserDefaults = AppDefaults.shared) {
        self.defaults = defaults
        paused = defaults.bool(forKey: "capture.paused")
        retentionDays = defaults.object(forKey: "capture.retentionDays") as? Int ?? 90
        excludedApps = defaults.stringArray(forKey: "capture.excludedApps") ?? CaptureRules.defaultExcludedApps
    }
}

/// Settings → Privacy, developer build only.
struct CaptureSettingsSection: View {
    @ObservedObject var settings = CaptureSettings.shared
    @State private var usage: (bytes: Int64, records: Int)?
    @State private var confirmDelete = false

    private static let retentionChoices: [(Int, String)] = [(7, "1 week"), (30, "30 days"), (90, "90 days"), (365, "1 year"), (0, "Forever")]

    var body: some View {
        KitSection(title: "Developer capture") {
            Text("This is the developer build. Each dictation's audio, its text at every step, how the cleanup went and what you changed by hand afterwards are saved to a folder on this Mac for training the cleanup model and tracing bugs. Nothing is uploaded or synced, and the folder is left out of Time Machine and Spotlight.")
                .fixedSize(horizontal: false, vertical: true)
            Label("Captures can hold anything you dictate, secrets included. The folder can only be read by your user account. Fields an app marks as password fields are never captured, but a terminal’s sudo or ssh password prompt isn’t marked that way.", systemImage: "lock.fill")
                .foregroundStyle(Theme.warning)
                .fixedSize(horizontal: false, vertical: true)
            Toggle("Capture dictations", isOn: Binding(get: { !settings.paused }, set: { settings.paused = !$0 }))
            Picker("Keep captures for", selection: $settings.retentionDays) {
                ForEach(Self.retentionChoices, id: \.0) { Text($0.1).tag($0.0) }
            }
            .fixedSize()
            Text("Audio is FLAC, 16 kHz mono, about 1 MB per minute of dictation.")
                .font(.callout).foregroundStyle(.secondary)
            Text("Flag the last dictation: ⌃⌥⌘G good, ⌃⌥⌘B bad, ⌃⌥⌘N add a note. Also in the menu bar menu under Capture and in the pill's menu.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        KitSection(title: "Not captured in these apps") {
            Text("Every other app is captured, terminals and coding agents included. This list started with the password managers; change it as you like. Apps excluded from dictation are never captured either.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(settings.excludedApps, id: \.self) { id in
                HStack {
                    if let icon = AppLookup.icon(for: id) { Image(nsImage: icon).resizable().frame(width: 16, height: 16) }
                    Text(AppLookup.name(for: id))
                    Spacer()
                    Button("Remove") { settings.excludedApps.removeAll { $0 == id } }
                        .buttonStyle(.link)
                }
            }
            AddAppMenu(title: "Add App…", excluding: Set(settings.excludedApps)) { id in
                if !settings.excludedApps.contains(id) { settings.excludedApps.append(id) }
            }
        }
        KitSection(title: "Captured so far") {
            if let usage {
                Text("\(usage.records) dictations, \(ByteCountFormatter.string(fromByteCount: usage.bytes, countStyle: .file))")
            }
            HStack {
                Button("Show in Finder") {
                    let root = CaptureStore.defaultRoot
                    if FileManager.default.fileExists(atPath: root.path) {
                        NSWorkspace.shared.activateFileViewerSelecting([root])
                    } else {
                        NSWorkspace.shared.activateFileViewerSelecting([root.deletingLastPathComponent()])
                    }
                }
                Button("Delete All Captures…", role: .destructive) { confirmDelete = true }
            }
        }
        .onAppear(perform: refresh)
        .confirmationDialog("Delete every captured dictation?", isPresented: $confirmDelete) {
            Button("Delete All", role: .destructive) {
                CaptureController.shared?.deleteAll { refresh() }
            }
        } message: {
            Text("The audio and text of every capture are removed from this Mac. This can't be undone.")
        }
    }

    private func refresh() {
        DispatchQueue.global(qos: .utility).async {
            let found = CaptureStore().usage()
            DispatchQueue.main.async { usage = found }
        }
    }
}
#endif
