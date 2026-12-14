// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import Contacts
import SwiftUI

/// Everything FnSpeak can be connected to. Settings → Connectors is the one
/// place to connect or disconnect each; other pages only show what's
/// connected and point there.
enum ConnectorKind: String, CaseIterable, Identifiable {
    case appleCalendar, googleCalendar, outlookCalendar, contacts, markdownFolder, appleNotes, aiAssistants

    var id: String { rawValue }

    var name: String {
        switch self {
        case .appleCalendar: return "Apple Calendar"
        case .googleCalendar: return "Google Calendar"
        case .outlookCalendar: return "Outlook Calendar"
        case .contacts: return "Contacts"
        case .markdownFolder: return "Obsidian or a Markdown folder"
        case .appleNotes: return "Apple Notes"
        case .aiAssistants: return "AI assistants"
        }
    }

    /// What it's for, in a line.
    var purpose: String {
        switch self {
        case .appleCalendar:
            return "Names meetings, lists who's in them and reminds you before they start. Covers iCloud and the calendars on this Mac."
        case .googleCalendar: return "Reminders and join links for the meetings on your Google calendar."
        case .outlookCalendar: return "Reminders and join links for Outlook and Microsoft 365 meetings."
        case .contacts: return "Spells the names of the people you know the way they're written."
        case .markdownFolder: return "Keep notes and meetings as Markdown files, such as in an Obsidian vault."
        case .appleNotes: return "Send notes and meeting summaries into the Notes app."
        case .aiAssistants: return "Let Claude, ChatGPT, Cursor and other AI tools search your notes and meetings. Runs on this Mac."
        }
    }

    var icon: ConnectorIcon {
        switch self {
        case .appleCalendar: return .app("com.apple.iCal")
        case .googleCalendar: return .logo("google-calendar")
        case .outlookCalendar: return .logo("outlook")
        case .contacts: return .app("com.apple.AddressBook")
        case .markdownFolder: return .symbol("folder")
        case .appleNotes: return .app("com.apple.Notes")
        case .aiAssistants: return .symbol("sparkles")
        }
    }
}

/// Where a connector stands, for its row.
enum ConnectorState: Equatable {
    /// Working. What it's connected to: accounts, calendars or folders.
    case connected([String])
    /// Connected in macOS but switched off in FnSpeak.
    case off([String])
    case notConnected
    /// macOS refused the permission it needs; only System Settings can change that.
    case denied
    /// Connected but not working, and why.
    case problem([String], String)

    var isConnected: Bool {
        switch self {
        case .connected, .problem: return true
        case .off, .notConnected, .denied: return false
        }
    }

    /// The names shown beside the connector's name.
    var tags: [String] {
        switch self {
        case .connected(let tags), .off(let tags), .problem(let tags, _): return tags
        case .notConnected, .denied: return []
        }
    }
}

/// Whether macOS lets FnSpeak read contacts.
enum ContactsAccess: Equatable {
    case allowed, refused, notAsked

    static var current: ContactsAccess {
        switch PersonalAccess.contactsStatus() {
        case .notDetermined: return .notAsked
        case .denied, .restricted: return .refused
        default: return .allowed
        }
    }
}

/// How each connector's state follows from what macOS and the settings
/// say. Plain values in, so it can be checked without a Mac's accounts.
enum ConnectorStates {
    /// Apple Calendar is FnSpeak's way into every calendar on this Mac:
    /// connected once macOS allows it, showing the iCloud and on-this-Mac
    /// accounts. Off when every one of those is switched off in FnSpeak.
    static func appleCalendar(access: CalendarAccountList.Access, accounts: [CalendarAccount], ignored: [String]) -> ConnectorState {
        switch access {
        case .refused: return .denied
        case .notAsked: return .notConnected
        case .allowed:
            let own = accounts.filter { $0.service == .other }
            guard !own.isEmpty else { return .connected([]) }
            let used = own.filter { !ignored.contains($0.id) }
            return used.isEmpty ? .off(own.map(\.label)) : .connected(used.map(\.label))
        }
    }

    /// Google and Outlook: connected when macOS has an account of that kind
    /// and FnSpeak may read calendars.
    static func calendarService(_ service: CalendarAccount.Service, access: CalendarAccountList.Access,
                                accounts: [CalendarAccount], ignored: [String]) -> ConnectorState {
        if access == .refused { return .denied }
        let mine = accounts.filter { $0.service == service }
        guard access == .allowed, !mine.isEmpty else { return .notConnected }
        let used = mine.filter { !ignored.contains($0.id) }
        return used.isEmpty ? .off(mine.map(\.label)) : .connected(used.map(\.label))
    }

    /// Contacts are connected when macOS allows them and FnSpeak reads their names.
    static func contacts(_ access: ContactsAccess, indexing: Bool) -> ConnectorState {
        switch access {
        case .refused: return .denied
        case .notAsked: return .notConnected
        case .allowed: return indexing ? .connected([]) : .notConnected
        }
    }

