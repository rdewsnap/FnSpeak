// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The app's side of notes: calls into the Rust notes store on its own queue
/// (auto-titling can run the cleanup model for a few seconds, and dictation
/// shouldn't wait behind it), mirrors notes to the export folder, and bumps
/// `revision` so open views reload.
final class NotesStore: ObservableObject {
    static let shared = NotesStore()

    /// Changes whenever a note is created, edited or deleted.
    @Published private(set) var revision = 0

    /// Set by the app delegate once at launch.
    weak var engine: EngineController?

    private let queue = DispatchQueue(label: "com.fnspeak.notes", qos: .userInitiated)
    private let prefs = Preferences.shared

    enum NotesError: LocalizedError {
        case notReady
        case noExportFolder
        var errorDescription: String? {
            switch self {
            case .notReady: return "FnSpeak is still starting up"
            case .noExportFolder: return "No export folder is set"
            }
        }
    }

    /// An engine handed in directly, for tests; the app uses `engine`.
    private let fixedCore: FnSpeakEngine?

    init(core: FnSpeakEngine? = nil) {
        fixedCore = core
    }

    private var core: FnSpeakEngine? { fixedCore ?? engine?.core }

    var isReady: Bool { core != nil }

    // MARK: - Writing

    /// Save typed or dictated text as a new note.
    func create(text: String, source: NoteSource, completion: ((Result<Note, Error>) -> Void)? = nil) {
        let input = NoteText.input(from: text, source: source, autoTitle: prefs.notesAutoTitle)
        create(input, completion: completion)
    }

    func create(_ input: NoteInput, completion: ((Result<Note, Error>) -> Void)? = nil) {
        run({ try $0.createNote(note: input) }) { [weak self] result in
            if case .success(let note) = result {
                self?.didChange(note)
                Integrations.noteCreated(note)
            }
            completion?(result)
        }
    }

    func update(id: Int64, _ input: NoteInput, completion: ((Result<Note, Error>) -> Void)? = nil) {
        run({ try $0.updateNote(id: id, note: input) }) { [weak self] result in
            if case .success(let note) = result {
                self?.didChange(note)
                Integrations.noteUpdated(note)
            }
            completion?(result)
        }
    }

    func delete(_ note: Note, completion: ((Bool) -> Void)? = nil) {
        run({ try $0.deleteNote(id: note.id) }) { [weak self] result in
            let deleted = (try? result.get()) ?? false
            if deleted {
                NoteExporter.remove(id: note.id)
                self?.revision += 1
            }
            completion?(deleted)
        }
    }

    /// Put a deleted note back. It gets a new id; the content, tags and pin come back.
    func restore(_ note: Note, completion: ((Result<Note, Error>) -> Void)? = nil) {
        create(NoteInput(title: note.title, bodyMd: note.bodyMd, source: note.source,
                         meetingId: note.meetingId, tags: note.tags, pinned: note.pinned), completion: completion)
    }

    // MARK: - Reading

    /// Pinned first, then most recently edited.
    func notes(limit: UInt32 = 1_000, completion: @escaping ([Note]) -> Void) {
        run({ try $0.notes(limit: limit) }) { completion((try? $0.get()) ?? []) }
    }

    func note(id: Int64, completion: @escaping (Note?) -> Void) {
        notes { completion($0.first { $0.id == id }) }
    }

    func search(_ query: String, completion: @escaping ([SearchHit]) -> Void) {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return completion([]) }
        run({ try $0.search(query: trimmed) }) { completion((try? $0.get()) ?? []) }
    }

    /// Whether any meeting is saved; false when the engine isn't running.
    func hasMeetings(completion: @escaping (Bool) -> Void) {
        run({ try !$0.meetings(limit: 1).isEmpty }) { completion((try? $0.get()) ?? false) }
    }

    /// A meeting as Markdown, for showing meeting search hits.
    func meetingMarkdown(id: Int64, completion: @escaping (String?) -> Void) {
        run({ try $0.exportMeetingMarkdown(id: id) }) { completion(try? $0.get()) }
    }

    /// Write every note to the export folder. Completes with how many were written.
    func exportAll(completion: @escaping (Result<Int, Error>) -> Void) {
        guard let folder = NoteExporter.folder else { return completion(.success(0)) }
        run({ core -> Int in
            let all = try core.notes(limit: UInt32.max)
            // A missing or unwritable folder stops it; one note that can't
            // be written (a symlinked file, say) is skipped, not the rest.
            try SafePath.checkFolder(folder)
            var written = 0
            for note in all {
                do {
                    try NoteExporter.write(note, to: folder)
                    written += 1
                } catch {
                    Log.error("Couldn't export note \(note.id): \(error.localizedDescription)")
                }
            }
            return written
        }, completion: completion)
    }

    /// Write one note's file now, e.g. before revealing it in Finder.
    func export(_ note: Note, completion: @escaping (Result<URL, Error>) -> Void) {
        guard let folder = NoteExporter.folder else { return completion(.failure(NotesError.noExportFolder)) }
        run({ _ in try NoteExporter.write(note, to: folder) }, completion: completion)
    }

    /// Notes changed outside this store (a sync pulled some); reload views.
    func reloadAfterSync() { revision += 1 }

    /// The engine just loaded, so notes can be read now.
    func engineReady() { revision += 1 }

    // MARK: - Private

    private func didChange(_ note: Note) {
        revision += 1
        guard let folder = NoteExporter.folder else { return }
        queue.async {
            do {
                try NoteExporter.write(note, to: folder)
            } catch {
                Log.error("Couldn't export note \(note.id): \(error.localizedDescription)")
            }
        }
    }

    /// Run `work` on the notes queue; `completion` comes back on the main queue.
    private func run<T>(_ work: @escaping (FnSpeakEngine) throws -> T, completion: @escaping (Result<T, Error>) -> Void) {
        guard let core else { return completion(.failure(NotesError.notReady)) }
        queue.async {
            let result = Result { try work(core) }
            if case .failure(let error) = result { Log.error("Notes: \(error.localizedDescription)") }
            DispatchQueue.main.async { completion(result) }
        }
    }
}

extension NoteSource {
    var label: String {
        switch self {
        case .quick: return "quick"
        case .meeting: return "meeting"
        case .dictation: return "dictation"
        }
    }
}

extension Note {
    /// "# Title", a blank line, then the body.
    var markdown: String {
        let body = bodyMd.trimmingCharacters(in: .whitespacesAndNewlines)
        if title.isEmpty || body.hasPrefix("# ") { return body }
        return "# \(title)\n\n\(body)\n"
    }
}
