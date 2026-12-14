// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// Snippets: trigger phrases that expand to saved text. Added the way a
/// vocabulary word is, from a row that's always at the top and adds on
/// Return; edited in place. The user's own are edited here; team snippets
/// come from sync and can only be changed by their author or a team admin.
struct SnippetsTab: View {
    @ObservedObject var engine: EngineController
    /// For renders: show these instead of reading the engine.
    var preview: [Snippet]?
    @ObservedObject private var account = AccountController.shared
    @ObservedObject private var sync = SyncEngine.shared
    @State private var snippets: [Snippet] = []
    @State private var newTrigger = ""
    @State private var newText = ""
    /// The problem with the trigger being typed; blocks Add while it stands.
    @State private var problem: String?
    @State private var saveError: String?
    @State private var saving = false
    @State private var search = ""
    /// The snippet open for editing in its row.
    @State private var editing: String?
    /// "More room": the add row's text in the full editor.
    @State private var draft: SnippetDraft?
    /// The team snippet awaiting confirmation to be removed.
    @State private var removing: Snippet?
    @FocusState private var triggerFocused: Bool

    private var lists: (personal: [Snippet], team: [Snippet]) { SnippetRules.visible(snippets, query: search) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            AddRow(canAdd: SnippetRules.canAdd(trigger: newTrigger, text: newText, problem: problem, saving: saving), add: add) {
                TextField("Say", text: $newTrigger, prompt: Text("Say this: my calendar link"))
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 210)
                    .focused($triggerFocused)
                    .onSubmit(add)
                    .onChange(of: newTrigger) { saveError = nil; check() }
                TextField("Type", text: $newText, prompt: Text("Type this: https://cal.example.com/sam"), axis: .vertical)
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(1...4)
                    .onSubmit(add)
                    .onChange(of: newText) { saveError = nil }
                Button { draft = SnippetDraft(trigger: newTrigger, text: newText) } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                }
                .help("More room, for longer text on several lines")
                .accessibilityLabel("Open a bigger editor")
            }
            if let message = problem ?? saveError {
                Text(message).font(.callout).foregroundStyle(Theme.critical)
            } else {
                Text("Use two or more words you wouldn't say by accident. Return adds it.")
                    .font(.callout).foregroundStyle(.secondary)
            }

            if !snippets.isEmpty {
                TextField("Search", text: $search).textFieldStyle(.roundedBorder)
            }

            List {
                // A header only to tell yours from a team's: an empty one
                // still draws a blank strip across the top of the list.
                if lists.team.isEmpty {
                    ForEach(lists.personal, id: \.id) { row($0) }
                } else if !lists.personal.isEmpty {
                    Section("Yours") {
                        ForEach(lists.personal, id: \.id) { row($0) }
                    }
                }
                if !lists.team.isEmpty {
                    Section("From your teams") {
                        ForEach(lists.team, id: \.id) { row($0) }
                    }
                }
            }
            .listWell()
            .overlay {
                if lists.personal.isEmpty && lists.team.isEmpty {
                    Text(snippets.isEmpty
                         ? "No snippets yet. Save a phrase like \u{201C}my calendar link\u{201D} with the text it stands for, above."
                         : "No matches.")
                        .foregroundStyle(.secondary).multilineTextAlignment(.center).padding()
                }
            }

            HStack {
                Text("\(snippets.count) \(snippets.count == 1 ? "snippet" : "snippets")").font(.callout).foregroundStyle(.secondary)
                if let message = account.error ?? account.notice {
                    Text(message).font(.callout).foregroundStyle(account.error == nil ? Color.secondary : Color.orange)
                }
                Spacer()
            }
        }
        .padding(.horizontal, Theme.gutter)
        .padding(.bottom, 16)
        .onAppear(perform: reload)
        .onChange(of: engine.status) { reload() }
        .onChange(of: sync.snippetsRevision) { reload() }
        .confirmationDialog(
            "Remove \u{201C}\(removing?.trigger ?? "")\u{201D} from \(removing?.teamName ?? "the team")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            titleVisibility: .visible,
            presenting: removing
        ) { snippet in
            Button("Remove", role: .destructive) { account.removeTeamSnippet(snippet) }
            Button("Cancel", role: .cancel) {}
        } message: { snippet in
            Text("This removes it for everyone on \(snippet.teamName ?? "the team"), and it can't be undone.")
        }
        .sheet(item: $draft) { draft in
            SnippetEditor(draft: draft, engine: engine) {
                // Saved from the add row's bigger editor: the row is done.
                if draft.snippet == nil { newTrigger = ""; newText = "" }
                reload()
            }
        }
    }

    @ViewBuilder private func row(_ snippet: Snippet) -> some View {
        if editing == snippet.id {
            SnippetInlineEditor(draft: SnippetDraft(snippet), engine: engine) {
                editing = nil
                reload()
            } cancel: {
                editing = nil
            }
        } else {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(snippet.trigger)
                    Text(SnippetRules.firstLine(snippet.text))
                        .font(.callout).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                if snippet.team {
                    Text(snippet.shadowed ? "Replaced by yours" : (snippet.teamName ?? "Team"))
                        .font(.caption).foregroundStyle(.secondary)
                }
                if !snippet.team, account.isSignedIn, !account.sharedTeams.isEmpty {
                    Menu {
                        ForEach(account.sharedTeams) { team in
                            Button(team.name) { account.shareSnippet(snippet, with: team) }
                        }
                    } label: { Image(systemName: "person.2") }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                        .help("Share \(snippet.trigger) with a team")
                }
                if !snippet.team || snippet.canEdit {
                    Button { editing = snippet.id } label: { Image(systemName: "pencil") }
                        .buttonStyle(.borderless)
                        .help("Edit \(snippet.trigger)")
                        .accessibilityLabel("Edit \(snippet.trigger)")
                    RemoveButton(name: snippet.trigger) {
                        if snippet.team {
                            removing = snippet
                        } else {
                            engine.removeSnippet(id: snippet.id, completion: reload)
                        }
                    }
                } else {
                    Image(systemName: "lock").foregroundStyle(.tertiary)
                        .help("Only its author or a team admin can change this")
                        .accessibilityLabel("Only its author or a team admin can change this")
                }
            }
            .contentShape(Rectangle())
            .onTapGesture(count: 2) { if !snippet.team || snippet.canEdit { editing = snippet.id } }
        }
    }

    private func check() {
        let trigger = newTrigger
        guard !trigger.trimmingCharacters(in: .whitespaces).isEmpty else { return problem = nil }
        engine.snippetTriggerProblem(trigger, ignoring: nil) { message in
            // Ignore the answer to an older keystroke.
            if trigger == newTrigger { problem = message }
        }
    }

    private func add() {
        guard SnippetRules.canAdd(trigger: newTrigger, text: newText, problem: problem, saving: saving) else { return }
        saving = true
        saveError = nil
        engine.saveSnippet(id: nil, trigger: newTrigger, text: newText) { message in
            saving = false
            if let message {
                // Kept as typed, so nothing is lost.
                saveError = message
            } else {
                newTrigger = ""
                newText = ""
                problem = nil
                triggerFocused = true
                reload()
            }
        }
    }

    private func reload() {
        if let preview { return snippets = preview }
        engine.snippets { snippets = $0 }
    }
}

