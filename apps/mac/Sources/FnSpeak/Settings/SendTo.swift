// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import EventKit
import SwiftUI

// Where notes and meetings go besides FnSpeak. The folder (an Obsidian
// vault or any folder of Markdown) and Apple Notes are connected once,
// under Connectors; Notes and Meetings each say what they send there.

// MARK: - The folder, over plain values

/// Whether a chosen folder can be written to right now.
enum FolderHealth: Equatable {
    case ok
    case notChosen
    /// Gone: renamed, deleted, or on a drive that isn't plugged in.
    case missing
    case notWritable

    static func check(_ path: String, fileManager: FileManager = .default) -> FolderHealth {
        guard !path.isEmpty else { return .notChosen }
        let expanded = (path as NSString).expandingTildeInPath
        var isDirectory: ObjCBool = false
        guard fileManager.fileExists(atPath: expanded, isDirectory: &isDirectory), isDirectory.boolValue else { return .missing }
        return fileManager.isWritableFile(atPath: expanded) ? .ok : .notWritable
    }

    /// What to tell the user, or nil when there's nothing wrong.
    var message: String? {
        switch self {
        case .ok, .notChosen: return nil
        case .missing: return "This folder can't be found. It may have been moved, or be on a drive that isn't connected. Nothing is saved until it's back or you choose another."
        case .notWritable: return "FnSpeak can't write to this folder. Choose another, or change its permissions in Finder."
        }
    }
}

/// `FolderHealth` for views, which ask on every redraw: the last answer, with
/// the folder looked at again in the background. One on a network share that
/// has gone away can take half a minute to say so. Main thread only.
final class FolderHealthMonitor {
    /// A redraw this soon after a look doesn't look again.
    static let fresh: TimeInterval = 1

    private var seen: [String: (health: FolderHealth, at: Date)] = [:]
    private var looking: Set<String> = []
    private let check: (String) -> FolderHealth
    private let changed: () -> Void

    init(check: @escaping (String) -> FolderHealth = { FolderHealth.check($0) }, changed: @escaping () -> Void) {
        self.check = check
        self.changed = changed
    }

    /// Taken to be fine until it's been looked at once.
    func health(of path: String, now: Date = Date()) -> FolderHealth {
        guard !path.isEmpty else { return .notChosen }
        let last = seen[path]
        if last.map({ now.timeIntervalSince($0.at) >= Self.fresh }) ?? true, looking.insert(path).inserted {
            let check = check
            DispatchQueue.global(qos: .userInitiated).async {
                let health = check(path)
                DispatchQueue.main.async { [weak self] in
                    guard let self else { return }
                    let before = self.seen[path]?.health ?? .ok
                    self.looking.remove(path)
                    self.seen[path] = (health, Date())
                    if health != before { self.changed() }
                }
            }
        }
        return last?.health ?? .ok
    }
}

/// Files are only ever written straight inside the folder the user chose.
enum SafePath {
    /// `name` inside `folder`, or nil if the name would land anywhere else
    /// (a path separator, `..`, or a link that points out of the folder).
    static func file(_ name: String, in folder: URL) -> URL? {
        guard !name.isEmpty, !name.contains("/"), name != ".", name != ".." else { return nil }
        let base = folder.standardizedFileURL.resolvingSymlinksInPath()
        let url = base.appendingPathComponent(name).standardizedFileURL
        guard url.deletingLastPathComponent().path == base.path else { return nil }
        // A file already there that is a link to somewhere else is left alone.
        if let target = try? FileManager.default.destinationOfSymbolicLink(atPath: url.path), !target.isEmpty { return nil }
        return url
    }

    /// The folder must already exist and be writable: a missing one isn't
    /// made again, since it may be a vault that moved or a drive that's out.
    static func checkFolder(_ folder: URL) throws {
        switch FolderHealth.check(folder.path) {
        case .ok: return
        case .notChosen, .missing: throw FnSpeakError.Meeting("The folder \(folder.lastPathComponent) can't be found")
        case .notWritable: throw FnSpeakError.Meeting("The folder \(folder.lastPathComponent) can't be written to")
        }
    }
}

/// The Markdown folder connector: the folder notes are copied into, and the
/// folder finished meetings are saved in, which is the same one unless the
/// user picked another for meetings.
struct FolderConnection: Equatable {
    var notesFolder: String
    var meetingsFolder: String
    /// The meetings folder was set by the user, not the Documents default.
    var meetingsFolderChosen: Bool
    var sendNotes: Bool
    var sendMeetings: Bool

    static var current: FolderConnection {
        let prefs = Preferences.shared
        return FolderConnection(notesFolder: prefs.notesExportFolder, meetingsFolder: prefs.meetingExportFolder,
                                meetingsFolderChosen: UserDefaults.standard.string(forKey: "meetingExportFolder") != nil,
                                sendNotes: prefs.notesSendToFolder, sendMeetings: prefs.meetingAutoExport)
    }

