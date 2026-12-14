// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// Several models installed as one: what's in it, and one button that
/// turns into one progress bar. Never a button per model.
struct ModelInstallBox: View {
    /// What's wanted now. Rows already shown stay, ticked, once their
    /// download lands, even though they're no longer wanted.
    let needed: [ModelDownloader.Item]
    var note: (ModelDownloader.Item) -> String? = { _ in nil }
    /// Told what the button started, for a caller that may need to stop it.
    var onInstall: ([ModelDownloader.Item]) -> Void = { _ in }
    @ObservedObject private var downloader = ModelDownloader.shared
    @State private var shown: [ModelDownloader.Item] = []

    init(items: [ModelDownloader.Item], note: @escaping (ModelDownloader.Item) -> String? = { _ in nil },
         onInstall: @escaping ([ModelDownloader.Item]) -> Void = { _ in }) {
        self.needed = items
        self.note = note
        self.onInstall = onInstall
        _shown = State(initialValue: items)
    }

    /// The rows on screen, before `shown` has caught up with `needed`.
    private var items: [ModelDownloader.Item] {
        OfflineModels.rows(shown: shown, needed: needed, isPresent: \.isPresent)
    }

    var body: some View {
        // Reading `revision` re-checks the disk after a download lands.
        let progress = downloader.revision >= 0 ? downloader.progress(of: items) : .idle
        // Nothing wanted and nothing shown: no box at all.
        Group {
            if !items.isEmpty { box(progress) }
        }
        .onChange(of: needed) { shown = items }
        .onChange(of: downloader.revision) { shown = items }
    }

    private func box(_ progress: ModelDownloader.Progress) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(items) { item in
                let present = item.isPresent
                HStack(spacing: 10) {
                    Image(systemName: present ? "checkmark.circle.fill" : "arrow.down.circle")
                        .foregroundStyle(present ? Color.green : Color.secondary)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.title)
                        Text([note(item), present ? "Installed" : item.size].compactMap { $0 }.joined(separator: " "))
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            control(progress)
        }
    }

    private func install() {
        onInstall(remaining)
        downloader.install(items)
    }

    private var remaining: [ModelDownloader.Item] { items.filter { !$0.isPresent } }

    @ViewBuilder private func control(_ progress: ModelDownloader.Progress) -> some View {
        switch progress {
        case .done:
            Label("Installed", systemImage: "checkmark").foregroundStyle(.secondary)
        case .running(let fraction):
            HStack(spacing: 8) {
                ProgressView(value: fraction)
                Text("\(Int(fraction * 100))%").monospacedDigit().foregroundStyle(.secondary)
                Button("Cancel") { downloader.cancel(items) }
            }
            if let message = downloader.failure(of: items) {
                Text(message).font(.callout).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
        case .failed(let message):
            VStack(alignment: .leading, spacing: 6) {
                Text(message).font(.callout).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Try Again", action: install)
            }
        case .idle:
            let size = ModelDownloader.Item.label(megabytes: remaining.reduce(0) { $0 + $1.megabytes })
            Button("Download (\(size))", action: install)
                .keyboardShortcut(.defaultAction)
        }
    }
}

/// The window the offline pill, the menu and the setup list open: the
/// models a Mac needs to dictate without a connection, installing.
enum ModelInstallWindow {
    private static var window: NSWindow?

    /// Show the window for `items` and start installing them. Models in
    /// `replacing` are on disk but wouldn't load: they're downloaded again.
    static func show(_ items: [ModelDownloader.Item], replacing: [ModelDownloader.Item] = []) {
        replacing.forEach(ModelDownloader.shared.redownload)
        let items = replacing + items.filter { !replacing.contains($0) }
        ModelDownloader.shared.install(items)
        let view = VStack(alignment: .leading, spacing: 14) {
            Text("Download the offline models").font(Theme.Fonts.title)
            Text("With these on this Mac you can dictate without an internet connection. They're downloaded once.")
                .fixedSize(horizontal: false, vertical: true)
            GroupBox { ModelInstallBox(items: items).padding(4) }
        }
        .padding(24)
        .frame(width: 440)
        if let window {
            window.contentViewController = NSHostingController(rootView: view)
        } else {
            let made = NSWindow(contentViewController: NSHostingController(rootView: view))
            made.title = "FnSpeak"
            made.styleMask = [.titled, .closable]
            made.isReleasedWhenClosed = false
            window = made
        }
        NSApp.activate(ignoringOtherApps: true)
        window?.center()
        window?.makeKeyAndOrderFront(nil)
    }
}