    /// The folder: connected while notes or meetings use one, with a
    /// problem when a folder in use is missing or can't be written to.
    static func folder(_ connection: FolderConnection, health: (String) -> FolderHealth) -> ConnectorState {
        guard connection.isConnected else { return .notConnected }
        var paths: [String] = []
        if !connection.notesFolder.isEmpty { paths.append(connection.notesFolder) }
        if connection.sendMeetings, !paths.contains(connection.meetingsTarget) { paths.append(connection.meetingsTarget) }
        let names = paths.map(FolderConnection.name)
        for path in paths {
            if let message = health(path).message { return .problem(names, message) }
        }
        return .connected(names)
    }

    /// Apple Notes is connected once macOS lets FnSpeak add to it. Before
    /// it has asked, macOS can't say, so it counts as not connected.
    static func appleNotes(_ access: AppleNotes.Access, folder: String) -> ConnectorState {
        let name = folder.trimmingCharacters(in: .whitespacesAndNewlines)
        switch access {
        case .allowed: return .connected([name.isEmpty ? "FnSpeak" : name])
        case .refused: return .denied
        case .unknown: return .notConnected
        }
    }

    static func aiAssistants(connected: Bool) -> ConnectorState {
        connected ? .connected([]) : .notConnected
    }
}

/// The live connectors: their states, kept current, and what connecting
/// and disconnecting each one does. Settings → Connectors draws this, and
/// any other step that offers a connector (onboarding's, say) calls the same
/// `connect` and `disconnect`, so they behave the same everywhere.
final class ConnectorsModel: ObservableObject {
    static let shared = ConnectorsModel()

    @Published private(set) var contactsAccess = ContactsAccess.current
    @Published private(set) var appleNotesAccess = AppleNotes.Access.unknown
    @Published private(set) var assistantConnected = false
    /// The calendar row whose Connect was just pressed, to say what to do next.
    @Published var guiding: CalendarAccount.Service?

    let calendars = CalendarAccountList.shared
    private let prefs = Preferences.shared
    private let contacts = CNContactStore()
    private var observer: NSObjectProtocol?
    private var reads = 0
    private lazy var folders = FolderHealthMonitor { [weak self] in self?.objectWillChange.send() }

    /// The folder's state as last seen, looked at again in the background.
    func health(of path: String) -> FolderHealth { folders.health(of: path) }

