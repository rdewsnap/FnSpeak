// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct VocabularyTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    @State private var terms: [Term] = []
    @State private var newTerm = ""
    @State private var search = ""
    @State private var filter = "all"
    @State private var notice: String?
    @State private var noticeIsError = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                TextField("Add a name or term", text: $newTerm).textFieldStyle(.roundedBorder).onSubmit(addTerm)
                Button("Add", action: addTerm).disabled(newTerm.trimmingCharacters(in: .whitespaces).isEmpty)
            }

            HStack {
                TextField("Search", text: $search).textFieldStyle(.roundedBorder)
                KitPicker("", selection: $filter) {
                    Text("All sources").tag("all")
                    ForEach(VocabularySource.allCases) { Text($0.label).tag($0.key) }
                }
                .labelsHidden().fixedSize()
            }

            List {
                ForEach(visible, id: \.text) { term in
                    HStack {
                        Text(term.text)
                        Spacer()
                        SourceBadge(source: term.source)
                        Button {
                            engine.removeTerm(term.text)
                            terms.removeAll { $0.text == term.text }
                        } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.borderless)
                            .help("Remove \(term.text)")
                    }
                    .contextMenu { TeamGlossaryMenuItems(term: term.text) }
                }
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .background(RoundedRectangle(cornerRadius: Theme.corner, style: .continuous).fill(Theme.raised))
            .clipShape(RoundedRectangle(cornerRadius: Theme.corner, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Theme.corner, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
            .overlay {
                if visible.isEmpty {
                    Text(terms.isEmpty ? "No terms yet. Add some, import a list, or point FnSpeak at your projects in Context." : "No matches.")
                        .foregroundStyle(.secondary).multilineTextAlignment(.center).padding()
                }
            }

            HStack {
                Text("\(terms.count) terms").foregroundStyle(.secondary).font(.callout)
                if let notice {
                    Text(notice).font(.callout).foregroundStyle(noticeIsError ? Color.orange : Color.secondary)
                }
                Spacer()
                Button("Import…", action: importTerms)
                Button("Export…", action: exportTerms).disabled(terms.isEmpty)
            }

            // MARK: Word packs
            // Shared lists of known names. Your own terms always win over them.
            WordPackChoices(engine: engine)

            // MARK: Learned vocabulary
            // Learned terms list above with their own badge.
            Toggle("Learn from my corrections", isOn: $prefs.learnFromCorrections)
                .help("When you fix a dictated word, FnSpeak reads back just that text, on this Mac, and remembers the spelling.")
        }
        .padding(.horizontal, Theme.gutter)
        .padding(.bottom, 16)
        .onAppear(perform: reload)
        .onChange(of: engine.status) { reload() }
    }

    private var visible: [Term] {
        let query = search.trimmingCharacters(in: .whitespaces)
        return terms
            .filter { filter == "all" || $0.source == filter }
            .filter { query.isEmpty || $0.text.localizedCaseInsensitiveContains(query) }
            .sorted { $0.text.localizedCaseInsensitiveCompare($1.text) == .orderedAscending }
    }

    private func addTerm() {
        let term = newTerm.trimmingCharacters(in: .whitespaces)
        guard !term.isEmpty else { return }
        engine.addTerms([term], source: .user, replacing: false)
        newTerm = ""
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3, execute: reload)
    }

    private func reload() {
        engine.terms { terms = $0 }
    }

    // MARK: - Import and export

    /// One term per line. Blank lines and lines starting with # are skipped.
    private func importTerms() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.plainText, .text]
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let text = try? String(contentsOf: url, encoding: .utf8) else {
            return show("Couldn't read that file as text.", error: true)
        }
        let existing = Set(terms.map { $0.text.lowercased() })
        let incoming = text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") && $0.count <= 80 }
        let fresh = Array(Set(incoming)).filter { !existing.contains($0.lowercased()) }
        guard !fresh.isEmpty else { return show("Nothing new in that file.", error: false) }
        engine.addTerms(fresh, source: .user, replacing: false)
        show("Added \(fresh.count) terms.", error: false)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: reload)
    }

    private func exportTerms() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.plainText]
        panel.nameFieldStringValue = "fnspeak-vocabulary.txt"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let body = terms.map(\.text).sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }.joined(separator: "\n") + "\n"
        do {
            try body.write(to: url, atomically: true, encoding: .utf8)
            show("Exported \(terms.count) terms.", error: false)
        } catch {
            show("Couldn't write the file.", error: true)
        }
    }

    private func show(_ message: String, error: Bool) {
        notice = message
        noticeIsError = error
    }
}

// MARK: - Word packs

/// The word packs, laid out and worded as in the Windows app. Signed in: a
/// checkbox per pack and platform, this Mac's column marked, a dash where a
/// pack isn't for that platform. Signed out only this Mac's column counts,
/// so it's a switch per pack.
private struct WordPackChoices: View {
    @ObservedObject var engine: EngineController
    @ObservedObject private var account = AccountController.shared

    private struct Platform {
        let key: String
        /// The column's heading.
        let name: String
        /// Where a pack is used, for the tooltips.
        let place: String
    }

    /// In the core's `PLATFORMS` order.
    private static let platforms = [
        Platform(key: "macos", name: "Mac", place: "your Mac"),
        Platform(key: "ios", name: "iPhone", place: "your iPhone"),
        Platform(key: "windows", name: "Windows", place: "Windows"),
    ]
    private static let columnWidth: CGFloat = 64

