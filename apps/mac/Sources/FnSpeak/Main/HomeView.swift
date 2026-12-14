// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import AVFoundation
import SwiftUI

/// The first thing you see: how to dictate, whether it's working, how much
/// you've used it, and the last few things you said.
struct HomeView: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    let actions: MainWindowActions

    @ObservedObject private var downloader = ModelDownloader.shared
    @ObservedObject private var upcoming = UpcomingMeetings.shared
    @AppStorage("calendarPromptHidden", store: AppDefaults.shared) private var calendarPromptHidden = false
    @State private var stats: HistoryStats?
    @State private var recent: [HistoryEntry] = []
    @State private var micGranted = Permission.microphone.state == .allowed
    @State private var axGranted = Permission.accessibility.state == .allowed

    private let poll = Timer.publish(every: 2, on: .main, in: .common).autoconnect()
    /// What most people manage on a keyboard, for the time-saved estimate.
    private static let typingWpm = 40.0

    @Environment(\.pageTopInset) private var topInset

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                hero
                problems
                upNext
                statTiles
                recentSection
                shortcuts
            }
            .padding(.horizontal, Theme.gutter)
            .padding(.top, topInset + 8)
            .padding(.bottom, 28)
            .frame(maxWidth: Theme.pageWidth + Theme.gutter * 2)
            .frame(maxWidth: .infinity)
        }
        .onAppear(perform: reload)
        .onChange(of: engine.historyRevision) { reload() }
        .onChange(of: engine.status) { reload() }
        .onReceive(poll) { _ in
            // Permissions change in System Settings, so keep looking.
            micGranted = Permission.microphone.state == .allowed
            axGranted = Permission.accessibility.state == .allowed
        }
    }

    // MARK: - Hero

    private var hero: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 9) {
                Text(prefs.triggerStyle == "toggle" ? "Press" : "Hold")
                Keycap(label: keyLabel, size: 20)
                Text("and talk.")
            }
            .font(Theme.Fonts.display)

            HStack(spacing: 7) {
                Circle().fill(EngineSummary.color(engine: engine, prefs: prefs)).frame(width: 8, height: 8)
                Text(statusLine).foregroundStyle(.secondary)
            }
            .font(.system(size: 13))
        }
    }

    private var keyLabel: String {
        let name = prefs.hotkey.displayName
        return name == "Fn" ? "fn" : name
    }

    private var statusLine: String {
        if prefs.paused { return "Paused" }
        switch engine.status {
        case .loading: return "Loading the speech model…"
        case .failed: return blocksDictation ? "Waiting for the speech model" : "Dictation isn't working yet"
        case .ready:
            if engine.needsModels { return "Download the models to dictate" }
            if prefs.usesCloud && engine.cloudWarning == nil {
                // The one setting where audio leaves, so say it. With no
                // speech model here it's also the only way to dictate.
                return engine.hasLocalSpeech ? "Ready · FnSpeak Cloud · audio is sent" : "Ready · FnSpeak Cloud only · audio is sent"
            }
            if !engine.hasLocalSpeech { return "Needs a connection · FnSpeak Cloud" }
            // Until Whisper replaces the old speech model, don't name either.
            let speech = prefs.speechEngine == "whisper" ? "Whisper" : "speech on this Mac"
            let mode = engine.cleanupProblem == nil && engine.cloudWarning == nil ? prefs.mode : "filterOnly"
            // Only worth saying when something does leave: the text, never the audio.
            let place = mode == "ownModel" ? " · speech stays on this Mac" : ""
            return "Ready · \(speech) · \(EngineSummary.modeLabel(mode))\(place)"
        }
    }

    // MARK: - Problems

    /// What this setup still needs from this Mac, as one install.
    private var offer: [ModelDownloader.Item] {
        _ = downloader.revision
        return OfflineModels.setupNeeds(usesCloud: prefs.usesCloud, mode: prefs.mode, stored: prefs.speechEngine, isPresent: \.isPresent)
    }

    /// Dictation can't work until the offer is installed: Local without its
    /// speech model. On Cloud the offer is a backup.
    private var blocksDictation: Bool {
        !prefs.usesCloud && !ModelDownloader.Item.whisper.isPresent
            && !(prefs.speechEngine == "parakeet" && ModelDownloader.Item.parakeet.isPresent)
    }

    private static func note(for item: ModelDownloader.Item) -> String? {
        switch item {
        case .whisper: return "Turns your voice into text."
        case .cleanup: return "Tidies what you said."
        default: return nil
        }
    }

    @ViewBuilder private var problems: some View {
        let items = problemItems
        let offer = offer
        if !offer.isEmpty {
            let movingOff = prefs.speechEngine == "parakeet" && ModelDownloader.Item.parakeet.isPresent
            Card(padding: 14) {
                VStack(alignment: .leading, spacing: 12) {
                    Text(movingOff ? "A new speech model" : prefs.usesCloud ? "Dictate without a connection" : "Downloads to go")
                        .fontWeight(.medium)
                    ModelInstallBox(items: offer, note: Self.note)
                    Text(movingOff
                         ? "FnSpeak now uses Whisper. Until it's downloaded, dictation works as it does now."
                         : prefs.usesCloud
                         ? "FnSpeak Cloud does the work. With these on this Mac you can also dictate offline and record meetings."
                         : "They're downloaded once and run on this Mac.")
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        // With no model the downloads above are the fix.
        if let problem = engine.cleanupProblem, !blocksDictation, !(problem == .modelMissing && offer.contains(.cleanup)) {
            Card(padding: 12) { CleanupFixRow(engine: engine, problem: problem) }
        }
        if !items.isEmpty {
            VStack(spacing: 8) {
                ForEach(items) { item in
                    Card(padding: 12) {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: item.symbol).foregroundStyle(item.tint).frame(width: 18).padding(.top, 2)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.title).fontWeight(.medium)
                                Text(item.detail).font(.callout).foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 8)
                            Button(item.button, action: item.action)
                        }
                    }
                }
            }
        }
    }

    private struct Problem: Identifiable {
        let id: String
        let symbol: String
        let tint: Color
        let title: String
        let detail: String
        let button: String
        let action: () -> Void
    }

    private var problemItems: [Problem] {
        var items: [Problem] = []
        if !micGranted {
            let mic = Permission.microphone
            items.append(Problem(id: "mic", symbol: "mic.slash.fill", tint: .red, title: "FnSpeak needs the microphone",
                                 detail: mic.why + (mic.state == .off ? " " + mic.settingsHint : ""),
                                 button: mic.actionTitle) { mic.request { micGranted = Permission.microphone.state == .allowed } })
        }
        if !axGranted {
            let ax = Permission.accessibility
            items.append(Problem(id: "ax", symbol: "keyboard", tint: .orange, title: "FnSpeak needs Accessibility",
                                 detail: ax.why + " " + ax.settingsHint,
                                 button: ax.actionTitle) { ax.request() })
        }
        if engine.speechModelBroken {
            items.append(Problem(id: "engine", symbol: "exclamationmark.triangle.fill", tint: .red, title: "The speech model didn't load",
                                 detail: OfflineModels.message(for: OfflineModels.brokenModelCode), button: "Download Again") {
                ModelInstallWindow.show([], replacing: [.whisper])
            })
        } else if case .failed(let message) = engine.status, !blocksDictation {
            items.append(Problem(id: "engine", symbol: "exclamationmark.triangle.fill", tint: .red, title: "The speech model didn't load",
                                 detail: message, button: "Models…") { SettingsRouter.shared.tab = .advanced })
        }
        if let warning = engine.cloudWarning, !blocksDictation {
            items.append(Problem(id: "cloud", symbol: "cloud", tint: .orange, title: "Not using FnSpeak Cloud",
                                 detail: warning, button: "Account…") { SettingsRouter.shared.tab = .account })
        }
        if prefs.paused {
            items.append(Problem(id: "paused", symbol: "pause.circle.fill", tint: .secondary, title: "Dictation is paused",
                                 detail: "The hotkey does nothing until you resume.", button: "Resume", action: actions.togglePause))
        }
        return items
    }

    // MARK: - Up next

    /// Meetings off: no meeting card and no Start a meeting button.
    private var showsMeetings: Bool {
        MeetingsGate(enabled: prefs.meetingsEnabled, hasLocalSpeech: engine.hasLocalSpeech).showsMeetingsPage
    }

    @ViewBuilder private var upNext: some View {
        if !showsMeetings {
            EmptyView()
        } else if let meeting = upcoming.next {
            Card(padding: 12) {
                HStack(spacing: 10) {
                    Image(systemName: "calendar").foregroundStyle(.secondary).frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(meeting.title).fontWeight(.medium).lineLimit(1)
                        Text(meeting.isNow() ? "On now" : "Starts \(meeting.when())").font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    if let url = meeting.joinURL {
                        Button { NSWorkspace.shared.open(url) } label: {
                            HStack(spacing: 5) {
                                ServiceLogo.Icon(image: meeting.serviceIcon, service: meeting.service, size: 16)
                                Text("Join\(meeting.service.map { " on \($0)" } ?? "")")
                            }
                        }
                        Button(upcoming.inCall.contains(meeting.id) ? "Record" : "Join and Record") {
                            OpenCall.joinToRecord(meeting)
                            actions.startMeeting()
                        }
                        .keyboardShortcut(.defaultAction)
                    } else {
                        Button("Record", action: actions.startMeeting)
                    }
                }
            }
        } else if !upcoming.hasCalendarAccess && !calendarPromptHidden {
            Card(padding: 12) {
                HStack(spacing: 10) {
                    Image(systemName: "calendar").foregroundStyle(.secondary).frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("See your next meeting here").fontWeight(.medium)
                        Text("Connect Google, Outlook or iCloud to get reminders and join links.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    Button("Connect a Calendar") { SettingsRouter.shared.tab = .integrations }
                    Button { calendarPromptHidden = true } label: { Image(systemName: "xmark") }
                        .buttonStyle(KitButtonStyle(kind: .quiet, size: .small))
                        .help("Hide this. Calendars are under Connectors.")
                        .accessibilityLabel("Hide")
                }
            }
        }
    }

    // MARK: - Stats

    private var statTiles: some View {
        HStack(spacing: 12) {
            StatTile(value: stats.map { Self.count($0.recentWords) } ?? "–", label: "words this week")
            StatTile(value: pace ?? "–", label: "words a minute")
            StatTile(value: saved ?? "–", label: "saved over typing")
        }
    }

    /// How fast you talk, over the kept history.
    private var pace: String? {
        guard let stats, stats.spokenMs > 5_000, stats.words > 0 else { return nil }
        return String(Int((Double(stats.words) / (Double(stats.spokenMs) / 60_000)).rounded()))
    }

    /// Typing the same words at 40 wpm, minus the time spent saying them.
    private var saved: String? {
        guard let stats, stats.words > 0 else { return nil }
        let minutes = Double(stats.words) / Self.typingWpm - Double(stats.spokenMs) / 60_000
        guard minutes >= 1 else { return minutes > 0 ? "<1 min" : nil }
        return minutes < 90 ? "\(Int(minutes.rounded())) min" : String(format: "%.1f hr", minutes / 60)
    }

    private static func count(_ n: Int64) -> String {
        n.formatted(.number.grouping(.automatic))
    }

    // MARK: - Recent

    private var recentSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Recent").font(Theme.Fonts.heading)
                Spacer()
                if !recent.isEmpty {
                    // The same action as the menu bar's "Paste last
                    // dictation again", where few people look for it.
                    Button { PasteLastFromWindow.run() } label: {
                        Label("Paste last again", systemImage: "arrow.uturn.backward")
                    }
                    .buttonStyle(KitButtonStyle(kind: .quiet, size: .small))
                    .help("Go back to the app you were in and type your last dictation there again")
                    Button("See all") { SettingsRouter.shared.tab = .history }
                        .buttonStyle(.plain).font(.callout).foregroundStyle(.secondary)
                }
            }
            Card(padding: 6) {
                if recent.isEmpty {
                    Text(engine.status == .loading ? "Loading…" : "Your dictations show up here. Try one in any text field.")
                        .foregroundStyle(.secondary)
                        .padding(10)
                } else {
                    VStack(spacing: 0) {
                        ForEach(recent, id: \.id) { HistoryRow(entry: $0, compact: true) }
                    }
                }
            }
        }
    }

    // MARK: - Shortcuts

    private var shortcuts: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Shortcuts").font(Theme.Fonts.heading)
            Card(padding: 0) {
                VStack(spacing: 0) {
                    ForEach(Array(shortcutRows.enumerated()), id: \.offset) { index, row in
                        if index > 0 { Divider().padding(.leading, 14) }
                        HStack {
                            Text(row.what)
                            Spacer()
                            if let prefix = row.prefix { Text(prefix).foregroundStyle(.secondary).font(.callout) }
                            Keycap(label: row.key, size: 11.5)
                        }
                        .padding(.horizontal, 14)
                        .frame(height: 36)
                    }
                }
            }
            HStack(spacing: 14) {
                Button("New note", action: actions.newNote)
                if showsMeetings { Button("Start a meeting", action: actions.startMeeting) }
                Spacer()
                Button("Change the hotkey…") { SettingsRouter.shared.tab = .dictation }
                    .buttonStyle(.plain).font(.callout).foregroundStyle(.secondary)
            }
            .padding(.top, 4)
        }
    }

    private struct Shortcut { let what: String; let prefix: String?; let key: String }

    private var shortcutRows: [Shortcut] {
        var rows: [Shortcut] = []
        switch prefs.triggerStyle {
        case "toggle":
            rows.append(Shortcut(what: "Start and stop dictating", prefix: "press", key: keyLabel))
        case "hold":
            rows.append(Shortcut(what: "Dictate", prefix: "hold", key: keyLabel))
        default:
            rows.append(Shortcut(what: "Dictate", prefix: "hold", key: keyLabel))
            rows.append(Shortcut(what: "Dictate hands-free", prefix: "double-tap", key: keyLabel))
        }
        if prefs.escapeCancels {
            rows.append(Shortcut(what: "Cancel a dictation", prefix: nil, key: "esc"))
        }
        rows.append(Shortcut(what: "Swap the last dictation for what was heard", prefix: nil, key: "⌃⌥Z"))
        if !prefs.notesHotkey.isModifierOnly {
            rows.append(Shortcut(what: "Quick note", prefix: nil, key: prefs.notesHotkey.displayName))
        }
        return rows
    }

    private func reload() {
        engine.historyStats(recentDays: 7) { stats = $0 }
        engine.history(limit: 5) { recent = $0 }
    }
}

