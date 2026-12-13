// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

struct ConnectorsTab: View {
    /// For Contacts: connecting reads their names in straight away.
    var indexer: PersonalIndexer?
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject private var model = ConnectorsModel.shared
    @ObservedObject private var calendars = CalendarAccountList.shared
    @State private var secret = ""
    @State private var testing = false
    @State private var testResult: (ok: Bool, message: String)?

    var body: some View {
        KitForm {
            CardsSection(title: "Calendars", footer: "Calendars are read through macOS, on this Mac, and FnSpeak never signs in to Google or Microsoft. With FnSpeak Cloud or your own model, a meeting's title and attendees go with its transcript to write the summary, and names can go with dictations to help spell them. With Sync on, meeting titles sync to your account.") {
                row(.appleCalendar)
                row(.googleCalendar)
                row(.outlookCalendar)
            }
            CardsSection(title: "People") {
                row(.contacts)
            }
            CardsSection(title: "Notes and meetings") {
                row(.markdownFolder)
                row(.appleNotes)
                row(.aiAssistants)
            }
            webhook
            shortcuts
        }
        .onAppear {
            secret = prefs.webhookSecret ?? ""
            model.start()
        }
        .onChange(of: calendars.accounts) { _, _ in
            // The account that was being added has arrived.
            if let guiding = model.guiding, !calendars.accounts(for: guiding).isEmpty { model.guiding = nil }
        }
    }

    // MARK: - One row per connector

    private func row(_ kind: ConnectorKind) -> some View {
        let state = model.state(kind)
        return ConnectorCard(icon: kind.icon, name: kind.name, tags: state.tags, detail: kind.purpose,
                             note: model.note(kind), noteIsWarning: state == .denied || isProblem(state)) {
            trailing(kind, state)
        } extra: {
            extra(kind, state)
        }
    }

    private func isProblem(_ state: ConnectorState) -> Bool {
        if case .problem = state { return true }
        return false
    }

    @ViewBuilder private func trailing(_ kind: ConnectorKind, _ state: ConnectorState) -> some View {
        switch state {
        case .connected:
            ConnectedMark()
            options(kind)
        case .problem:
            KitTag(text: "Needs attention", kind: .warning)
            options(kind)
        case .off:
            KitTag(text: "Off")
            options(kind)
        case .notConnected:
            Button(kind == .aiAssistants ? "Set Up" : "Connect") { model.connect(kind, indexer: indexer) }
        case .denied:
            // The way to fix it sits under the note, where there's room.
            KitTag(text: "Not allowed", kind: .warning)
        }
    }