    /// A folder is in use: one is chosen for notes, or meetings are being saved.
    var isConnected: Bool { !notesFolder.isEmpty || sendMeetings }
    var notesGoThere: Bool { !notesFolder.isEmpty && sendNotes }
    /// Where meetings are saved, or would be once switched on. While they're
    /// on it's always the stored folder, which is what `NoteExporter` writes
    /// to; switched off and never chosen, they'd follow the notes folder.
    var meetingsTarget: String {
        sendMeetings || meetingsFolderChosen || notesFolder.isEmpty ? meetingsFolder : notesFolder
    }
    var meetingsSeparate: Bool { !notesFolder.isEmpty && meetingsTarget != notesFolder }

    /// The folder the row is about: the notes one, else the meetings one.
    var mainFolder: String { notesFolder.isEmpty ? meetingsFolder : notesFolder }

    /// What connecting `path` changes: it becomes the notes folder and notes
    /// go there (as choosing a folder under Notes always did). Meetings that
    /// were saved in the old notes folder move with it; meetings saved
    /// anywhere else stay where they are.
    func connecting(_ path: String) -> FolderConnection {
        var next = self
        next.notesFolder = path
        next.sendNotes = true
        if !notesFolder.isEmpty, meetingsFolder == notesFolder { next.meetingsFolder = path; next.meetingsFolderChosen = true }
        return next
    }

    /// Disconnecting stops both, and keeps the meetings folder as the place
    /// Export Markdown suggests.
    func disconnecting() -> FolderConnection {
        var next = self
        next.notesFolder = ""
        next.sendMeetings = false
        return next
    }

    /// Switching meetings on: they go to `meetingsTarget`.
    func sendingMeetings(_ on: Bool) -> FolderConnection {
        var next = self
        next.sendMeetings = on
        if on, !meetingsFolderChosen, !notesFolder.isEmpty { next.meetingsFolder = notesFolder; next.meetingsFolderChosen = true }
        return next
    }

    /// Store a changed connection.
    func save(to prefs: Preferences = .shared) {
        if prefs.notesExportFolder != notesFolder { prefs.notesExportFolder = notesFolder }
        if prefs.notesSendToFolder != sendNotes { prefs.notesSendToFolder = sendNotes }
        if meetingsFolderChosen, prefs.meetingExportFolder != meetingsFolder { prefs.meetingExportFolder = meetingsFolder }
        if prefs.meetingAutoExport != sendMeetings { prefs.meetingAutoExport = sendMeetings }
    }

    static func abbreviated(_ path: String) -> String {
        (path as NSString).abbreviatingWithTildeInPath
    }

    static func name(_ path: String) -> String {
        path.isEmpty ? "" : URL(fileURLWithPath: (path as NSString).expandingTildeInPath).lastPathComponent
    }
}

// MARK: - Notes: where they're sent

/// Notes → Send notes to.
struct NotesSendToSection: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject private var connectors = ConnectorsModel.shared
    @State private var exportStatus: String?
    @State private var exporting = false

    var body: some View {
        let folder = FolderConnection.current
        KitSection(title: "Send notes to", footer: "Folders and Apple Notes are connected once, under Connectors.") {
            KitRow(title: "FnSpeak", detail: "Every note is kept here, on this Mac.", symbol: "note.text") {
                KitTag(text: "Always", kind: .good)
            }
            if folder.notesFolder.isEmpty {
                KitRow(title: "A Markdown folder", detail: "Keep a copy of each note as a Markdown file, such as in an Obsidian vault.", symbol: "folder") {
                    Button("Connect in Connectors") { SettingsRouter.shared.tab = .integrations }
                }
            } else {
                VStack(alignment: .leading, spacing: Theme.Space.s) {
                    Toggle(isOn: Binding(get: { prefs.notesSendToFolder }, set: { prefs.notesSendToFolder = $0; if $0 { exportAll() } })) {
                        FolderRow(path: folder.notesFolder)
                    }
                    FolderHealthNote(path: folder.notesFolder)
                    if prefs.notesSendToFolder {
                        Text("Each note is kept in sync as **title-id.md** with front matter (title, created, updated, tags, source), ready for Obsidian or any Markdown editor.")
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        HStack {
                            Button("Export All Notes Now") { exportAll() }.disabled(exporting)
                            if exporting { ProgressView().controlSize(.small) }
                            if let exportStatus { Text(exportStatus).font(.callout).foregroundStyle(.secondary) }
                            Spacer()
                            Button("Show in Finder") {
                                NSWorkspace.shared.open(URL(fileURLWithPath: folder.notesFolder, isDirectory: true))
                            }
                        }
                    }
                }
            }
            KitRow(title: "Apple Notes", detail: "Open a note and choose Send to Apple Notes from its menu.", symbol: "square.and.pencil") {
                if connectors.appleNotesAccess == .refused {
                    Button("Allow in Connectors") { SettingsRouter.shared.tab = .integrations }
                }
            }
        }
    }

    private func exportAll() {
        exporting = true
        exportStatus = nil
        NotesStore.shared.exportAll { result in
            exporting = false
            switch result {
            case .success(let count): exportStatus = count == 1 ? "Exported 1 note" : "Exported \(count) notes"
            case .failure(let error): exportStatus = "Couldn't export: \(error.localizedDescription)"
            }
        }
    }
}