    var body: some View {
        if account.isSignedIn {
            matrix
        } else {
            ownColumn
        }
    }

    private var ownColumn: some View {
        let own = engine.ownPlatform
        let mine = engine.wordPackRows.filter { !Self.cell($0, own).notApplicable }
        return VStack(alignment: .leading, spacing: 10) {
            ForEach(mine, id: \.id) { row in
                Toggle(isOn: Binding(get: { Self.cell(row, own).isOn }, set: { engine.setWordPack(row.id, platform: own, enabled: $0) })) {
                    label(row)
                }
                .help(row.summary)
            }
            if !mine.isEmpty {
                Text("Sign in to choose which packs your Mac, iPhone and PC each use.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private var matrix: some View {
        if !engine.wordPackRows.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Grid(alignment: .leading, horizontalSpacing: 8, verticalSpacing: 6) {
                    GridRow {
                        Text("Word packs").foregroundStyle(.secondary)
                        ForEach(Self.platforms, id: \.key) { platform in
                            VStack(spacing: 0) {
                                Text(platform.name).font(.callout).foregroundStyle(.secondary)
                                if platform.key == engine.ownPlatform {
                                    Text("This Mac").font(.caption.weight(.medium)).foregroundStyle(Theme.accent)
                                }
                            }
                            .frame(width: Self.columnWidth)
                        }
                    }
                    ForEach(engine.wordPackRows, id: \.id) { row in
                        GridRow {
                            label(row).help(row.summary)
                            ForEach(Self.platforms, id: \.key) { platform in
                                cell(row, platform).frame(width: Self.columnWidth)
                            }
                        }
                    }
                }
                Text("Each column is for every device of that kind signed in to your account.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    private func label(_ row: WordPackRow) -> Text {
        Text(WordPackLabel.title(id: row.id, title: row.title)) + Text("  \(row.entries) names").foregroundColor(.secondary)
    }

    @ViewBuilder
    private func cell(_ row: WordPackRow, _ platform: Platform) -> some View {
        let cell = Self.cell(row, platform.key)
        if cell.notApplicable {
            Text("–").foregroundStyle(.tertiary)
                .help("This list isn't for \(platform.name).")
        } else {
            Toggle("", isOn: Binding(get: { cell.isOn }, set: { engine.setWordPack(row.id, platform: platform.key, enabled: $0) }))
                .toggleStyle(.checkbox)
                .labelsHidden()
                .help(tip(row, platform, cell))
        }
    }

    private func tip(_ row: WordPackRow, _ platform: Platform, _ cell: WordPackCell) -> String {
        let place = platform.key == engine.ownPlatform ? "this Mac" : platform.place
        var text = "\(WordPackLabel.title(id: row.id, title: row.title)) on \(place)"
        if case .`default`(let enabled) = cell {
            text += enabled ? " (on unless you turn it off)" : " (off unless you turn it on)"
        }
        return text
    }

    private static func cell(_ row: WordPackRow, _ platform: String) -> WordPackCell {
        switch platform {
        case "macos": return row.macos
        case "ios": return row.ios
        default: return row.windows
        }
    }
}

private extension WordPackCell {
    var notApplicable: Bool {
        if case .notApplicable = self { return true }
        return false
    }

    var isOn: Bool {
        switch self {
        case .notApplicable: return false
        case .`default`(let enabled), .chosen(let enabled): return enabled
        }
    }
}

/// What a word pack's switch says. The pack files name the shipped list
/// "Phone apps", but it is every app and service name people say, from
/// DoorDash to Slack, and it fixes them in any dictation on any device.
enum WordPackLabel {
    static func title(id: String, title: String) -> String {
        switch id {
        case "phone-apps": return "Fix app and service names"
        default: return "Fix names from the \(title) list"
        }
    }
}

// MARK: - Source badges

/// Where a term came from. A new source gets a case here to get a badge.
enum VocabularySource: String, CaseIterable, Identifiable {
    case project, contact, calendar, user, correction, learned

    var id: String { rawValue }
    var key: String { rawValue }

    var label: String {
        switch self {
        case .project: return "Projects"
        case .contact: return "Contacts"
        case .calendar: return "Calendar"
        case .user: return "Manual"
        case .correction: return "Corrections"
        case .learned: return "Learned"
        }
    }

    /// Tooltip on the badge, where the source needs explaining.
    var help: String? {
        switch self {
        case .learned: return "Picked up from a word you fixed after dictating"
        default: return nil
        }
    }

    var color: Color {
        switch self {
        case .project: return .blue
        case .contact: return .green
        case .calendar: return .orange
        case .user: return .gray
        case .correction: return .purple
        case .learned: return Theme.accent
        }
    }
}

private struct SourceBadge: View {
    let source: String

    var body: some View {
        let known = VocabularySource(rawValue: source)
        Text(known?.label ?? source.capitalized)
            .font(.caption2.weight(.medium))
            .padding(.horizontal, 6).padding(.vertical, 2)
            .foregroundStyle(known?.color ?? .gray)
            .background(Capsule().fill((known?.color ?? .gray).opacity(0.15)))
            .help(known?.help ?? "")
    }
}