    /// The menu on a connected row: what can be changed, and how to disconnect.
    private func options(_ kind: ConnectorKind) -> some View {
        Menu {
            switch kind {
            case .appleCalendar, .googleCalendar, .outlookCalendar:
                let service: CalendarAccount.Service = kind == .googleCalendar ? .google : kind == .outlookCalendar ? .outlook : .other
                ForEach(calendars.accounts(for: service)) { account in
                    let off = prefs.calendarIgnoredAccounts.contains(account.id)
                    Button(off ? "Use \(account.label)" : "Stop using \(account.label)") { model.setUsed([account], off) }
                }
                Divider()
                if kind == .appleCalendar {
                    Button("Add an account…") { UpcomingMeetings.openInternetAccounts() }
                    Button("Calendar access in System Settings…") { ConnectorsModel.openPermission(for: kind) }
                } else {
                    Button("Manage in System Settings…") { UpcomingMeetings.openInternetAccounts() }
                }
            case .contacts:
                Button("Read names again") { indexer?.indexContacts() }
                Divider()
                Button("Disconnect") { model.disconnect(kind) }
            case .markdownFolder:
                Button("Choose another folder…") { model.chooseFolder() }
                Button("Use a different folder for meetings…") { model.chooseMeetingsFolder() }
                Button("Show in Finder") {
                    NSWorkspace.shared.open(URL(fileURLWithPath: FolderConnection.current.mainFolder, isDirectory: true))
                }
                Divider()
                Button("Disconnect") { model.disconnect(kind) }
            case .appleNotes:
                Button("Automation settings…") { AppleNotes.openAutomationSettings() }
                if prefs.meetingSendToAppleNotes {
                    Divider()
                    Button("Stop sending meetings") { model.disconnect(kind) }
                }
            case .aiAssistants:
                Button("Manage…") { SettingsRouter.shared.tab = .mcp }
            }
        } label: {
            Image(systemName: "ellipsis").frame(width: 26, height: 26).contentShape(Rectangle())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel("\(kind.name) options")
    }

    /// Settings that belong to one connector, under its row.
    @ViewBuilder private func extra(_ kind: ConnectorKind, _ state: ConnectorState) -> some View {
        if state == .denied {
            Button("Open System Settings") { ConnectorsModel.openPermission(for: kind) }
        }
        switch kind {
        case .markdownFolder where state.isConnected:
            let folder = FolderConnection.current
            VStack(alignment: .leading, spacing: Theme.Space.xs) {
                Text("Send here").font(Theme.Fonts.caption).foregroundStyle(Theme.textSoft)
                HStack(spacing: Theme.Space.l) {
                    Toggle("Notes", isOn: Binding(
                        get: { folder.notesGoThere },
                        set: { on in
                            if folder.notesFolder.isEmpty { return model.chooseFolder() }
                            prefs.notesSendToFolder = on
                            if on { NotesStore.shared.exportAll { _ in } }
                        }))
                        .toggleStyle(.kitCheckbox)
                    Toggle("Meetings", isOn: Binding(get: { folder.sendMeetings }, set: { folder.sendingMeetings($0).save(to: prefs) }))
                        .toggleStyle(.kitCheckbox)
                }
                if !folder.notesFolder.isEmpty {
                    Text("Notes: \(FolderConnection.abbreviated(folder.notesFolder))")
                        .font(Theme.Fonts.caption).foregroundStyle(Theme.textFaint).lineLimit(1).truncationMode(.middle)
                }
                if folder.sendMeetings {
                    Text("Meetings: \(FolderConnection.abbreviated(folder.meetingsTarget))")
                        .font(Theme.Fonts.caption).foregroundStyle(Theme.textFaint).lineLimit(1).truncationMode(.middle)
                }
            }
        case .appleNotes:
            LabeledContent("Put them in this Notes folder") {
                TextField("Folder", text: $prefs.appleNotesFolder, prompt: Text("FnSpeak"))
                    .frame(width: 180)
            }
            .font(Theme.Fonts.support)
        default:
            EmptyView()
        }
    }

    // MARK: - Sections

    private var webhook: some View {
        KitSection(title: "Webhook") {
            TextField("URL", text: $prefs.webhookURL, prompt: Text("https://example.com/hooks/fnspeak"))
            SecureField("Secret", text: $secret)
                .onSubmit { prefs.webhookSecret = secret }
            ForEach(Webhook.Event.allCases, id: \.rawValue) { event in
                Toggle(event.rawValue, isOn: eventBinding(event))
                    .disabled(Webhook.endpoint == nil)
            }
            HStack {
                Button("Save secret") { prefs.webhookSecret = secret }
                    .disabled(secret == (prefs.webhookSecret ?? ""))
                Button("Send test", action: sendTest).disabled(Webhook.endpoint == nil || testing)
                if testing { ProgressView().controlSize(.small) }
                if let testResult {
                    Label(testResult.message, systemImage: testResult.ok ? "checkmark.circle.fill" : "xmark.octagon.fill")
                        .foregroundStyle(testResult.ok ? Color.green : Color.red).font(.callout)
                }
            }
            Text("Each event is a JSON POST: **event**, **sent_at** and **data** (the note or meeting). With a secret, **X-FnSpeak-Signature** is `sha256=` and the HMAC-SHA256 of the body. Failed posts are retried twice. note.updated is sent once you stop typing.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if !prefs.webhookURL.isEmpty && Webhook.endpoint == nil {
                Text("That doesn't look like an http or https URL.").font(.callout).foregroundStyle(.orange)
            }
        }
    }

    private var shortcuts: some View {
        KitSection(title: "Shortcuts and links") {
            Toggle("Let other apps control FnSpeak with fnspeak:// links", isOn: $prefs.urlCommandsEnabled)
            VStack(alignment: .leading, spacing: 3) {
                ForEach(Self.links, id: \.0) { link, what in
                    HStack(alignment: .firstTextBaseline) {
                        Text(link).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                        Spacer()
                        Text(what).font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            Text("The Shortcuts app also lists **Start Meeting**, **Stop Meeting**, **Create Note** and **Get Last Dictation** under FnSpeak.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private static let links: [(String, String)] = [
        ("fnspeak://note?text=…", "Save a note"),
        ("fnspeak://meeting/start?title=…", "Start a meeting"),
        ("fnspeak://meeting/stop", "Stop the meeting"),
        ("fnspeak://dictate", "Start or finish dictating"),
    ]

    // MARK: - Helpers

    private func eventBinding(_ event: Webhook.Event) -> Binding<Bool> {
        Binding(
            get: { !prefs.webhookDisabledEvents.contains(event.rawValue) },
            set: { on in
                var disabled = prefs.webhookDisabledEvents.filter { $0 != event.rawValue }
                if !on { disabled.append(event.rawValue) }
                prefs.webhookDisabledEvents = disabled
            }
        )
    }

    private func sendTest() {
        prefs.webhookSecret = secret
        testing = true
        testResult = nil
        Webhook.send("ping", data: ["message": "Test from FnSpeak settings"]) { status, error in
            testing = false
            if let status {
                testResult = ((200..<300).contains(status), "HTTP \(status)")
            } else {
                testResult = (false, error?.localizedDescription ?? "No answer")
            }
        }
    }

}

/// One thing FnSpeak can be connected to: what it is, what it's for, and
/// on the right either the way to connect it or the sign that it is.
/// Anything that belongs to it alone (a folder's choices, say) goes under.
struct ConnectorCard<Trailing: View, Extra: View>: View {
    let icon: ConnectorIcon
    let name: String
    /// What's connected (accounts, calendars, folders), shown beside the name.
    let tags: [String]
    let detail: String
    var note: String?
    /// The note is a problem or a refusal, not just the next step.
    var noteIsWarning = true
    @ViewBuilder var trailing: Trailing
    @ViewBuilder var extra: Extra

    var body: some View {
        Card {
            VStack(alignment: .leading, spacing: Theme.Space.m) {
                HStack(alignment: .center, spacing: Theme.Space.m) {
                    icon
                    VStack(alignment: .leading, spacing: Theme.Space.xs) {
                        // Wraps under the name when the row is narrow.
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: Theme.Space.s) { title; tagList }
                            VStack(alignment: .leading, spacing: Theme.Space.xs) { title; HStack(spacing: Theme.Space.s) { tagList } }
                        }
                        Text(detail).font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                            .fixedSize(horizontal: false, vertical: true)
                        if let note {
                            Label(note, systemImage: noteIsWarning ? "exclamationmark.triangle.fill" : "info.circle")
                                .font(Theme.Fonts.support).foregroundStyle(noteIsWarning ? Theme.warning : Theme.textSoft)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.top, 2)
                        }
                    }
                    Spacer(minLength: Theme.Space.m)
                    HStack(spacing: Theme.Space.s) { trailing }
                }
                extra.padding(.leading, 32 + Theme.Space.m)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(name)
    }

    private var title: some View {
        Text(name).font(Theme.Fonts.heading).foregroundStyle(Theme.text)
    }

    private var tagList: some View {
        ForEach(tags, id: \.self) { tag in
            Text(tag)
                .font(Theme.Fonts.caption).foregroundStyle(Theme.textSoft)
                .lineLimit(1).truncationMode(.middle)
                .padding(.horizontal, 7).padding(.vertical, 2)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.small, style: .continuous).fill(Theme.sunk))
        }
    }
}

extension ConnectorCard where Extra == EmptyView {
    init(icon: ConnectorIcon, name: String, tags: [String], detail: String, note: String? = nil,
         noteIsWarning: Bool = true, @ViewBuilder trailing: () -> Trailing) {
        self.init(icon: icon, name: name, tags: tags, detail: detail, note: note, noteIsWarning: noteIsWarning,
                  trailing: trailing) { EmptyView() }
    }
}

/// The tick on a connector that's working.
struct ConnectedMark: View {
    var body: some View {
        Image(systemName: "checkmark")
            .font(.system(size: 11, weight: .bold))
            .foregroundStyle(Theme.good)
            .frame(width: 24, height: 24)
            .background(Circle().fill(Theme.good.opacity(0.12)))
            .overlay(Circle().strokeBorder(Theme.good.opacity(0.5), lineWidth: 1))
            .accessibilityLabel("Connected")
    }
}

/// What stands for a connector: the service's own logo, an app's icon, or
/// a plain symbol when it isn't one company's product.
enum ConnectorIcon: View {
    /// A logo bundled with the app, by file name. Logos are kept exactly as
    /// their owners publish them, on an opaque white plate, so they look the
    /// same in light and dark.
    case logo(String)
    /// The icon of an app on this Mac, by bundle id.
    case app(String)
    case symbol(String)

    private static let side: CGFloat = 32
    private static var cache: [String: NSImage] = [:]

    private static func bundled(_ name: String) -> NSImage? {
        if let hit = cache[name] { return hit }
        guard let url = Bundle.main.url(forResource: name, withExtension: "png"), let image = NSImage(contentsOf: url) else { return nil }
        cache[name] = image
        return image
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Theme.Radius.small, style: .continuous)
        switch self {
        case .logo(let name):
            if let image = Self.bundled(name) {
                Image(nsImage: image).resizable().interpolation(.high)
                    .frame(width: Self.side, height: Self.side)
                    .clipShape(shape)
                    .overlay(shape.strokeBorder(Theme.line, lineWidth: 1))
                    .accessibilityHidden(true)
            } else {
                // A build without the app bundle, such as `swift build` alone.
                ConnectorIcon.symbol("calendar")
            }
        case .app(let bundleId):
            if let image = AppIcons.icon(bundleId) {
                Image(nsImage: image).resizable().interpolation(.high)
                    .frame(width: Self.side, height: Self.side)
                    .accessibilityHidden(true)
            } else {
                ConnectorIcon.symbol("calendar")
            }
        case .symbol(let name):
            Image(systemName: name)
                .font(.system(size: 15))
                .foregroundStyle(Theme.text)
                .frame(width: Self.side, height: Self.side)
                .background(shape.fill(Theme.sunk))
                .accessibilityHidden(true)
        }
    }
}
