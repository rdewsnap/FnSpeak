// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// One note: title, tags, and the Markdown body as plain text, with a
/// rendered preview. Edits save on their own a moment after you stop typing.
struct NoteEditorView: View {
    let note: Note
    @ObservedObject var model: NotesWindowModel

    @State private var title: String
    @State private var bodyText: String
    @State private var tagsText: String
    @State private var dirty = false
    @State private var saveToken = 0
    @AppStorage("notesPreview", store: AppDefaults.shared) private var preview = false
    /// "Sent to Apple Notes" and the like, shown for a moment under the
    /// buttons so every click visibly lands.
    @State private var flash: Flash?

    private let store = NotesStore.shared

    init(note: Note, model: NotesWindowModel) {
        self.note = note
        self.model = model
        _title = State(initialValue: note.title)
        _bodyText = State(initialValue: note.bodyMd)
        _tagsText = State(initialValue: Self.tagsString(note.tags))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // This note's actions, in the page instead of the window's top bar.
            HStack(spacing: 2) {
                Spacer()
                actions
            }
            .labelStyle(.iconOnly)
            .buttonStyle(KitButtonStyle(kind: .quiet, size: .small))
            .padding(.horizontal, Theme.Space.m)
            .padding(.top, Theme.Space.s)
            .overlay(alignment: .bottomTrailing) {
                if let flash {
                    FlashLabel(flash: flash)
                        .padding(.trailing, Theme.Space.m)
                        .offset(y: 30)
                        .transition(.opacity)
                        .allowsHitTesting(false)
                }
            }
            .zIndex(1)

            TextField("Title (leave empty to have one written)", text: $title)
                .textFieldStyle(.plain)
                .font(.system(size: 20, weight: .semibold))
                .padding(.horizontal, 20)
                .padding(.top, 4)

            HStack(spacing: 6) {
                Image(systemName: "number").foregroundStyle(.tertiary)
                TextField("Add tags", text: $tagsText)
                    .textFieldStyle(.plain)
                Spacer()
                Text(meta).foregroundStyle(.tertiary)
            }
            .font(.callout)
            .padding(.horizontal, 20)
            .padding(.vertical, 8)

            Divider()

            if preview {
                ScrollView {
                    MarkdownPreview(text: bodyText, onToggleTask: toggleTask)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 20)
                        .padding(.vertical, 14)
                }
            } else {
                TextEditor(text: $bodyText)
                    .font(.system(size: 14))
                    .scrollContentBackground(.hidden)
                    .padding(.horizontal, 15)
                    .padding(.vertical, 10)
            }
        }
        .background(Theme.page)
        .onChange(of: title) { changed() }
        .onChange(of: bodyText) { changed() }
        .onChange(of: tagsText) { changed() }
        .onChange(of: note.updatedAt) { refreshFromStore() }
        .onAppear { model.editorAppeared(note.id) { saveNow() } }
        .onDisappear {
            saveNow()
            model.editorDisappeared(note.id)
        }
    }

    @ViewBuilder private var actions: some View {
        Group {
            Button { preview.toggle() } label: { Label("Preview", systemImage: preview ? "eye.fill" : "eye") }
                .help(preview ? "Edit Markdown" : "Show preview")
            Button { model.togglePin(note) } label: {
                Label(note.pinned ? "Unpin" : "Pin", systemImage: note.pinned ? "pin.slash" : "pin")
            }
            .help(note.pinned ? "Unpin" : "Pin to the top")
            Button { saveNow(); Pasteboard.copy(currentNote.markdown); show(.done("Copied as Markdown")) } label: {
                Label("Copy as Markdown", systemImage: "doc.on.doc")
            }
            .help("Copy as Markdown")
            exportMenu
            ShareWithTeamMenu(kind: .note, localId: note.id)
            Button(role: .destructive) { model.delete(note) } label: { Label("Delete", systemImage: "trash") }
                .help("Delete note")
        }
    }

    /// Everything that takes the note out of the app, as on a meeting's page.
    private var exportMenu: some View {
        Menu {
            Button("Save Markdown…", action: saveMarkdown)
            if NoteExporter.folder != nil {
                Button("Show in Export Folder", action: revealInFinder)
            }
            Button("Send to Apple Notes", action: sendToAppleNotes)
        } label: {
            Label("Export", systemImage: "square.and.arrow.up")
        }
        .menuIndicator(.hidden)
        .fixedSize()
        .help("Save, show or send this note")
    }

    private var meta: String {
        let created = Date(timeIntervalSince1970: TimeInterval(note.createdAt))
        let source: String
        switch note.source {
        case .quick: source = "Quick note"
        case .dictation: source = "From dictation"
        case .meeting: source = "From a meeting"
        }
        return "\(source) · \(created.formatted(date: .abbreviated, time: .shortened))"
    }

    /// What's on screen, as a note.
    private var currentNote: Note {
        var copy = note
        copy.title = title
        copy.bodyMd = bodyText
        copy.tags = tags
        return copy
    }

    /// Tags typed in the field plus `#tags` in the body.
    private var tags: [String] {
        var result: [String] = []
        let typed = tagsText.split { $0 == "," || $0.isWhitespace }
            .map { $0.trimmingCharacters(in: CharacterSet(charactersIn: "#")).lowercased() }
        for tag in typed + NoteText.tags(in: bodyText) where !tag.isEmpty && !result.contains(tag) {
            result.append(tag)
        }
        return result
    }

    private static func tagsString(_ tags: [String]) -> String {
        tags.joined(separator: ", ")
    }

    private func changed() {
        guard title != note.title || bodyText != note.bodyMd || Set(tags) != Set(note.tags) else { return }
        dirty = true
        saveToken += 1
        let token = saveToken
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) {
            if token == saveToken { saveNow() }
        }
    }

    private func saveNow() {
        guard dirty else { return }
        dirty = false
        let input = NoteInput(
            title: title.trimmingCharacters(in: .whitespacesAndNewlines),
            bodyMd: bodyText,
            source: note.source,
            meetingId: note.meetingId,
            tags: tags,
            pinned: note.pinned
        )
        store.update(id: note.id, input)
    }

    /// The stored note changed (a save landed, or a title was written for
    /// it); show that unless there are edits on the way.
    private func refreshFromStore() {
        guard !dirty else { return }
        if title != note.title { title = note.title }
        if bodyText != note.bodyMd { bodyText = note.bodyMd }
        if Set(tags) != Set(note.tags) { tagsText = Self.tagsString(note.tags) }
    }

    private func revealInFinder() {
        saveNow()
        store.export(currentNote) { result in
            switch result {
            case .success(let url):
                NSWorkspace.shared.activateFileViewerSelecting([url])
                show(.done("Exported to \(url.deletingLastPathComponent().lastPathComponent)"))
            case .failure:
                show(.failed("Couldn't write the file. Check the export folder in Settings → Notes."))
            }
        }
    }

    private func saveMarkdown() {
        saveNow()
        let note = currentNote
        let panel = NSSavePanel()
        panel.directoryURL = NoteExporter.connectedFolder
            ?? FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
        panel.nameFieldStringValue = NoteExporter.saveName(for: note)
        panel.allowedContentTypes = [UTType(filenameExtension: "md") ?? .plainText]
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        // Not FnSpeak's file: no id in it, so the export folder's cleanup
        // leaves it alone even when it's saved in that folder.
        let text = NoteExporter.document(for: note, owned: false)
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try text.write(to: url, atomically: true, encoding: .utf8) }
            DispatchQueue.main.async {
                switch result {
                case .success: show(.done("Saved \(url.lastPathComponent)"))
                case .failure(let error):
                    Log.error("Couldn't save note \(note.id): \(error.localizedDescription)")
                    show(.failed("Couldn't save there. Try another folder."))
                }
            }
        }
    }

    private func sendToAppleNotes() {
        saveNow()
        let note = currentNote
        show(.working("Sending to Apple Notes…"))
        // Failures still get the alert with what to do about them.
        AppleNotes.sendShowingErrors(title: note.title, markdown: note.bodyMd) { ok in
            if ok { show(.done("Sent to Apple Notes")) } else { withAnimation { flash = nil } }
        }
    }

    private func show(_ message: Flash) {
        withAnimation { flash = message }
        guard !message.isWorking else { return }
        let seconds: Double = message.isError ? 5 : 2.5
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
            withAnimation { if flash == message { flash = nil } }
        }
    }

    private func toggleTask(line: Int) {
        var lines = bodyText.components(separatedBy: "\n")
        guard lines.indices.contains(line) else { return }
        if let r = lines[line].range(of: "- [ ] ") {
            lines[line].replaceSubrange(r, with: "- [x] ")
        } else if let r = lines[line].range(of: "- [x] ") ?? lines[line].range(of: "- [X] ") {
            lines[line].replaceSubrange(r, with: "- [ ] ")
        }
        bodyText = lines.joined(separator: "\n")
    }
}

