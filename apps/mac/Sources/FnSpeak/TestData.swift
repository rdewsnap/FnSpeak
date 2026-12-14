// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Whether this run uses a stand-in data folder (FNSPEAK_DATA_DIR) and may
/// never touch the real data, Keychain items, logs or connected folders.
/// Every place that decides "test data or real" asks here, and `main.swift`
/// checks it before anything else runs.
enum TestData {
    enum Mode: Equatable {
        /// No FNSPEAK_DATA_DIR: the user's own data.
        case real
        /// A folder of its own, resolved (symlinks followed, `..` gone).
        case standIn(URL)
        /// FNSPEAK_DATA_DIR points at, or into, a real FnSpeak folder.
        case refused(String)
    }

    /// The folders a stand-in may never be, or sit inside: the real data
    /// folder, the old FnSpeak one it was moved from, and the real logs.
    static func realFolders(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [URL] {
        let support = home.appendingPathComponent("Library/Application Support", isDirectory: true)
        return [support.appendingPathComponent("FnSpeak", isDirectory: true),
                support.appendingPathComponent("FnSpeak", isDirectory: true),
                home.appendingPathComponent("Library/Logs/FnSpeak", isDirectory: true)]
    }

    static func mode(environment: [String: String], realFolders: [URL] = realFolders()) -> Mode {
        guard let raw = environment["FNSPEAK_DATA_DIR"], !raw.isEmpty else { return .real }
        let dir = resolved(URL(fileURLWithPath: (raw as NSString).expandingTildeInPath, isDirectory: true))
        for real in realFolders where isSameOrInside(dir, resolved(real)) {
            return .refused("FNSPEAK_DATA_DIR is \(dir.path), which is or is inside the real folder \(real.path). "
                + "Give it a folder of its own.\n")
        }
        return .standIn(dir)
    }

    /// This process's mode, read once.
    static let current = mode(environment: ProcessInfo.processInfo.environment)

    /// The stand-in folder, when this run has a valid one.
    static var standIn: URL? { current.standIn }

    /// Writes outside the data folder that come from settings (the export
    /// folders, Apple Notes, the calendar, the webhook). Settings are shared
    /// with the real app, and a stand-in database reuses its note ids, so a
    /// test run would overwrite or delete the real notes' files: off.
    static func allowsOutsideWrites(_ mode: Mode = current) -> Bool {
        mode == .real
    }

    /// Why this launch must stop before it touches anything, or nil to go
    /// ahead: a stand-in that's really the real data, or snapshots (which
    /// draw stored notes, meetings and dictations) without a stand-in. The
    /// pill's snapshots read no data, so they may run without one.
    static func launchRefusal(environment: [String: String], mode: Mode) -> String? {
        if case .refused(let why) = mode { return why }
        guard let shots = environment["FNSPEAK_SNAPSHOTS"], !shots.isEmpty,
              environment["FNSPEAK_SNAPSHOT_ONLY"] != "pill", mode.standIn == nil else { return nil }
        return "Snapshots need FNSPEAK_DATA_DIR set to a stand-in data folder, so no real notes, meetings or dictations end up in the pictures.\n"
    }

    /// Follow symlinks in the part of the path that exists, then put back
    /// the rest, so a folder not made yet still compares truly.
    static func resolved(_ url: URL) -> URL {
        let fm = FileManager.default
        var existing = url.standardizedFileURL
        var rest: [String] = []
        while !fm.fileExists(atPath: existing.path), existing.pathComponents.count > 1 {
            rest.insert(existing.lastPathComponent, at: 0)
            existing.deleteLastPathComponent()
        }
        var result = existing.resolvingSymlinksInPath()
        for part in rest { result.appendPathComponent(part, isDirectory: true) }
        return result.standardizedFileURL
    }

    /// Compared without case: the Mac's disks usually ignore it.
    static func isSameOrInside(_ dir: URL, _ folder: URL) -> Bool {
        let a = dir.pathComponents.map { $0.lowercased() }.filter { $0 != "/" }
        let b = folder.pathComponents.map { $0.lowercased() }.filter { $0 != "/" }
        return a.count >= b.count && Array(a.prefix(b.count)) == b
    }
}

extension TestData.Mode {
    var standIn: URL? {
        if case .standIn(let url) = self { return url }
        return nil
    }
}
