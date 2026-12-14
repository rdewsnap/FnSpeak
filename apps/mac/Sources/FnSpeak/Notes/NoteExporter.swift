// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Mirrors notes into a folder as Markdown files with YAML front matter, so
/// Obsidian and other Markdown tools can read them. Files are named
/// `<title>-<id>.md`; the id keeps the name unique and lets a renamed note
/// replace its old file. Finished meetings can be saved the same way.
enum NoteExporter {
    /// The export folder from settings, or nil when exporting is off: no
    /// folder chosen, or notes switched off for it under Notes → Send notes to.
    static var folder: URL? {
        let prefs = Preferences.shared
        guard prefs.notesSendToFolder else { return nil }
        return settingsFolder(prefs.notesExportFolder)
    }

    /// A folder chosen in settings, or nil when none is, and always on a
    /// stand-in data run (see `TestData.allowsOutsideWrites`).
    static func settingsFolder(_ path: String, mode: TestData.Mode = TestData.current) -> URL? {
        guard TestData.allowsOutsideWrites(mode), !path.isEmpty else { return nil }
        return URL(fileURLWithPath: (path as NSString).expandingTildeInPath, isDirectory: true)
    }

    /// The folder itself while one is connected, whether or not notes are
    /// sent to it now: a deleted note's file is removed from it either way.
    static var connectedFolder: URL? {
        settingsFolder(Preferences.shared.notesExportFolder)
    }

    /// A name for a copy saved somewhere by hand: just the title, since no
    /// later export will look for it by id.
    static func saveName(for note: Note) -> String {
        "\(safeTitle(note.title)).md"
    }

    /// Write the note's file and remove its old ones. Returns where it went:
    /// `<title>-<id>.md`, or `<title> 2-<id>.md` and so on when a file that
    /// isn't this note's already has that name.
    @discardableResult
    static func write(_ note: Note, to folder: URL) throws -> URL {
        // Never made again if it's gone, and never written outside of.
        try SafePath.checkFolder(folder)
        let url = try claim(base: safeTitle(note.title), suffix: "-\(note.id).md", mark: noteMark(note.id), in: folder)
        try document(for: note).write(to: url, atomically: true, encoding: .utf8)
        // A renamed note leaves its old file behind; remove it.
        removeOthers(files(for: note.id, in: folder), keeping: url)
        return url
    }

    /// Delete a note's file, e.g. after the note was deleted.
    static func remove(id: Int64) {
        if let folder = connectedFolder { remove(id: id, from: folder) }
    }

    static func remove(id: Int64, from folder: URL) {
        for url in files(for: id, in: folder) { try? FileManager.default.removeItem(at: url) }
    }

    /// The file's contents: front matter, then the body. A copy saved by
    /// hand (`owned: false`) has no `fnspeak_id`, so the export never takes
    /// it for one of its own files and deletes or replaces it.
    static func document(for note: Note, owned: Bool = true) -> String {
        var lines = ["---"]
        lines.append("title: \(quoted(note.title.isEmpty ? "Untitled" : note.title))")
        lines.append("created: \(timestamp(note.createdAt))")
        lines.append("updated: \(timestamp(note.updatedAt))")
        if note.tags.isEmpty {
            lines.append("tags: []")
        } else {
            lines.append("tags:")
            lines += note.tags.map { "  - \(quoted($0))" }
        }
        lines.append("source: \(note.source.label)")
        if note.pinned { lines.append("pinned: true") }
        if owned { lines.append(noteMark(note.id)) }
        lines.append("---")
        lines.append("")
        let body = note.bodyMd.trimmingCharacters(in: .whitespacesAndNewlines)
        return lines.joined(separator: "\n") + "\n" + body + "\n"
    }

    // MARK: - Meetings

    /// Where finished meetings are saved automatically, or nil when that's off.
    static var meetingFolder: URL? {
        let prefs = Preferences.shared
        guard prefs.meetingAutoExport else { return nil }
        return settingsFolder(prefs.meetingExportFolder)
    }

    /// `<date> <title>-meeting-<id>.md`; like notes, the id lets a renamed
    /// meeting replace its old file.
    static func fileName(for meeting: Meeting) -> String {
        "\(baseName(for: meeting))-meeting-\(meeting.id).md"
    }