// MARK: - Meetings: where they're sent

/// Meetings → After a meeting. FnSpeak always keeps the meeting; these send
/// a copy on when it ends.
struct MeetingsSendToSection: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject private var connectors = ConnectorsModel.shared
    @State private var calendarAccess = CalendarNotes.hasAccess

    var body: some View {
        let folder = FolderConnection.current
        KitSection(title: "When a meeting ends, also send it to") {
            if folder.isConnected {
                VStack(alignment: .leading, spacing: Theme.Space.s) {
                    Toggle(isOn: Binding(get: { prefs.meetingAutoExport }, set: { folder.sendingMeetings($0).save(to: prefs) })) {
                        FolderRow(path: folder.meetingsTarget)
                    }
                    if prefs.meetingAutoExport {
                        FolderHealthNote(path: folder.meetingsTarget)
                        Text("Saved as **date title-meeting-id.md** with front matter (title, date, participants, tags).")
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
            } else {
                KitRow(title: "A Markdown folder", detail: "Save each meeting as a Markdown file, such as in an Obsidian vault.", symbol: "folder") {
                    Button("Connect in Connectors") { SettingsRouter.shared.tab = .integrations }
                }
            }

            VStack(alignment: .leading, spacing: Theme.Space.s) {
                Toggle(isOn: Binding(get: { prefs.meetingSendToAppleNotes }, set: setAppleNotes)) {
                    KitRow(title: "Apple Notes", detail: "A new note in the “\(appleNotesFolder)” folder.", symbol: "square.and.pencil")
                }
                if prefs.meetingSendToAppleNotes, connectors.appleNotesAccess == .refused {
                    HStack {
                        Text("FnSpeak isn't allowed to add to Notes, so nothing is sent.")
                            .font(.callout).foregroundStyle(Theme.warning).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: Theme.Space.m)
                        Button("Open Automation Settings") { AppleNotes.openAutomationSettings() }
                    }
                }
            }

            VStack(alignment: .leading, spacing: Theme.Space.s) {
                Toggle(isOn: $prefs.calendarAppendSummary) {
                    KitRow(title: "The calendar event", symbol: "calendar")
                }
                Text("Only for meetings started during an event. A few lines of the summary and a **fnspeak://** link back to the meeting go at the end of the event's notes. If the calendar syncs, other attendees may see them.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if prefs.calendarAppendSummary && !calendarAccess {
                    HStack {
                        Label("Needs full calendar access.", systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange).font(.callout)
                        Spacer()
                        Button("Allow") {
                            MeetingCalendar.requestAccessIfNeeded { calendarAccess = CalendarNotes.hasAccess }
                            if EKEventStore.authorizationStatus(for: .event) != .notDetermined, !CalendarNotes.hasAccess,
                               let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                    }
                }
            }

            if prefs.meetingAutoExport || prefs.meetingSendToAppleNotes {
                LabeledContent("What to send") {
                    KitSegmented(selection: $prefs.meetingSendContent,
                                 options: MeetingSendContent.allCases.map { ($0.rawValue, $0.label) })
                }
            }
        }
        .onAppear { calendarAccess = CalendarNotes.hasAccess }
    }

    private var appleNotesFolder: String {
        let name = prefs.appleNotesFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? "FnSpeak" : name
    }

    private func setAppleNotes(_ on: Bool) {
        prefs.meetingSendToAppleNotes = on
        // Ask now rather than at the end of the first meeting.
        if on, connectors.appleNotesAccess == .unknown { connectors.connectAppleNotes() }
    }
}

/// "Markdown folder" and where it is, on one line that shortens in the middle.
struct FolderRow: View {
    let path: String

    var body: some View {
        HStack(alignment: .center, spacing: Theme.Space.m) {
            Image(systemName: "folder").font(.system(size: 14)).foregroundStyle(Theme.textSoft).frame(width: 22)
            VStack(alignment: .leading, spacing: 2) {
                Text("Markdown folder").font(.system(size: 13)).foregroundStyle(Theme.text)
                Text(FolderConnection.abbreviated(path)).font(.system(size: 12)).foregroundStyle(Theme.textSoft)
                    .lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: Theme.Space.m)
        }
    }
}

/// A warning under a folder that can't be written to right now.
struct FolderHealthNote: View {
    let path: String
    @ObservedObject private var connectors = ConnectorsModel.shared

    var body: some View {
        if let message = connectors.health(of: path).message {
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(.callout).foregroundStyle(Theme.warning)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}