    /// Read everything again, and keep reading whenever FnSpeak comes back
    /// to the front, which is when a change in System Settings shows up.
    func start() {
        calendars.start()
        refresh()
        guard observer == nil else { return }
        observer = NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
            self?.refresh()
        }
    }

    func refresh() {
        contactsAccess = ContactsAccess.current
        calendars.refresh()
        // Both can keep the caller waiting, so neither is read here. Only the
        // newest answer counts.
        reads += 1
        let read = reads
        AppleNotes.readAccess { [weak self] access in
            guard let self, self.reads == read else { return }
            if self.appleNotesAccess != access { self.appleNotesAccess = access }
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let connected = MCPSetup.isConnected
            DispatchQueue.main.async { [weak self] in
                guard let self, self.reads == read else { return }
                if self.assistantConnected != connected { self.assistantConnected = connected }
            }
        }
    }

    func state(_ kind: ConnectorKind) -> ConnectorState {
        let ignored = prefs.calendarIgnoredAccounts
        switch kind {
        case .appleCalendar: return ConnectorStates.appleCalendar(access: calendars.access, accounts: calendars.accounts, ignored: ignored)
        case .googleCalendar: return ConnectorStates.calendarService(.google, access: calendars.access, accounts: calendars.accounts, ignored: ignored)
        case .outlookCalendar: return ConnectorStates.calendarService(.outlook, access: calendars.access, accounts: calendars.accounts, ignored: ignored)
        case .contacts: return ConnectorStates.contacts(contactsAccess, indexing: prefs.indexContacts)
        case .markdownFolder: return ConnectorStates.folder(.current) { health(of: $0) }
        case .appleNotes: return ConnectorStates.appleNotes(appleNotesAccess, folder: prefs.appleNotesFolder)
        case .aiAssistants: return ConnectorStates.aiAssistants(connected: assistantConnected)
        }
    }

    // MARK: - Connecting

    /// The next step towards connecting `kind`. Some finish here (Contacts,
    /// Apple Notes); calendars may open System Settings to add an account;
    /// the folder asks for one; AI assistants open their own page.
    func connect(_ kind: ConnectorKind, indexer: PersonalIndexer? = nil) {
        switch kind {
        case .appleCalendar:
            guiding = nil
            if calendars.access == .allowed { UpcomingMeetings.openInternetAccounts() } else { connectCalendars() }
        case .googleCalendar, .outlookCalendar:
            let service: CalendarAccount.Service = kind == .googleCalendar ? .google : .outlook
            guiding = calendars.access == .allowed ? service : nil
            connectCalendars()
        case .contacts: connectContacts(indexer: indexer)
        case .markdownFolder: chooseFolder()
        case .appleNotes: connectAppleNotes()
        case .aiAssistants: SettingsRouter.shared.tab = .mcp
        }
    }

    /// Stop using `kind`. What macOS allowed stays allowed (only System
    /// Settings can take that back); FnSpeak stops reading or writing.
    func disconnect(_ kind: ConnectorKind) {
        switch kind {
        case .appleCalendar:
            setUsed(calendars.accounts(for: .other), false)
        case .googleCalendar:
            setUsed(calendars.accounts(for: .google), false)
        case .outlookCalendar:
            setUsed(calendars.accounts(for: .outlook), false)
        case .contacts:
            prefs.indexContacts = false
        case .markdownFolder:
            FolderConnection.current.disconnecting().save(to: prefs)
        case .appleNotes:
            prefs.meetingSendToAppleNotes = false
        case .aiAssistants:
            SettingsRouter.shared.tab = .mcp
        }
        objectWillChange.send()
    }

    /// Ask macOS for calendars, open the setting that was refused, or open
    /// where accounts are added.
    private func connectCalendars() {
        calendars.connect()
    }

    /// Switch calendar accounts on or off in FnSpeak, leaving them in macOS.
    func setUsed(_ accounts: [CalendarAccount], _ used: Bool) {
        let ids = Set(accounts.map(\.id))
        var ignored = prefs.calendarIgnoredAccounts.filter { !ids.contains($0) }
        if !used { ignored.append(contentsOf: ids.sorted()) }
        prefs.calendarIgnoredAccounts = ignored
        UpcomingMeetings.shared.refresh()
        objectWillChange.send()
    }

    func connectContacts(indexer: PersonalIndexer?) {
        switch contactsAccess {
        case .refused:
            Self.openPrivacy("Privacy_Contacts")
        case .notAsked, .allowed:
            guard PersonalAccess.contactsStatus() != .denied else { return }
            contacts.requestAccess(for: .contacts) { granted, _ in
                DispatchQueue.main.async {
                    self.contactsAccess = ContactsAccess.current
                    guard granted else { return }
                    self.prefs.indexContacts = true
                    indexer?.indexContacts()
                }
            }
        }
    }

    func connectAppleNotes() {
        if appleNotesAccess == .refused { return AppleNotes.openAutomationSettings() }
        AppleNotes.requestAccess { [weak self] access in
            // A look begun while macOS was asking is out of date.
            self?.reads += 1
            self?.appleNotesAccess = access
        }
    }

    /// Ask for the folder. Notes go there straight away, as they did when the
    /// folder was chosen under Notes; meetings follow it unless they have a
    /// folder of their own.
    func chooseFolder() {
        let connection = FolderConnection.current
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = "Use This Folder"
        panel.message = "Choose a folder for your notes and meetings as Markdown files, such as a folder in your Obsidian vault."
        if connection.isConnected { panel.directoryURL = URL(fileURLWithPath: connection.mainFolder, isDirectory: true) }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        connection.connecting(url.path).save(to: prefs)
        NotesStore.shared.exportAll { _ in }
        objectWillChange.send()
    }

    /// A folder for meetings other than the notes one.
    func chooseMeetingsFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Use for Meetings"
        panel.directoryURL = URL(fileURLWithPath: FolderConnection.current.meetingsTarget, isDirectory: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        prefs.meetingExportFolder = url.path
        objectWillChange.send()
    }

    static func openPrivacy(_ pane: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }

    /// The System Settings pane that holds a refused permission, by connector.
    static func openPermission(for kind: ConnectorKind) {
        switch kind {
        case .appleCalendar, .googleCalendar, .outlookCalendar: openPrivacy("Privacy_Calendars")
        case .contacts: openPrivacy("Privacy_Contacts")
        case .appleNotes: AppleNotes.openAutomationSettings()
        case .markdownFolder, .aiAssistants: break
        }
    }

    /// What to say under a row that isn't working, or isn't connected and
    /// has something specific to do next.
    func note(_ kind: ConnectorKind) -> String? {
        switch state(kind) {
        case .denied:
            switch kind {
            case .appleCalendar:
                return "FnSpeak isn't allowed to read calendars. Switch it on in System Settings → Privacy & Security → Calendars."
            case .googleCalendar, .outlookCalendar:
                return "Needs calendar access, the same as Apple Calendar."
            case .contacts:
                return "FnSpeak isn't allowed to read contacts. Switch it on in System Settings → Privacy & Security → Contacts."
            case .appleNotes:
                return "FnSpeak isn't allowed to add to Notes. Switch it on under FnSpeak in Automation settings."
            case .markdownFolder, .aiAssistants:
                return nil
            }
        case .problem(_, let message):
            return message
        case .notConnected:
            if (kind == .googleCalendar && guiding == .google) || (kind == .outlookCalendar && guiding == .outlook) {
                let account = kind == .googleCalendar ? "Google" : "Microsoft Exchange"
                return "In System Settings, choose Add Account, then \(account), and leave Calendars switched on. This row updates when it's there."
            }
            if kind == .appleNotes {
                return "macOS asks whether FnSpeak may add to Notes the first time. Connect asks now."
            }
            return nil
        case .connected, .off:
            return nil
        }
    }
}