/// What the Snippets page decides, over plain values.
enum SnippetRules {
    /// Add works once there's a trigger and some text, the trigger has no
    /// problem, and the last add has finished.
    static func canAdd(trigger: String, text: String, problem: String?, saving: Bool) -> Bool {
        problem == nil
            && !saving
            && !trigger.trimmingCharacters(in: .whitespaces).isEmpty
            && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// The user's own snippets and the teams', each in trigger order,
    /// narrowed to those whose trigger or text has `query` in it.
    static func visible(_ snippets: [Snippet], query: String) -> (personal: [Snippet], team: [Snippet]) {
        let query = query.trimmingCharacters(in: .whitespaces)
        let shown = snippets
            .filter { query.isEmpty || $0.trigger.localizedCaseInsensitiveContains(query) || $0.text.localizedCaseInsensitiveContains(query) }
            .sorted { $0.trigger.localizedCaseInsensitiveCompare($1.trigger) == .orderedAscending }
        return (shown.filter { !$0.team }, shown.filter(\.team))
    }

    /// The first line with something on it, for the row.
    static func firstLine(_ text: String) -> String {
        text.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init) ?? ""
    }
}

/// A snippet being edited in its own row: trigger, text on as many lines as
/// it needs, Save and Cancel. Checks the trigger as it's typed, like the add row.
struct SnippetInlineEditor: View {
    @State var draft: SnippetDraft
    let engine: EngineController
    let saved: () -> Void
    let cancel: () -> Void
    @StateObject private var form = SnippetForm()

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            TextField("Trigger", text: $draft.trigger, prompt: Text("my calendar link"))
                .textFieldStyle(.roundedBorder)
                .onChange(of: draft.trigger) { form.saveError = nil; form.check(draft, engine: engine) }
            TextEditor(text: $draft.text)
                .font(.body)
                .frame(minHeight: 60, maxHeight: 160)
                .scrollContentBackground(.hidden)
                .padding(4)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.small).fill(Theme.sunk))
                .onChange(of: draft.text) { form.saveError = nil }
            HStack {
                if let message = form.problem ?? form.saveError {
                    Text(message).font(.callout).foregroundStyle(Theme.critical)
                }
                Spacer()
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Button("Save") { form.save(draft, engine: engine, done: saved) }
                    .disabled(!form.canSave(draft))
            }
        }
        .padding(.vertical, 4)
    }
}

/// Checking and saving a snippet, shared by the row editor and the sheet.
@MainActor
final class SnippetForm: ObservableObject {
    /// The trigger problem found as you type; blocks Save while it stands.
    @Published var problem: String?
    /// What the last save attempt answered with; cleared by the next edit.
    @Published var saveError: String?
    @Published var saving = false

