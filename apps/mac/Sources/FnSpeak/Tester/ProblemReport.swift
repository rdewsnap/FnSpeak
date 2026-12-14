// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import Foundation

/// The tester build's problem report: everything on this Mac that helps
/// trace a bug, as readable files in one zip the tester sends us himself.
/// Nothing is uploaded. Dictated text, captures and meeting content go in
/// unredacted, as the tester agreed; secrets that open accounts (API keys,
/// tokens, passwords, payment ids) never do. See docs/build-flavors.md.
///
/// Pure apart from the file system: it takes the folders to read and what
/// the app knew when the report was asked for, so tests run it on fixtures.
enum ProblemReport {
    /// The README's first line. scripts/check-build-flavor.sh looks for it
    /// to tell a tester binary from the others.
    static let heading = "FnSpeak problem report"

    // MARK: - Inputs

    /// How far back captures, meetings, history, notes and crash reports go.
    enum Range: String, CaseIterable, Identifiable {
        case day, week, everything
        var id: String { rawValue }

        var label: String {
            switch self {
            case .day: return "Last 24 hours"
            case .week: return "Last 7 days"
            case .everything: return "Everything"
            }
        }

        func since(_ now: Date) -> Date? {
            switch self {
            case .day: return now.addingTimeInterval(-24 * 3600)
            case .week: return now.addingTimeInterval(-7 * 24 * 3600)
            case .everything: return nil
            }
        }
    }

    /// The folders a report reads.
    struct Sources {
        /// ~/Library/Application Support/FnSpeak, or FNSPEAK_DATA_DIR.
        var dataDirectory: URL
        /// ~/Library/Logs/FnSpeak.
        var logDirectory: URL
        /// The user's and the system's DiagnosticReports folders.
        var crashDirectories: [URL]

        static var live: Sources {
            let home = FileManager.default.homeDirectoryForCurrentUser
            return Sources(dataDirectory: ModelLocator.supportDirectory,
                           logDirectory: Log.directory,
                           crashDirectories: [home.appendingPathComponent("Library/Logs/DiagnosticReports", isDirectory: true),
                                              URL(fileURLWithPath: "/Library/Logs/DiagnosticReports", isDirectory: true)])
        }
    }

    /// What the app knew when the report was asked for, gathered on the
    /// main thread before the files are written.
    struct Snapshot {
        var note: String
        /// Everything stored in the app's preferences domain, as is.
        var storedSettings: [String: Any]
        /// Every setting as the app is using it, defaults included.
        var effectiveSettings: [String: Any]
        /// system.txt.
        var system: String
        var createdAt: Date
    }

    /// One file in the report, for the README.
    struct Entry: Equatable {
        let path: String
        let about: String
        let bytes: Int64
    }

    /// What a report holds, by kind, before it is made: for the sheet.
    struct Part: Identifiable, Equatable {
        let title: String
        let detail: String
        let bytes: Int64
        let files: Int
        var id: String { title }
    }

    /// Files bigger than this in the Apps folder aren't copied.
    static let largeFile: Int64 = 50_000_000
    /// Data-folder entries never copied; listed with their size instead.
    static let leftOut: [String: String] = [
        "Models": "speech, cleanup and speaker models (download again from the app)",
    ]

    // MARK: - Estimate

    /// What a report with `since` would hold, with sizes, without writing anything.
    static func estimate(_ sources: Sources, since: Date?) -> [Part] {
        let fm = FileManager.default
        var parts: [Part] = []
        let logs = regularFiles(in: sources.logDirectory)
        parts.append(Part(title: "Logs", detail: "FnSpeak's log files, older ones included", bytes: total(logs), files: logs.count))
        parts.append(Part(title: "Settings and this Mac", detail: "every setting, devices, permissions, models, displays", bytes: 40_000, files: 3))

        let captures = captureFiles(in: sources.dataDirectory.appendingPathComponent("Capture", isDirectory: true), since: since)
        parts.append(Part(title: "Dictation captures", detail: "audio and text of each dictation",
                          bytes: captures.reduce(0) { $0 + $1.bytes }, files: captures.count))

        let databases = databaseNames.map { sources.dataDirectory.appendingPathComponent($0) }.filter { fm.fileExists(atPath: $0.path) }
        let dbBytes = databases.reduce(Int64(0)) { sum, db in
            sum + ["", "-wal"].reduce(Int64(0)) { $0 + size(of: URL(fileURLWithPath: db.path + $1)) }
        }
        parts.append(Part(title: "History, meetings and notes", detail: "the app's databases, plus transcripts and notes as text",
                          bytes: dbBytes, files: databases.count))

        let diagnostics = regularFiles(in: sources.dataDirectory.appendingPathComponent("Diagnostics", isDirectory: true))
        parts.append(Part(title: "Meeting diagnostics", detail: "speaker matching notes for recent meetings", bytes: total(diagnostics), files: diagnostics.count))

        let crashes = crashReports(sources.crashDirectories, since: since)
        parts.append(Part(title: "Crash reports", detail: "FnSpeak's crash and hang reports", bytes: total(crashes), files: crashes.count))
        return parts
    }