private struct StatTile: View {
    let value: String
    let label: String

    var body: some View {
        Card(padding: 14) {
            VStack(alignment: .leading, spacing: 2) {
                Text(value)
                    .font(Theme.Fonts.stat)
                    .monospacedDigit()
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                Text(label).font(.system(size: 12)).foregroundStyle(.secondary)
            }
        }
    }
}

/// "Paste last dictation again" from the main window. FnSpeak is in front
/// then, so bring back the app that was in front before it and type there,
/// but only if that app is still in front with a text field focused when
/// the text goes in. Anything else (no such app, the user switched, FnSpeak
/// came back) gets the copy card instead.
enum PasteLastFromWindow {
    static func run() {
        guard let delegate = NSApp.delegate as? AppDelegate else { return }
        let own = ProcessInfo.processInfo.processIdentifier
        guard let pid = previousApp(in: onScreenWindows(), own: own, isRegular: isRegularApp),
              let app = NSRunningApplication(processIdentifier: pid) else {
            return delegate.pasteLastDictationFromWindow(onlyInto: nil)
        }
        let center = NSWorkspace.shared.notificationCenter
        var observer: NSObjectProtocol?
        var done = false
        let paste = {
            guard !done else { return }
            done = true
            if let observer { center.removeObserver(observer) }
            // Checked again at the moment of pasting, so a late or wrong
            // switch ends on the card, never in another app.
            delegate.pasteLastDictationFromWindow(onlyInto: pid)
        }
        observer = center.addObserver(forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main) { note in
            let activated = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            if activated?.processIdentifier == pid { paste() }
        }
        NSApp.yieldActivation(to: app)
        app.activate()
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { paste() }
    }

    /// The app whose window was frontmost before ours: the first normal
    /// window, front to back, that isn't FnSpeak's. Windows come in the
    /// window server's order; layer 0 is ordinary app windows.
    static func previousApp(in windows: [(pid: pid_t, layer: Int)], own: pid_t, isRegular: (pid_t) -> Bool) -> pid_t? {
        windows.first { $0.layer == 0 && $0.pid != own && isRegular($0.pid) }?.pid
    }

    /// Owner and layer only: reading those needs no Screen Recording access.
    private static func onScreenWindows() -> [(pid: pid_t, layer: Int)] {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        return list.compactMap { info in
            guard let pid = info[kCGWindowOwnerPID as String] as? pid_t, let layer = info[kCGWindowLayer as String] as? Int else { return nil }
            return (pid, layer)
        }
    }

    private static func isRegularApp(_ pid: pid_t) -> Bool {
        NSRunningApplication(processIdentifier: pid)?.activationPolicy == .regular
    }
}
