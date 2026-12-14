// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import AppKit
import SwiftUI

/// What the tester build tells the tester it records. Shown once in
/// onboarding and again wherever Report a Problem is.
enum TesterNotice {
    static let onboarding = "This is a tester build. It records your dictations (audio and text) and your meetings on this Mac. When you report a problem, they go into a zip that you send us yourself. None of it is sent automatically."
    static let report = "Tester build: your dictations (audio and text) and meetings are recorded on this Mac. A report puts them in a zip on your Mac for you to send us. None of it is uploaded."

    private static let shownKey = "tester.noticeShown"

    /// The first launch of a tester build. A new install sees the notice in
    /// onboarding; one installed over an app that was already set up skips
    /// onboarding, so it gets the notice once as an alert instead.
    static func showOnce(onboarded: Bool, defaults: UserDefaults = AppDefaults.shared) {
        guard !defaults.bool(forKey: shownKey) else { return }
        defaults.set(true, forKey: shownKey)
        guard onboarded else { return }
        let alert = NSAlert()
        alert.messageText = "This is a tester build"
        alert.informativeText = onboarding + " To send one, choose Report a Problem in the menu bar menu or in Settings → Advanced."
        alert.addButton(withTitle: "OK")
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }
}

/// The notice as a line with an icon, in the warning colour.
struct TesterNoticeLabel: View {
    let text: String

    var body: some View {
        Label(text, systemImage: "ladybug.fill")
            .foregroundStyle(Theme.warning)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// Report a Problem, from the menu bar menu: the sheet in a small window.
enum ProblemReportWindow {
    private static var window: NSWindow?

    static func show() {
        if let window {
            NSApp.activate(ignoringOtherApps: true)
            return window.makeKeyAndOrderFront(nil)
        }
        let view = ProblemReportView(onClose: { Self.window?.close() })
        let created = NSWindow(contentViewController: NSHostingController(rootView: view))
        created.title = "Report a Problem"
        created.styleMask = [.titled, .closable]
        created.isReleasedWhenClosed = false
        window = created
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: created, queue: .main) { _ in
            Self.window = nil
        }
        NSApp.activate(ignoringOtherApps: true)
        created.center()
        created.makeKeyAndOrderFront(nil)
    }
}

/// Write what happened, pick how far back, see what goes in, make the zip.
struct ProblemReportView: View {
    var onClose: () -> Void

    private enum Phase: Equatable {
        case ready
        case working
        case done(URL, Int64)
        case failed(String)
    }

    @State private var note = ""
    @State private var range = ProblemReport.Range.week
    @State private var parts: [ProblemReport.Part]?
    @State private var folder = FileManager.default.urls(for: .desktopDirectory, in: .userDomainMask)[0]
    @State private var phase = Phase.ready

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Space.l) {
            Text("Report a Problem").font(Theme.Fonts.title)
            TesterNoticeLabel(text: TesterNotice.report)

            KitSection(title: "What happened?") {
                ZStack(alignment: .topLeading) {
                    if note.isEmpty {
                        Text("Optional. What you did, what you expected, what happened instead.")
                            .foregroundStyle(Theme.textSoft)
                            .padding(.top, 1)
                            .padding(.leading, 5)
                            .allowsHitTesting(false)
                    }
                    TextEditor(text: $note)
                        .scrollContentBackground(.hidden)
                        .scrollIndicators(.never)
                        .frame(minHeight: 80, maxHeight: 120)
                }
            }

            KitSection(title: "What goes in", footer: footer) {
                KitPicker("Captures, meetings and history from", selection: $range) {
                    ForEach(ProblemReport.Range.allCases) { Text($0.label).tag($0) }
                }
                if let parts {
                    ForEach(parts) { part in
                        KitRow(title: part.title, detail: part.detail) {
                            Text(ByteCountFormatter.string(fromByteCount: part.bytes, countStyle: .file))
                                .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft).monospacedDigit()
                        }
                    }
                } else {
                    HStack(spacing: Theme.Space.s) {
                        ProgressView().controlSize(.small)
                        Text("Adding up sizes…").foregroundStyle(Theme.textSoft)
                    }
                }
            }

            KitSection(title: "Save to") {
                KitRow(title: folder.lastPathComponent, detail: folder.path.replacingOccurrences(of: NSHomeDirectory(), with: "~"), symbol: "folder") {
                    Button("Choose…", action: chooseFolder).disabled(phase == .working)
                }
            }

            HStack(spacing: Theme.Space.s) {
                status
                Spacer()
                Button(isDone ? "Close" : "Cancel", action: onClose)
                    .keyboardShortcut(.cancelAction)
                    .disabled(phase == .working)
                if !isDone {
                    Button("Make Report", action: make)
                        .buttonStyle(.kitPrimary)
                        .keyboardShortcut(.defaultAction)
                        .disabled(phase == .working)
                }
            }
        }
        .padding(Theme.Space.xl)
        .frame(width: 520)
        .font(.system(size: 13))
        .foregroundStyle(Theme.text)
        .buttonStyle(KitButtonStyle(kind: .secondary, size: .small))
        .textFieldStyle(KitTextFieldStyle())
        .background(Theme.page)
        .onAppear(perform: measure)
        .onChange(of: range) { measure() }
    }

    private var isDone: Bool {
        if case .done = phase { return true }
        return false
    }

    private var footer: String {
        let total = (parts ?? []).reduce(Int64(0)) { $0 + $1.bytes }
        let size = parts == nil ? "" : "About \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file)) before zipping. "
        return size + "Settings, logs and the databases always go in whole. API keys, sign-in tokens and passwords never do. Models are left out for size."
    }

    @ViewBuilder private var status: some View {
        switch phase {
        case .ready:
            EmptyView()
        case .working:
            HStack(spacing: Theme.Space.s) {
                ProgressView().controlSize(.small)
                Text("Making the report…").foregroundStyle(Theme.textSoft)
            }
        case .done(let url, let bytes):
            VStack(alignment: .leading, spacing: 2) {
                Label("Saved \(url.lastPathComponent), \(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(Theme.good)
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                    .buttonStyle(.kitQuiet)
            }
        case .failed(let message):
            Label(message, systemImage: "xmark.octagon.fill").foregroundStyle(Theme.critical)
        }
    }

    private func measure() {
        parts = nil
        let since = range.since(Date())
        let asked = range
        DispatchQueue.global(qos: .userInitiated).async {
            let found = ProblemReport.estimate(.live, since: since)
            DispatchQueue.main.async { if asked == range { parts = found } }
        }
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = folder
        panel.prompt = "Choose"
        if panel.runModal() == .OK, let url = panel.url { folder = url }
    }

    private func make() {
        let now = Date()
        let snapshot = ReportGatherers.snapshot(note: note, at: now)
        let since = range.since(now)
        let destination = ProblemReport.defaultDestination(in: folder, at: now)
        phase = .working
        Log.info("Problem report: making one (\(range.rawValue))")
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try ProblemReport.make(.live, snapshot: snapshot, since: since, destination: destination) }
            DispatchQueue.main.async {
                switch result {
                case .success(let bytes):
                    Log.info("Problem report: saved, \(bytes) bytes")
                    phase = .done(destination, bytes)
                    NSWorkspace.shared.activateFileViewerSelecting([destination])
                case .failure(let error):
                    Log.error("Problem report failed: \(error.localizedDescription)")
                    phase = .failed("Couldn't make the report: \(error.localizedDescription)")
                }
            }
        }
    }
}
#endif