    // MARK: - Making it

    enum ReportError: LocalizedError {
        case zipFailed
        case cantSave(String)
        var errorDescription: String? {
            switch self {
            case .zipFailed: return "Couldn't make the zip file."
            case .cantSave(let folder): return "FnSpeak can't save in \(folder). Choose another folder."
            }
        }
    }

    /// Writes the report into `folder` (which must exist and be empty) and
    /// returns what went in, README.txt last.
    @discardableResult
    static func build(_ sources: Sources, snapshot: Snapshot, since: Date?, into folder: URL) throws -> [Entry] {
        var writer = Writer(root: folder)

        // The tester's own words first.
        let note = snapshot.note.trimmingCharacters(in: .whitespacesAndNewlines)
        try writer.write("note.txt", note.isEmpty ? "(No note was written.)\n" : note + "\n", about: "What happened, in the tester's words")
        try writer.write("system.txt", scrubbedText(snapshot.system), about: "This Mac, the app, devices, permissions, models and accounts")
        try writer.write("settings/stored.json", json(scrubbed(snapshot.storedSettings)),
                         about: "Every preference the app has stored, as stored (secrets shown only as set or not set)")
        try writer.write("settings/effective.json", json(scrubbed(snapshot.effectiveSettings)),
                         about: "Every setting as the app is using it, defaults included (secrets shown only as set or not set)")

        // Logs, every file, with any token-looking string taken out. Never
        // copied raw: a stray bad byte is replaced, not a reason to skip scrubbing.
        for file in regularFiles(in: sources.logDirectory) {
            guard let data = writer.read(file) else { continue }
            try writer.write("logs/\(file.lastPathComponent)", scrubbedText(String(decoding: data, as: UTF8.self)), about: "App log")
        }

        try addCaptures(sources, since: since, writer: &writer)
        try addDatabases(sources, since: since, writer: &writer)

        // Per-meeting speaker diagnostics: all of them, they are small.
        for file in regularFiles(in: sources.dataDirectory.appendingPathComponent("Diagnostics", isDirectory: true)) {
            try writer.copy(file, to: "meetings/diagnostics/\(file.lastPathComponent)", about: "Speaker matching notes for one meeting")
        }

        // Small files the app keeps beside its databases.
        let data = sources.dataDirectory
        for name in ["word-packs.json"] where FileManager.default.fileExists(atPath: data.appendingPathComponent(name).path) {
            try writer.copy(data.appendingPathComponent(name), to: "data/\(name)", about: "Which word packs are switched on")
        }
        for file in regularFiles(in: data.appendingPathComponent("Apps", isDirectory: true)) where size(of: file) < largeFile {
            try writer.copy(file, to: "data/Apps/\(file.lastPathComponent)", about: "App family descriptions the app reads")
        }

        for (index, file) in crashReports(sources.crashDirectories, since: since).enumerated() {
            let name = writer.has("crash-reports/\(file.lastPathComponent)") ? "\(index)-\(file.lastPathComponent)" : file.lastPathComponent
            try writer.copy(file, to: "crash-reports/\(name)", about: "Crash or hang report from macOS")
        }

        let (listing, skipped) = dataListing(data)
        try writer.write("data/folder-listing.txt", listing, about: "Every file in the app's data folder, with sizes")

        try writer.write("README.txt", readme(snapshot: snapshot, since: since, entries: writer.entries, skipped: skipped, failures: writer.failures),
                         about: "This file")
        return writer.entries
    }

    /// Zips `folder` (keeping its name as the top folder) to `destination`.
    static func zip(_ folder: URL, to destination: URL) throws {
        try? FileManager.default.removeItem(at: destination)
        let ditto = Process()
        ditto.executableURL = URL(fileURLWithPath: "/usr/bin/ditto")
        // No resource forks, extended attributes or quarantine flags: they
        // come out as ._ files next to everything on other systems.
        ditto.arguments = ["-c", "-k", "--norsrc", "--noextattr", "--noqtn", "--noacl", "--keepParent", folder.path, destination.path]
        try ditto.run()
        ditto.waitUntilExit()
        guard ditto.terminationStatus == 0 else { throw ReportError.zipFailed }
    }