    func canSave(_ draft: SnippetDraft) -> Bool {
        SnippetRules.canAdd(trigger: draft.trigger, text: draft.text, problem: problem, saving: saving)
    }

    /// Triggers are checked as you type. A personal trigger is also checked
    /// against the user's other snippets. A team trigger gets the rules that
    /// need no store (two words, not a command, not an everyday phrase), since
    /// every teammate's app drops a team snippet that breaks them; the server
    /// checks the rest on save, since only it knows the team's others.
    func check(_ draft: SnippetDraft, engine: EngineController) {
        let trigger = draft.trigger
        latest = trigger
        guard !trigger.trimmingCharacters(in: .whitespaces).isEmpty else { return problem = nil }
        if draft.snippet?.team ?? false { return problem = checkSnippetTrigger(trigger: trigger) }
        engine.snippetTriggerProblem(trigger, ignoring: draft.snippet?.id) { [weak self] message in
            // Ignore the answer to an older keystroke.
            guard let self, trigger == self.latest else { return }
            self.problem = message
        }
    }

    private var latest = ""

    func save(_ draft: SnippetDraft, engine: EngineController, done: @escaping () -> Void) {
        guard !saving else { return }
        saving = true
        saveError = nil
        let finish: (String?) -> Void = { [weak self] message in
            self?.saving = false
            if let message { self?.saveError = message } else { done() }
        }
        if let snippet = draft.snippet, snippet.team {
            AccountController.shared.updateTeamSnippet(snippet, trigger: draft.trigger, text: draft.text, completion: finish)
        } else {
            engine.saveSnippet(id: draft.snippet?.id, trigger: draft.trigger, text: draft.text, completion: finish)
        }
    }
}

/// What the editor sheet is working on: a new snippet, or an existing one.
struct SnippetDraft: Identifiable {
    let id = UUID()
    var snippet: Snippet?
    var trigger = ""
    var text = ""

    init() {}

    /// A new snippet, starting from what's typed in the add row.
    init(trigger: String, text: String) {
        self.trigger = trigger
        self.text = text
    }

    init(_ snippet: Snippet) {
        self.snippet = snippet
        trigger = snippet.trigger
        text = snippet.text
    }
}

struct SnippetEditor: View {
    @State var draft: SnippetDraft
    let engine: EngineController
    let saved: () -> Void

    @Environment(\.dismiss) private var dismiss
    /// The trigger problem found as you type; blocks Save while it stands.
    @State private var problem: String?
    /// What the last save attempt answered with; cleared by the next edit.
    @State private var saveError: String?
    @State private var saving = false

    private var isTeam: Bool { draft.snippet?.team ?? false }
    private var canSave: Bool {
        problem == nil
            && !saving
            && !draft.trigger.trimmingCharacters(in: .whitespaces).isEmpty
            && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(draft.snippet == nil ? "New Snippet" : "Edit Snippet").font(.headline)
            TextField("Trigger", text: $draft.trigger, prompt: Text("my calendar link"))
                .onChange(of: draft.trigger) { saveError = nil; check() }
            if let message = problem ?? saveError {
                Text(message).font(.callout).foregroundStyle(.red)
            } else {
                Text("Two or more words you wouldn't say by accident.").font(.callout).foregroundStyle(.secondary)
            }
            TextEditor(text: $draft.text)
                .font(.body)
                .frame(minHeight: 140)
                .border(.separator)
                .onChange(of: draft.text) { saveError = nil }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save", action: save).keyboardShortcut(.defaultAction).disabled(!canSave)
            }
        }
        .padding()
        .frame(width: 420)
    }

    /// Triggers are checked as you type. A personal trigger is also checked
    /// against the user's other snippets. A team trigger gets the rules that
    /// need no store (two words, not a command, not an everyday phrase), since
    /// every teammate's app drops a team snippet that breaks them; the server
    /// checks the rest on save, since only it knows the team's others.
    private func check() {
        let trigger = draft.trigger
        guard !trigger.trimmingCharacters(in: .whitespaces).isEmpty else { return problem = nil }
        if isTeam { return problem = checkSnippetTrigger(trigger: trigger) }
        engine.snippetTriggerProblem(trigger, ignoring: draft.snippet?.id) { message in
            // Ignore the answer to an older keystroke.
            if trigger == draft.trigger { problem = message }
        }
    }

    private func save() {
        guard !saving else { return }
        saving = true
        saveError = nil
        let finish: (String?) -> Void = { message in
            saving = false
            if let message {
                saveError = message
            } else {
                saved()
                dismiss()
            }
        }
        if let snippet = draft.snippet, snippet.team {
            AccountController.shared.updateTeamSnippet(snippet, trigger: draft.trigger, text: draft.text, completion: finish)
        } else {
            engine.saveSnippet(id: draft.snippet?.id, trigger: draft.trigger, text: draft.text, completion: finish)
        }
    }
}