    private static func baseName(for meeting: Meeting) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(meeting.startedAt))
        return "\(date.formatted(.iso8601.year().month().day())) \(safeTitle(meeting.title))"
    }

    /// Write a meeting's Markdown (from the core's export) with front matter.
    @discardableResult
    static func write(_ meeting: Meeting, markdown: String, to folder: URL) throws -> URL {
        try SafePath.checkFolder(folder)
        let suffix = "-meeting-\(meeting.id).md", mark = "fnspeak_meeting_id: \(meeting.id)"
        let url = try claim(base: baseName(for: meeting), suffix: suffix, mark: mark, in: folder)
        try document(for: meeting, markdown: markdown).write(to: url, atomically: true, encoding: .utf8)
        removeOthers(files(ending: suffix, marked: mark, in: folder), keeping: url)
        return url
    }

    static func document(for meeting: Meeting, markdown: String) -> String {
        var lines = ["---"]
        lines.append("title: \(quoted(meeting.title.isEmpty ? "Meeting" : meeting.title))")
        lines.append("date: \(timestamp(meeting.startedAt))")
        if let end = meeting.endedAt { lines.append("ended: \(timestamp(end))") }
        if meeting.participants.isEmpty {
            lines.append("participants: []")
        } else {
            lines.append("participants:")
            lines += meeting.participants.map { "  - \(quoted($0))" }
        }
        lines.append("tags:")
        lines.append("  - \"meeting\"")
        lines.append("fnspeak_meeting_id: \(meeting.id)")
        lines.append("---")
        lines.append("")
        return lines.joined(separator: "\n") + "\n" + markdown.trimmingCharacters(in: .whitespacesAndNewlines) + "\n"
    }

    // MARK: - Private

    private static func noteMark(_ id: Int64) -> String { "fnspeak_id: \(id)" }

    private static func files(for id: Int64, in folder: URL) -> [URL] {
        files(ending: "-\(id).md", marked: noteMark(id), in: folder)
    }

    /// The first name, `<base><suffix>` then `<base> 2<suffix>` and on, that
    /// is free or already this item's file. Someone else's file with the
    /// name (in a vault, "Chapter-8.md" next to note 8 called Chapter) is
    /// never written over.
    private static func claim(base: String, suffix: String, mark: String, in folder: URL) throws -> URL {
        for n in 1...50 {
            let name = n == 1 ? base + suffix : "\(base) \(n)\(suffix)"
            guard let url = SafePath.file(name, in: folder) else { throw FnSpeakError.Meeting("Unsafe file name") }
            if !FileManager.default.fileExists(atPath: url.path) || isMarked(url, mark) { return url }
        }
        throw FnSpeakError.Meeting("Other files in \(folder.lastPathComponent) already use this name")
    }

    /// Delete an item's old files, never the one just written. Compared as
    /// files, not names: on a disk that ignores case, "Case-9.md" and
    /// "case-9.md" are the same file.
    private static func removeOthers(_ files: [URL], keeping kept: URL) {
        let keptId = identity(kept)
        for old in files {
            if let keptId, let oldId = identity(old), keptId.isEqual(oldId) { continue }
            if keptId == nil, old.lastPathComponent.lowercased() == kept.lastPathComponent.lowercased() { continue }
            try? FileManager.default.removeItem(at: old)
        }
    }

    private static func identity(_ url: URL) -> NSObjectProtocol? {
        var url = url
        url.removeAllCachedResourceValues()
        return (try? url.resourceValues(forKeys: [.fileResourceIdentifierKey]))?.fileResourceIdentifier
    }

    /// The files FnSpeak wrote for one note or meeting. The name alone isn't
    /// enough: the folder may be a whole vault, and anyone's "Chapter-7.md"
    /// ends like note 7's. So `mark` has to be a line of its front matter.
    private static func files(ending suffix: String, marked mark: String, in folder: URL) -> [URL] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.filter { $0.hasSuffix(suffix) }.map { folder.appendingPathComponent($0) }.filter { isMarked($0, mark) }
    }

    /// Whether `mark` is a line of the file's front matter.
    private static func isMarked(_ url: URL, _ mark: String) -> Bool {
        guard let data = try? Data(contentsOf: url) else { return false }
        let lines = data.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false)
            .lazy.map { String(decoding: $0, as: UTF8.self).trimmingCharacters(in: .whitespaces.union(.newlines)) }
        guard lines.first == "---", let end = lines.dropFirst().firstIndex(of: "---") else { return false }
        return lines[..<end].contains(mark)
    }

    /// A title that's safe as a file name everywhere Obsidian syncs to.
    private static func safeTitle(_ title: String) -> String {
        let banned = CharacterSet(charactersIn: "/\\:*?\"<>|#^[]").union(.newlines).union(.controlCharacters)
        var name = title.unicodeScalars.map { banned.contains($0) ? " " : String($0) }.joined()
        name = name.split(separator: " ", omittingEmptySubsequences: true).joined(separator: " ")
        while name.hasPrefix(".") { name.removeFirst() }
        if name.count > 80 { name = String(name.prefix(80)).trimmingCharacters(in: .whitespaces) }
        return name.isEmpty ? "Untitled" : name
    }

    private static func quoted(_ text: String) -> String {
        let escaped = text
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
            .replacingOccurrences(of: "\n", with: " ")
        return "\"\(escaped)\""
    }

    private static func timestamp(_ seconds: Int64) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.timeZone = .current
        formatter.formatOptions = [.withInternetDateTime]
        return formatter.string(from: Date(timeIntervalSince1970: TimeInterval(seconds)))
    }
}