/// A light Markdown renderer: headings, tasks, lists, quotes and code blocks
/// line by line, inline styles through `AttributedString(markdown:)`.
struct MarkdownPreview: View {
    let text: String
    var onToggleTask: ((Int) -> Void)?

    private enum Block {
        case heading(Int, String)
        case task(Bool, String, line: Int, indent: Int)
        case bullet(String, indent: Int)
        case numbered(String, String, indent: Int)
        case quote(String)
        case code(String)
        case paragraph(String)
        case blank
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                view(for: block)
            }
        }
        .font(.system(size: 14))
        .textSelection(.enabled)
    }

    @ViewBuilder private func view(for block: Block) -> some View {
        switch block {
        case .heading(let level, let text):
            Text(inline(text))
                .font(.system(size: level == 1 ? 22 : level == 2 ? 18 : 15, weight: .semibold))
                .padding(.top, level == 1 ? 6 : 4)
        case .task(let done, let text, let line, let indent):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Button { onToggleTask?(line) } label: {
                    Image(systemName: done ? "checkmark.square.fill" : "square")
                        .foregroundStyle(done ? Theme.accent : Color.secondary)
                }
                .buttonStyle(.plain)
                .disabled(onToggleTask == nil)
                Text(inline(text))
                    .strikethrough(done, color: .secondary)
                    .foregroundStyle(done ? .secondary : .primary)
            }
            .padding(.leading, CGFloat(indent) * 16)
        case .bullet(let text, let indent):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text("•").foregroundStyle(.secondary)
                Text(inline(text))
            }
            .padding(.leading, CGFloat(indent) * 16)
        case .numbered(let number, let text, let indent):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(number).foregroundStyle(.secondary).monospacedDigit()
                Text(inline(text))
            }
            .padding(.leading, CGFloat(indent) * 16)
        case .quote(let text):
            HStack(spacing: 8) {
                RoundedRectangle(cornerRadius: 1).fill(Color.secondary.opacity(0.4)).frame(width: 3)
                Text(inline(text)).foregroundStyle(.secondary)
            }
        case .code(let text):
            Text(text)
                .font(.system(size: 12, design: .monospaced))
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.secondary.opacity(0.1), in: RoundedRectangle(cornerRadius: 6))
        case .paragraph(let text):
            Text(inline(text))
        case .blank:
            Spacer().frame(height: 4)
        }
    }

    private func inline(_ text: String) -> AttributedString {
        NoteText.highlighted(text)
    }

    private var blocks: [Block] {
        var result: [Block] = []
        var code: [String]?
        for (index, raw) in text.components(separatedBy: "\n").enumerated() {
            if raw.trimmingCharacters(in: .whitespaces).hasPrefix("```") {
                if let lines = code {
                    result.append(.code(lines.joined(separator: "\n")))
                    code = nil
                } else {
                    code = []
                }
                continue
            }
            if code != nil {
                code?.append(raw)
                continue
            }
            let indent = raw.prefix { $0 == " " || $0 == "\t" }.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) } / 2
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty {
                result.append(.blank)
            } else if let level = Self.headingLevel(line) {
                result.append(.heading(level, String(line.dropFirst(level + 1))))
            } else if line.hasPrefix("- [ ] ") || line.hasPrefix("- [x] ") || line.hasPrefix("- [X] ") {
                result.append(.task(!line.hasPrefix("- [ ] "), String(line.dropFirst(6)), line: index, indent: indent))
            } else if line.hasPrefix("- ") || line.hasPrefix("* ") || line.hasPrefix("+ ") {
                result.append(.bullet(String(line.dropFirst(2)), indent: indent))
            } else if let dot = line.firstIndex(of: "."), line[..<dot].allSatisfy(\.isNumber), !line[..<dot].isEmpty,
                      line[line.index(after: dot)...].hasPrefix(" ") {
                result.append(.numbered(String(line[...dot]), String(line[line.index(dot, offsetBy: 2)...]), indent: indent))
            } else if line.hasPrefix(">") {
                result.append(.quote(String(line.dropFirst()).trimmingCharacters(in: .whitespaces)))
            } else {
                result.append(.paragraph(line))
            }
        }
        if let lines = code { result.append(.code(lines.joined(separator: "\n"))) }
        return result
    }

    private static func headingLevel(_ line: String) -> Int? {
        let hashes = line.prefix { $0 == "#" }.count
        guard (1...6).contains(hashes), line.dropFirst(hashes).hasPrefix(" ") else { return nil }
        return hashes
    }
}

/// A short word on how an action went.
enum Flash: Equatable {
    case working(String)
    case done(String)
    case failed(String)

    var text: String {
        switch self {
        case .working(let text), .done(let text), .failed(let text): return text
        }
    }
    var isWorking: Bool { if case .working = self { return true } else { return false } }
    var isError: Bool { if case .failed = self { return true } else { return false } }
}

private struct FlashLabel: View {
    let flash: Flash

    var body: some View {
        HStack(spacing: 6) {
            switch flash {
            case .working: ProgressView().controlSize(.mini)
            case .done: Image(systemName: "checkmark.circle.fill").foregroundStyle(Theme.good)
            case .failed: Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Theme.warning)
            }
            Text(flash.text).lineLimit(2)
        }
        .font(.callout)
        .frame(maxWidth: 360, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
        .background(Capsule().fill(.regularMaterial))
        .overlay(Capsule().strokeBorder(Color.secondary.opacity(0.25), lineWidth: 1))
    }
}