    /// Builds the report in a private temporary folder, zips it to
    /// `destination` and returns the zip's size. Call off the main thread.
    static func make(_ sources: Sources, snapshot: Snapshot, since: Date?, destination: URL) throws -> Int64 {
        let fm = FileManager.default
        // Find out now, not after the work, if the folder can't be written
        // (macOS may ask about the Desktop, and the answer may be no).
        guard fm.createFile(atPath: destination.path, contents: Data()) else {
            throw ReportError.cantSave(destination.deletingLastPathComponent().lastPathComponent)
        }
        try? fm.removeItem(at: destination)
        let work = fm.temporaryDirectory.appendingPathComponent("FnSpeak-report-\(UUID().uuidString)", isDirectory: true)
        let folder = work.appendingPathComponent(destination.deletingPathExtension().lastPathComponent, isDirectory: true)
        try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: work) }
        try build(sources, snapshot: snapshot, since: since, into: folder)
        try zip(folder, to: destination)
        return size(of: destination)
    }

    /// `FnSpeak-report-2026-11-30-1432.zip` in `folder`, numbered if taken.
    static func defaultDestination(in folder: URL, at date: Date) -> URL {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_US_POSIX")
        format.dateFormat = "yyyy-MM-dd-HHmm"
        let base = "FnSpeak-report-\(format.string(from: date))"
        var url = folder.appendingPathComponent("\(base).zip")
        var n = 2
        while FileManager.default.fileExists(atPath: url.path) {
            url = folder.appendingPathComponent("\(base)-\(n).zip")
            n += 1
        }
        return url
    }

    // MARK: - Captures

    private struct CaptureFile {
        let url: URL
        let bytes: Int64
    }

    /// Day folders and the dictations in them from `since` on. A day is
    /// read only if it could hold one.
    private static func captureDays(in root: URL, since: Date?) -> [(day: String, folder: URL)] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []
        let first = since.map { dayName($0) }
        return names.filter { isDayName($0) && (first == nil || $0 >= first!) }.sorted()
            .map { ($0, root.appendingPathComponent($0, isDirectory: true)) }
    }

    /// The records of one day's index in range, as raw lines and parsed.
    private static func captureRecords(_ folder: URL, since: Date?) -> [(line: String, record: [String: Any])] {
        guard let text = try? String(contentsOf: folder.appendingPathComponent("index.jsonl"), encoding: .utf8) else { return [] }
        return text.split(separator: "\n").compactMap { line in
            guard let data = line.data(using: .utf8),
                  let record = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
            if let since {
                guard let stamp = record["created_at"] as? String, let created = isoDate(stamp), created >= since else { return nil }
            }
            return (String(line), record)
        }
    }

    private static func captureFiles(in root: URL, since: Date?) -> [CaptureFile] {
        var files: [CaptureFile] = []
        for (_, folder) in captureDays(in: root, since: since) {
            let records = captureRecords(folder, since: since)
            if !records.isEmpty {
                files.append(CaptureFile(url: folder.appendingPathComponent("index.jsonl"),
                                         bytes: Int64(records.reduce(0) { $0 + $1.line.utf8.count + 1 })))
            }
            for record in records {
                if let audio = record.record["audio"] as? String, safeName(audio) {
                    let url = folder.appendingPathComponent(audio)
                    if FileManager.default.fileExists(atPath: url.path) { files.append(CaptureFile(url: url, bytes: size(of: url))) }
                }
            }
        }
        return files
    }

    private static func addCaptures(_ sources: Sources, since: Date?, writer: inout Writer) throws {
        let root = sources.dataDirectory.appendingPathComponent("Capture", isDirectory: true)
        var readable = ""
        var count = 0
        for (day, folder) in captureDays(in: root, since: since) {
            let records = captureRecords(folder, since: since)
            guard !records.isEmpty else { continue }
            try writer.write("captures/\(day)/index.jsonl", records.map(\.line).joined(separator: "\n") + "\n",
                             about: "Every dictation captured that day: raw and cleaned text, target app, delivery, timings, edits")
            for (_, record) in records {
                count += 1
                readable += describeCapture(record)
                guard let audio = record["audio"] as? String, safeName(audio) else { continue }
                let url = folder.appendingPathComponent(audio)
                if FileManager.default.fileExists(atPath: url.path) {
                    try writer.copy(url, to: "captures/\(day)/\(audio)", about: "A dictation's audio (FLAC, 16 kHz mono)")
                }
            }
        }
        let header = "Captured dictations\(rangeWords(since)), oldest first: \(count).\nThe full record of each is in captures/<day>/index.jsonl.\n\n"
        try writer.write("captures/dictations.txt", header + (readable.isEmpty ? "(none)\n" : readable),
                         about: "The captured dictations as readable text")
    }

    private static func describeCapture(_ r: [String: Any]) -> String {
        let text = r["text"] as? [String: Any] ?? [:]
        let app = (r["app"] as? [String: Any])?["bundle_id"] as? String ?? "?"
        let cleanup = r["cleanup"] as? [String: Any] ?? [:]
        let timings = r["timings"] as? [String: Any] ?? [:]
        var out = "=== \(r["created_at"] as? String ?? "?")  \(r["id"] as? String ?? "?")\n"
        out += "app: \(app)   style: \(r["style"] as? String ?? "?")   runs on: \(r["runs_on"] as? String ?? "?")   cleanup: \(r["cleanup_mode"] as? String ?? "?")\n"
        out += "delivery: \(r["delivery"] as? String ?? "?")   cleanup outcome: \(cleanup["outcome"] as? String ?? "?")"
        if let reason = cleanup["reason"] as? String { out += " (\(reason))" }
        out += "\n"
        out += "audio: \(r["audio_ms"].map { "\($0)" } ?? "?") ms   release to text: \(timings["release_to_text_ms"].map { "\($0)" } ?? "?") ms   speech: \(timings["stt_ms"].map { "\($0)" } ?? "?") ms   cleanup: \(timings["cleanup_ms"].map { "\($0)" } ?? "?") ms\n"
        if let error = r["error"] as? String { out += "error: \(error)\n" }
        out += "heard:   \(text["raw"] as? String ?? "")\n"
        out += "cleaned: \(text["final"] as? String ?? "")\n"
        if let typed = text["typed"] as? String { out += "typed:   \(typed)\n" }
        if let edit = r["edit"] as? [String: Any] {
            out += "edit:    \(edit["state"] as? String ?? "?")"
            if let after = edit["after"] as? String { out += " -> \(after)" }
            out += "\n"
        }
        if let flag = r["flag"] as? String, flag != "unreviewed" { out += "flag:    \(flag)\n" }
        if let note = r["note"] as? String { out += "note:    \(note)\n" }
        return out + "\n"
    }

    // MARK: - Databases

    static let databaseNames = ["history.db", "notes.db", "vocabulary.db", "snippets.db"]

    private static func addDatabases(_ sources: Sources, since: Date?, writer: inout Writer) throws {
        let about = [
            "history.db": "Dictation history (open with sqlite3)",
            "notes.db": "Meetings, transcripts, speaker labels and notes (open with sqlite3)",
            "vocabulary.db": "Vocabulary, learned corrections and sound-alikes (open with sqlite3)",
            "snippets.db": "Snippets (open with sqlite3)",
        ]
        let sinceSeconds = since.map { Int64($0.timeIntervalSince1970) } ?? Int64.min
        for name in databaseNames {
            let source = sources.dataDirectory.appendingPathComponent(name)
            guard FileManager.default.fileExists(atPath: source.path) else { continue }
            let target = writer.url("databases/\(name)")
            do {
                try ReportSQLite.consistentCopy(of: source, to: target)
                writer.note("databases/\(name)", about: about[name] ?? "Database")
            } catch {
                for suffix in ["", "-wal", "-shm"] { try? FileManager.default.removeItem(atPath: target.path + suffix) }
                try writer.write("databases/\(name).error.txt", "Couldn't copy \(name): \(error.localizedDescription)\n", about: "Why a database is missing")
                continue
            }
            // Readable text, read from the copy so it matches it exactly.
            guard let db = try? ReportSQLite(target) else { continue }
            switch name {
            case "history.db":
                try writer.write("history/dictations.txt", historyText(db, since: sinceSeconds, range: rangeWords(since)),
                                 about: "Dictation history as readable text")
            case "notes.db":
                for meeting in meetings(db, since: sinceSeconds) {
                    try writer.write("meetings/\(meeting.file)", meeting.text, about: "One meeting: summary, notes and the transcript with speakers")
                }
                try writer.write("notes/notes.txt", notesText(db, since: sinceSeconds, range: rangeWords(since)), about: "Notes as readable text")
            case "vocabulary.db":
                try writer.write("vocabulary/vocabulary.txt", vocabularyText(db), about: "Vocabulary and learned corrections as readable text")
            case "snippets.db":
                try writer.write("vocabulary/snippets.txt", snippetsText(db), about: "Snippets as readable text")
            default: break
            }
        }
    }

    private static func historyText(_ db: ReportSQLite, since: Int64, range: String) -> String {
        let rows = db.rows("SELECT id, created_at, app_id, mode, duration_ms, raw, text FROM dictations WHERE created_at >= ? ORDER BY created_at", since)
        var out = "Dictation history\(range), oldest first: \(rows.count).\n\n"
        for r in rows {
            out += "#\(r.int(0))  \(stamp(r.int(1)))  \(r.text(2))  mode \(r.text(3))  \(r.int(4)) ms\n"
            out += "heard: \(r.text(5))\n"
            out += "typed: \(r.text(6))\n\n"
        }
        return out
    }

    private struct MeetingText {
        let file: String
        let text: String
    }

    private static func meetings(_ db: ReportSQLite, since: Int64) -> [MeetingText] {
        let rows = db.rows("""
            SELECT id, started_at, ended_at, title, calendar_event_id, participants_json, status,
                   summary_md, action_items_json, raw_transcript_md, notes_md
            FROM meetings WHERE started_at >= ?1 OR ended_at >= ?1 ORDER BY started_at
            """, since)
        return rows.map { m in
            let id = m.int(0)
            var out = "Meeting #\(id): \(m.text(3))\n"
            out += "Started: \(stamp(m.int(1)))\n"
            out += "Ended:   \(m.isNull(2) ? "(not ended)" : stamp(m.int(2)))\n"
            out += "Status:  \(m.text(6))\n"
            out += "Participants: \(m.text(5))\n"
            if !m.isNull(4) { out += "Calendar event: \(m.text(4))\n" }
            let names = db.rows("SELECT label, name FROM speaker_names WHERE meeting_id = ?", id)
            if !names.isEmpty { out += "Speaker names set while recording: " + names.map { "\($0.text(0)) = \($0.text(1))" }.joined(separator: ", ") + "\n" }
            if !m.isNull(7) { out += "\n--- Summary\n\(m.text(7))\n" }
            if !m.isNull(8) { out += "\n--- Action items\n\(m.text(8))\n" }
            if !m.isNull(10) { out += "\n--- Notes taken during the meeting\n\(m.text(10))\n" }
            let segments = db.rows("SELECT started_ms, ended_ms, speaker, raw, text FROM segments WHERE meeting_id = ? ORDER BY started_ms", id)
            out += "\n--- Transcript (\(segments.count) segments; \"heard\" is the speech model's words where cleanup changed them)\n"
            for s in segments {
                out += "[\(clock(s.int(0)))-\(clock(s.int(1)))] \(s.text(2)): \(s.text(4))\n"
                if s.text(3) != s.text(4) { out += "    heard: \(s.text(3))\n" }
            }
            if !m.isNull(9) { out += "\n--- Raw transcript as saved\n\(m.text(9))\n" }
            let day = String(stamp(m.int(1)).prefix(10))
            return MeetingText(file: "\(String(format: "%04lld", id))-\(day)-\(slug(m.text(3))).txt", text: out)
        }
    }

    private static func notesText(_ db: ReportSQLite, since: Int64, range: String) -> String {
        let rows = db.rows("""
            SELECT id, created_at, updated_at, title, body_md, source, meeting_id, tags_json, pinned
            FROM notes WHERE updated_at >= ? ORDER BY updated_at
            """, since)
        var out = "Notes changed\(range), oldest first: \(rows.count).\n\n"
        for n in rows {
            out += "=== Note #\(n.int(0)): \(n.text(3))\n"
            out += "created \(stamp(n.int(1)))   updated \(stamp(n.int(2)))   source \(n.text(5))"
            if !n.isNull(6) { out += "   meeting #\(n.int(6))" }
            out += "   tags \(n.text(7))\(n.int(8) != 0 ? "   pinned" : "")\n\n"
            out += n.text(4) + "\n\n"
        }
        return out
    }

    private static func vocabularyText(_ db: ReportSQLite) -> String {
        var out = "Vocabulary terms (term, source, weight, hits, last used)\n"
        for t in db.rows("SELECT term, source, weight, hits, last_used FROM terms ORDER BY source, term") {
            out += "\(t.text(0))\t\(t.text(1))\t\(t.text(2))\t\(t.int(3))\t\(t.isNull(4) ? "-" : stamp(t.int(4)))\n"
        }
        out += "\nLearned corrections (heard -> corrected, count, last seen)\n"
        for c in db.rows("SELECT heard, corrected, count, last_seen FROM corrections ORDER BY last_seen") {
            out += "\(c.text(0)) -> \(c.text(1))\t\(c.int(2))\t\(stamp(c.int(3)))\n"
        }
        out += "\nSound-alikes (heard -> meant, count, last seen)\n"
        for s in db.rows("SELECT heard, meant, count, last_seen FROM sound_alikes ORDER BY last_seen") {
            out += "\(s.text(0)) -> \(s.text(1))\t\(s.int(2))\t\(stamp(s.int(3)))\n"
        }
        return out
    }

    private static func snippetsText(_ db: ReportSQLite) -> String {
        var out = "Snippets\n\n"
        for s in db.rows("SELECT trigger_text, source, team_name, body FROM snippets ORDER BY source, trigger_text") {
            out += "=== \(s.text(0))  (\(s.text(1))\(s.isNull(2) ? "" : ", \(s.text(2))"))\n\(s.text(3))\n\n"
        }
        return out
    }

    // MARK: - Crash reports and the data folder

    /// FnSpeak's own crash, hang and spin reports, and its helpers'.
    static func crashReports(_ folders: [URL], since: Date?) -> [URL] {
        let prefixes = ["fnspeak", "llama-server", "fnspeak-mcp"]
        return folders.flatMap { folder -> [URL] in
            regularFiles(in: folder).filter { file in
                let name = file.lastPathComponent.lowercased()
                guard prefixes.contains(where: { name.hasPrefix($0) }) else { return false }
                guard let since else { return true }
                return modified(file).map { $0 >= since } ?? true
            }
        }
    }

    /// A listing of the data folder; and what was left out for size.
    private static func dataListing(_ root: URL) -> (String, [(String, Int64)]) {
        let fm = FileManager.default
        var lines: [String] = []
        var skipped: [(String, Int64)] = []
        let top = ((try? fm.contentsOfDirectory(atPath: root.path)) ?? []).sorted()
        for name in top {
            let url = root.appendingPathComponent(name)
            let bytes = treeSize(url)
            lines.append("\(pad(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)))  \(name)\(isDirectory(url) ? "/" : "")")
            if leftOut[name] != nil { skipped.append((name, bytes)) }
            if isDirectory(url), let walker = fm.enumerator(at: url, includingPropertiesForKeys: [.fileSizeKey]) {
                for case let file as URL in walker {
                    let relative = String(file.path.dropFirst(root.path.count + 1))
                    lines.append("\(pad(isDirectory(file) ? "" : ByteCountFormatter.string(fromByteCount: size(of: file), countStyle: .file)))    \(relative)\(isDirectory(file) ? "/" : "")")
                }
            }
        }
        return ("The app's data folder: \(root.path.replacingOccurrences(of: NSHomeDirectory(), with: "~"))\n\n" + lines.joined(separator: "\n") + "\n", skipped)
    }

    // MARK: - README

    private static func readme(snapshot: Snapshot, since: Date?, entries: [Entry], skipped: [(String, Int64)], failures: [String]) -> String {
        let total = entries.reduce(Int64(0)) { $0 + $1.bytes }
        var out = """
        \(heading)
        \(String(repeating: "=", count: heading.count))

        Made \(longStamp(snapshot.createdAt)) on the tester's Mac, by FnSpeak \(AppInfo.version) (\(AppInfo.build)), \(BuildFlavor.name) build \(BuildFlavor.commit).
        Time range for captures, history, meetings, notes and crash reports: \(since.map { "from \(longStamp($0)) to \(longStamp(snapshot.createdAt))" } ?? "everything on this Mac").
        Logs, settings, the databases (whole), vocabulary, snippets and meeting diagnostics are always included in full.
        Times are this Mac's local time (\(TimeZone.current.identifier)) unless they end in Z (UTC).

        What is and isn't in here
        -------------------------
        This is a tester build. The tester agreed that it records his dictations and
        meetings on his Mac and that he sends them to us. So dictated text, captured
        audio, meeting transcripts, summaries and notes are included as they are,
        unredacted.

        Never included: API keys, FnSpeak Cloud sign-in and refresh tokens, passwords,
        Keychain items, webhook secrets and addresses, and Stripe or other payment
        identifiers. Settings that hold one show only "set" or "not set", and anything
        in the logs that looks like a token is replaced by [removed].
        Nothing was uploaded: this zip was saved on the tester's Mac and he chose to send it.

        Files
        -----

        """
        for entry in entries {
            out += "\(pad(ByteCountFormatter.string(fromByteCount: entry.bytes, countStyle: .file)))  \(entry.path)\n"
            out += "            \(entry.about)\n"
        }
        out += "\n\(entries.count) files, \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file)) before zipping (plus this README).\n"
        if !skipped.isEmpty {
            out += "\nLeft out for size (listed in data/folder-listing.txt)\n-----------------------------------------------------\n"
            for (name, bytes) in skipped {
                out += "\(pad(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)))  \(name)  \(leftOut[name] ?? "")\n"
            }
        }
        if !failures.isEmpty {
            out += "\nCouldn't be read, so not in here\n--------------------------------\n"
            for failure in failures { out += "- \(failure)\n" }
        }
        out += """

        Not kept by the app, so not in here
        -----------------------------------
        - Meeting audio: meetings are transcribed as they are recorded; no audio is saved.
        - Cleanup server (llama-server) output: the app discards it; its problems show in logs/.
        - Dictation audio from before this tester build was installed, or older than the
          capture limit (90 days).

        """
        return out
    }

    // MARK: - Secrets

    /// Setting names that hold, or point at, something that opens an account.
    private static let secretKey = try! NSRegularExpression(
        pattern: "token|secret|passw|apikey|api_key|auth|cookie|session|stripe|credential|bearer|private.?key|webhookurl|refresh",
        options: [.caseInsensitive])

    static func isSecretKey(_ key: String) -> Bool {
        let flat = key.replacingOccurrences(of: ".", with: "").replacingOccurrences(of: "-", with: "")
        return secretKey.firstMatch(in: flat, range: NSRange(flat.startIndex..., in: flat)) != nil
    }

    /// The settings with every secret reduced to whether it is set, and
    /// token-looking strings and URL credentials taken out of the rest.
    static func scrubbed(_ settings: [String: Any]) -> [String: Any] {
        var out: [String: Any] = [:]
        for (key, value) in settings {
            if isSecretKey(key) {
                out[key] = isEmpty(value) ? "not set" : "set"
            } else {
                out[key] = scrubbedValue(value)
            }
        }
        return out
    }

    private static func scrubbedValue(_ value: Any) -> Any {
        switch value {
        case let dict as [String: Any]: return scrubbed(dict)
        case let array as [Any]: return array.map(scrubbedValue)
        case let string as String: return scrubbedText(withoutCredentials(string))
        case let data as Data: return "(\(data.count) bytes of data)"
        case let date as Date: return longStamp(date)
        default: return value
        }
    }

    private static func isEmpty(_ value: Any) -> Bool {
        switch value {
        case let string as String: return string.isEmpty
        case let bool as Bool: return !bool
        case is NSNull: return true
        default: return false
        }
    }

    /// A URL loses its user, password and query; anything else is left alone.
    private static func withoutCredentials(_ string: String) -> String {
        guard string.contains("://"), var parts = URLComponents(string: string), parts.host != nil else { return string }
        guard parts.user != nil || parts.password != nil || parts.query != nil || parts.fragment != nil else { return string }
        let hadQuery = parts.query != nil || parts.fragment != nil
        parts.user = nil
        parts.password = nil
        parts.query = nil
        parts.fragment = nil
        guard let clean = parts.string else { return "[removed]" }
        return hadQuery ? clean + "?[removed]" : clean
    }

    private static let tokenPatterns: [(NSRegularExpression, String)] = [
        // user:password@ in a URL.
        (try! NSRegularExpression(pattern: #"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@"#), "$1[removed]@"),
        // Authorization headers.
        (try! NSRegularExpression(pattern: #"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}"#), "$1 [removed]"),
        // key=value and "key": "value" for anything called a token, key, secret or password.
        (try! NSRegularExpression(pattern: #"(?i)\b([a-z_]*(?:token|secret|password|api[_-]?key|apikey|authorization)[a-z_]*)(["']?\s*[:=]\s*["']?)(?=[^\s"'&,}]*[A-Za-z])[^\s"'&,}]{8,}"#), "$1$2[removed]"),
        // Provider keys: OpenAI and Anthropic style, Groq, Stripe keys and ids, GitHub, Slack.
        (try! NSRegularExpression(pattern: #"\bsk-[A-Za-z0-9_-]{16,}"#), "[removed]"),
        (try! NSRegularExpression(pattern: #"\bgsk_[A-Za-z0-9]{16,}"#), "[removed]"),
        (try! NSRegularExpression(pattern: #"\b(?:sk|pk|rk)_(?:live|test)_[A-Za-z0-9]{8,}"#), "[removed]"),
        (try! NSRegularExpression(pattern: #"\b(?:cus|sub|pi|cs_live|cs_test|price|prod|in|ch|pm|seti|acct|si|evt|whsec)_[A-Za-z0-9]{10,}"#), "[removed]"),
        (try! NSRegularExpression(pattern: #"\bgh[pousr]_[A-Za-z0-9]{20,}"#), "[removed]"),
        (try! NSRegularExpression(pattern: #"\bxox[abpr]-[A-Za-z0-9-]{10,}"#), "[removed]"),
        // JSON web tokens.
        (try! NSRegularExpression(pattern: #"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}"#), "[removed]"),
    ]

    /// Logs and settings text with anything that looks like a secret taken out.
    static func scrubbedText(_ text: String) -> String {
        var out = text
        for (pattern, template) in tokenPatterns {
            out = pattern.stringByReplacingMatches(in: out, range: NSRange(out.startIndex..., in: out), withTemplate: template)
        }
        return out
    }

    // MARK: - Helpers

    /// Writes files under the report folder and remembers each for the README.
    private struct Writer {
        let root: URL
        private(set) var entries: [Entry] = []

        init(root: URL) { self.root = root }

        func url(_ path: String) -> URL {
            let url = root.appendingPathComponent(path)
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            return url
        }

        func has(_ path: String) -> Bool { entries.contains { $0.path == path } }

        mutating func write(_ path: String, _ text: String, about: String) throws {
            let target = url(path)
            try Data(text.utf8).write(to: target)
            note(path, about: about)
        }

        /// Copies one file. One that can't be read (gone since it was
        /// listed, or not readable by this user) is noted for the README
        /// rather than stopping the report.
        mutating func copy(_ source: URL, to path: String, about: String) throws {
            let target = url(path)
            try? FileManager.default.removeItem(at: target)
            do {
                try FileManager.default.copyItem(at: source, to: target)
            } catch {
                try? FileManager.default.removeItem(at: target)
                return failed(source, error)
            }
            note(path, about: about)
        }

        /// A file's bytes, or nil (noted for the README) if it can't be read.
        mutating func read(_ source: URL) -> Data? {
            do {
                return try Data(contentsOf: source)
            } catch {
                failed(source, error)
                return nil
            }
        }

        private(set) var failures: [String] = []

        mutating func failed(_ source: URL, _ error: Error) {
            failures.append("\(source.path.replacingOccurrences(of: NSHomeDirectory(), with: "~")): \(error.localizedDescription)")
        }

        mutating func note(_ path: String, about: String) {
            entries.append(Entry(path: path, about: about, bytes: ProblemReport.size(of: root.appendingPathComponent(path))))
        }
    }

    private static func json(_ value: [String: Any]) -> String {
        let clean = jsonSafe(value)
        guard let data = try? JSONSerialization.data(withJSONObject: clean, options: [.prettyPrinted, .sortedKeys]) else { return "{}\n" }
        return String(decoding: data, as: UTF8.self) + "\n"
    }

    /// Anything JSONSerialization can't take becomes its description.
    private static func jsonSafe(_ value: Any) -> Any {
        switch value {
        case let dict as [String: Any]: return dict.mapValues(jsonSafe)
        case let array as [Any]: return array.map(jsonSafe)
        case is String, is NSNumber, is NSNull: return value
        default: return String(describing: value)
        }
    }

    static func regularFiles(in folder: URL) -> [URL] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.sorted().map { folder.appendingPathComponent($0) }.filter { !isDirectory($0) && !$0.lastPathComponent.hasPrefix(".") }
    }

    static func size(of url: URL) -> Int64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.int64Value ?? 0
    }

    private static func total(_ urls: [URL]) -> Int64 { urls.reduce(0) { $0 + size(of: $1) } }

    private static func treeSize(_ url: URL) -> Int64 {
        guard isDirectory(url) else { return size(of: url) }
        var bytes: Int64 = 0
        if let walker = FileManager.default.enumerator(at: url, includingPropertiesForKeys: [.fileSizeKey]) {
            for case let file as URL in walker where !isDirectory(file) { bytes += size(of: file) }
        }
        return bytes
    }

    private static func isDirectory(_ url: URL) -> Bool {
        var dir: ObjCBool = false
        return FileManager.default.fileExists(atPath: url.path, isDirectory: &dir) && dir.boolValue
    }

    private static func modified(_ url: URL) -> Date? {
        (try? FileManager.default.attributesOfItem(atPath: url.path))?[.modificationDate] as? Date
    }

    /// A capture's audio name, which must stay inside its day folder.
    private static func safeName(_ name: String) -> Bool {
        !name.isEmpty && !name.contains("/") && !name.hasPrefix(".")
    }

    private static func isDayName(_ name: String) -> Bool {
        name.range(of: #"^\d{4}-\d{2}-\d{2}$"#, options: .regularExpression) != nil
    }

    private static func dayName(_ date: Date) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        let c = calendar.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0)
    }

    private static func isoDate(_ string: String) -> Date? {
        let plain = ISO8601DateFormatter()
        if let date = plain.date(from: string) { return date }
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return fractional.date(from: string)
    }

    private static func rangeWords(_ since: Date?) -> String {
        since.map { " since \(longStamp($0))" } ?? ""
    }

    /// Unix seconds as local time.
    private static func stamp(_ seconds: Int64) -> String {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_US_POSIX")
        format.dateFormat = "yyyy-MM-dd HH:mm:ss"
        return format.string(from: Date(timeIntervalSince1970: TimeInterval(seconds)))
    }

    private static func longStamp(_ date: Date) -> String {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_US_POSIX")
        format.dateFormat = "yyyy-MM-dd HH:mm:ss ZZZZZ"
        return format.string(from: date)
    }

    /// Milliseconds into a meeting as m:ss.
    private static func clock(_ ms: Int64) -> String {
        let seconds = max(0, ms / 1000)
        return String(format: "%lld:%02lld", seconds / 60, seconds % 60)
    }

    private static func slug(_ title: String) -> String {
        let kept = title.lowercased().map { $0.isLetter || $0.isNumber ? $0 : "-" }
        let joined = String(kept).split(separator: "-").joined(separator: "-")
        return joined.isEmpty ? "meeting" : String(joined.prefix(40))
    }

    private static func pad(_ s: String) -> String {
        s.count >= 10 ? s : String(repeating: " ", count: 10 - s.count) + s
    }
}
#endif
