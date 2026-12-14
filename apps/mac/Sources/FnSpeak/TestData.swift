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

    /// The folders a stand-in may never be, sit inside or link into: the
    /// real data folder, the old FnSpeak one it was moved from, the real
    /// logs, and where the app's settings (every one of its defaults
    /// domains) and Keychain items are kept.
    static func realFolders(home: URL = realHome()) -> [URL] {
        let support = home.appendingPathComponent("Library/Application Support", isDirectory: true)
        return [support.appendingPathComponent("FnSpeak", isDirectory: true),
                support.appendingPathComponent("FnSpeak", isDirectory: true),
                home.appendingPathComponent("Library/Logs/FnSpeak", isDirectory: true),
                home.appendingPathComponent("Library/Preferences", isDirectory: true),
                home.appendingPathComponent("Library/Keychains", isDirectory: true)]
    }

    /// The user's home as the user database has it. Not
    /// `homeDirectoryForCurrentUser` or HOME: both follow CFFIXED_USER_HOME
    /// and HOME, so a test run that sets them would move the real folders
    /// out of the way and let the real data pass as a stand-in.
    static func realHome(uid: uid_t = getuid()) -> URL {
        if let entry = getpwuid(uid), let dir = entry.pointee.pw_dir {
            return URL(fileURLWithPath: String(cString: dir), isDirectory: true)
        }
        // No entry for this user: the system's own lookup by name, which
        // also reads the directory service rather than the environment.
        return URL(fileURLWithPath: NSHomeDirectoryForUser(NSUserName()) ?? "/Users/\(NSUserName())", isDirectory: true)
    }

    static func mode(environment: [String: String], realFolders: [URL] = realFolders()) -> Mode {
        guard let raw = environment["FNSPEAK_DATA_DIR"], !raw.isEmpty else { return .real }
        guard let dir = resolvedIfPossible(URL(fileURLWithPath: (raw as NSString).expandingTildeInPath, isDirectory: true)) else {
            return .refused("FNSPEAK_DATA_DIR is \(raw), which can't be followed to a folder (a loop of links?). Give it a folder of its own.\n")
        }
        for real in realFolders where isSameOrInside(dir, resolved(real)) {
            return .refused("FNSPEAK_DATA_DIR is \(dir.path), which is or is inside the real folder \(real.path). "
                + "Give it a folder of its own.\n")
        }
        if let why = linkOut(of: dir, realFolders: realFolders) { return .refused(why) }
        return .standIn(dir)
    }

    /// Why a stand-in still reaches real data through what's in it, or nil:
    /// a real folder sits inside it, or a link anywhere in it (Models, the
    /// databases, Logs, Kept audio, or something inside one of those) is,
    /// leads into, or holds a real folder. Downloads, tests and clean-ups
    /// write and delete there as if it were scratch.
    static func linkOut(of dir: URL, realFolders: [URL]) -> String? {
        let reals = realFolders.map(resolved)
        for real in reals where isSameOrInside(real, dir) {
            return "FNSPEAK_DATA_DIR is \(dir.path), which holds the real folder \(real.path). Give it a folder of its own.\n"
        }
        // Every entry is checked where it really leads, and folders are
        // walked into whether reached directly or through a link, so a
        // safe-looking linked folder can't hold a link to a real one.
        let fm = FileManager.default
        var folders: [(url: URL, depth: Int)] = [(dir, 0)]
        // Folders are told apart by what they are (device and inode), not by
        // name: on a case-sensitive disk `qa` and `QA` are two folders.
        var seen: Set<FileID> = []
        if let root = FileID(dir) { seen.insert(root) }
        var checked = 0
        while let next = folders.popLast() {
            let (folder, depth) = next
            // A folder that can't be listed can't be checked: refused. Only a
            // stand-in that isn't made yet has nothing to check.
            let entries: [URL]
            do {
                entries = try fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            } catch {
                if folder == dir, !fm.fileExists(atPath: dir.path), (try? fm.destinationOfSymbolicLink(atPath: dir.path)) == nil {
                    return nil
                }
                return "\(folder.path) in FNSPEAK_DATA_DIR can't be read, so it can't be checked for links to the real data. "
                    + "Make it readable or take it out.\n"
            }
            for entry in entries {
                checked += 1
                if checked > maxLinkCheckEntries || depth > maxLinkCheckDepth {
                    return "FNSPEAK_DATA_DIR \(dir.path) has too much in it to check for links to the real data "
                        + "(over \(maxLinkCheckEntries) entries or \(maxLinkCheckDepth) folders deep). Give it a smaller folder of its own.\n"
                }
                guard let target = resolvedIfPossible(entry) else {
                    return "\(entry.path) in FNSPEAK_DATA_DIR can't be followed to an end (a loop of links?). Take it out.\n"
                }
                for real in reals where isSameOrInside(target, real) || isSameOrInside(real, target) {
                    return "\(entry.path) in FNSPEAK_DATA_DIR leads to \(target.path), which is or holds the real folder \(real.path). "
                        + "Give the stand-in its own \(entry.lastPathComponent).\n"
                }
                // A hard link is the same file as another name somewhere
                // else, which a path check can't see: refused whatever it is.
                // Anything that can't be looked at (a link to nothing, no
                // permission) can't be checked: refused.
                guard let attributes = try? fm.attributesOfItem(atPath: target.path) else {
                    return "\(entry.path) in FNSPEAK_DATA_DIR leads to \(target.path), which can't be checked. Take it out.\n"
                }
                let type = attributes[.type] as? FileAttributeType
                if type == .typeRegular, let count = attributes[.referenceCount] as? Int, count > 1 {
                    return "\(entry.path) in FNSPEAK_DATA_DIR is a hard link (\(count) names for one file). "
                        + "Give the stand-in its own copy.\n"
                }
                if type == .typeDirectory {
                    guard let id = FileID(target) else {
                        return "\(entry.path) in FNSPEAK_DATA_DIR can't be checked. Take it out.\n"
                    }
                    guard seen.insert(id).inserted else { continue }
                    folders.append((target, depth + 1))
                }
            }
        }
        return nil
    }

    /// A file or folder as the disk knows it, whatever it's called.
    struct FileID: Hashable {
        let device: dev_t
        let inode: ino_t

        init?(_ url: URL) {
            var info = stat()
            guard stat(url.path, &info) == 0 else { return nil }
            device = info.st_dev
            inode = info.st_ino
        }
    }

    /// How far the link check walks before it gives up and refuses.
    static let maxLinkCheckDepth = 32
    static let maxLinkCheckEntries = 200_000

    /// Where an entry really is. A link is followed even when what it
    /// points at doesn't exist yet, so a dangling link into a real folder
    /// can't pass now and be filled in later.
    static func resolvedEntry(_ entry: URL) -> URL {
        resolved(entry)
    }

    /// A path this run may treat as scratch: inside a valid stand-in, and
    /// (links followed) nowhere in the real folders.
    static func isScratch(_ url: URL, mode: Mode = current, realFolders: [URL] = realFolders()) -> Bool {
        guard let standIn = mode.standIn, let target = resolvedIfPossible(url) else { return false }
        return isSameOrInside(target, resolved(standIn))
            && !realFolders.map(resolved).contains { isSameOrInside(target, $0) || isSameOrInside($0, target) }
    }

    /// This process's mode, read once.
    static let current = forProcess(environment: ProcessInfo.processInfo.environment,
                                    testing: NSClassFromString("XCTestCase") != nil)

    /// The mode for a process. Unit tests skip main.swift, so nothing would
    /// stop them on an unset or refused FNSPEAK_DATA_DIR and they'd use the
    /// real data, Keychain items and defaults: under XCTest anything but a
    /// valid stand-in becomes a temporary one of the test run's own.
    static func forProcess(environment: [String: String], testing: Bool, realFolders: [URL] = realFolders(),
                           temporary: URL = FileManager.default.temporaryDirectory) -> Mode {
        let mode = mode(environment: environment, realFolders: realFolders)
        guard testing, mode.standIn == nil else { return mode }
        // TMPDIR comes from the environment too: it gets the same check as
        // any stand-in, and a fixed folder of the test run's own if it fails.
        let candidates = [temporary.appendingPathComponent("FnSpeakTests-Data-\(getpid())", isDirectory: true),
                          URL(fileURLWithPath: "/private/tmp/FnSpeakTests-\(getuid())-\(getpid())", isDirectory: true)]
        for candidate in candidates {
            guard let dir = resolvedIfPossible(candidate) else { continue }
            guard isClear(dir, realFolders: realFolders) else { continue }
            // A folder that can't be made is no stand-in either: next one.
            guard (try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)) != nil,
                  FileManager.default.fileExists(atPath: dir.path), isClear(dir, realFolders: realFolders) else { continue }
            return .standIn(dir)
        }
        return .refused("No temporary folder for the tests is clear of the real FnSpeak folders.\n")
    }

    /// A folder that is not, not inside and not holding a real folder, and
    /// has no link in it leading to one: what every stand-in must be.
    static func isClear(_ dir: URL, realFolders: [URL] = realFolders()) -> Bool {
        guard let dir = resolvedIfPossible(dir) else { return false }
        let reals = realFolders.map(resolved)
        return !reals.contains { isSameOrInside(dir, $0) } && linkOut(of: dir, realFolders: realFolders) == nil
    }

    /// The stand-in folder, when this run has a valid one.
    static var standIn: URL? { current.standIn }

    /// Writes outside the data folder that come from settings (the export
    /// folders, Apple Notes, the calendar, the webhook). Settings are shared
    /// with the real app, and a stand-in database reuses its note ids, so a
    /// test run would overwrite or delete the real notes' files: off.
    static func allowsOutsideWrites(_ mode: Mode = current) -> Bool {
        mode == .real
    }

    /// Whether this run may read the Mac's Contacts and Calendar for
    /// vocabulary. A stand-in run doesn't, even once onboarded with access
    /// granted, unless FNSPEAK_STANDIN_PERSONAL_DATA=1 asks for it: a test
    /// run's vocabulary shouldn't fill up with real names.
    static func readsPersonalData(mode: Mode = current, environment: [String: String] = ProcessInfo.processInfo.environment) -> Bool {
        mode == .real || (mode.standIn != nil && environment["FNSPEAK_STANDIN_PERSONAL_DATA"] == "1")
    }

    /// Why this launch must stop before it touches anything, or nil to go
    /// ahead: a stand-in that's really the real data, snapshots without a
    /// valid stand-in (every snapshot run, the pill's included: a launch
    /// without one migrates, logs and uses the Keychain for real), or a
    /// snapshot folder that is, or is inside, a real folder.
    static func launchRefusal(environment: [String: String], mode: Mode,
                              realFolders: [URL] = realFolders()) -> String? {
        if case .refused(let why) = mode { return why }
        // Set but empty is still a snapshot run asked for: refused, not
        // quietly read as the current folder or as a normal launch.
        if let raw = environment["FNSPEAK_SNAPSHOTS"], raw.trimmingCharacters(in: .whitespaces).isEmpty {
            return "FNSPEAK_SNAPSHOTS is set but empty. Give it a folder of its own, or unset it.\n"
        }
        if environment["FNSPEAK_SNAPSHOTS"] != nil, snapshotFolder(environment) == nil {
            return "FNSPEAK_SNAPSHOTS can't be followed to a folder (a loop of links?). Give it a folder of its own.\n"
        }
        guard let shots = snapshotFolder(environment) else { return nil }
        if !isSafeSnapshotFolder(shots, realFolders: realFolders) {
            return "FNSPEAK_SNAPSHOTS is \(shots.path), which is, is inside or holds a real FnSpeak, settings or Keychain folder. "
                + "Give it a folder of its own.\n"
        }
        if mode.standIn == nil {
            return "Snapshots need FNSPEAK_DATA_DIR set to a stand-in data folder, so no real notes, meetings or dictations end up in the pictures.\n"
        }
        return nil
    }

    /// Where a refusal may be noted beside the pictures (refused.txt), or
    /// nil for stderr only: no snapshot folder, or one that is real.
    static func refusalNoteFolder(environment: [String: String], realFolders: [URL] = realFolders()) -> URL? {
        guard let dir = snapshotFolder(environment), isSafeSnapshotFolder(dir, realFolders: realFolders) else { return nil }
        return dir
    }

    /// The snapshot folder asked for, or nil when there's none to use. The
    /// one rule DevTools and the launch check share: unset or blank is nil.
    static func snapshotFolder(_ environment: [String: String]) -> URL? {
        guard let raw = environment["FNSPEAK_SNAPSHOTS"], !raw.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        // Resolved here, so the folder that's checked is the folder that's
        // written to.
        return resolvedIfPossible(URL(fileURLWithPath: (raw as NSString).expandingTildeInPath, isDirectory: true))
    }

    /// Pictures and refused.txt may be written here: not a real folder,
    /// nothing inside one, and not a folder holding one.
    static func isSafeSnapshotFolder(_ folder: URL, realFolders: [URL] = realFolders()) -> Bool {
        guard let dir = resolvedIfPossible(folder) else { return false }
        return !realFolders.map(resolved).contains { isSameOrInside(dir, $0) || isSameOrInside($0, dir) }
    }

    /// Where a path really leads, the way the file system will walk it:
    /// one part at a time, links followed as they're met (realpath(3) on
    /// each existing prefix, and a link that dangles followed to where it
    /// points), so `..` steps back from where a link went, not from the
    /// link's name. Parts that don't exist yet are added as they are. Every
    /// check and every write uses this, never the raw path.
    static func resolved(_ url: URL) -> URL {
        resolvedIfPossible(url) ?? url.standardizedFileURL
    }

    /// The same, or nil when the path can't be followed to an end: a loop
    /// of links, links nested more than 32 deep, or a part that can't be
    /// read. Every check refuses on nil; `resolved` is only for paths that
    /// are compared against, never accepted.
    static func resolvedIfPossible(_ url: URL) -> URL? {
        resolvedPath(url.path, depth: 0).map { URL(fileURLWithPath: $0, isDirectory: true) }
    }

    private static func resolvedPath(_ path: String, depth: Int) -> String? {
        var parts: [String] = []
        let start = path.hasPrefix("/") ? path : FileManager.default.currentDirectoryPath + "/" + path
        for part in start.split(separator: "/", omittingEmptySubsequences: true).map(String.init) {
            switch part {
            case ".": continue
            case "..": if !parts.isEmpty { parts.removeLast() }
            default: parts.append(part)
            }
            let here = "/" + parts.joined(separator: "/")
            if let real = realpath(here, nil) {
                parts = String(cString: real).split(separator: "/").map(String.init)
                free(real)
                continue
            }
            // Only "not there (yet)" is followed further; a loop or a part
            // that can't be read is no answer at all.
            guard errno == ENOENT else { return nil }
            if let dest = try? FileManager.default.destinationOfSymbolicLink(atPath: here) {
                // A link to something not made yet: what it will be made as.
                guard depth < 32 else { return nil }
                let parent = "/" + parts.dropLast().joined(separator: "/")
                let target = dest.hasPrefix("/") ? dest : parent + "/" + dest
                guard let followed = resolvedPath(target, depth: depth + 1) else { return nil }
                parts = followed.split(separator: "/").map(String.init)
            }
        }
        return "/" + parts.joined(separator: "/")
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

/// Where the app's own settings live. A real run uses the app's defaults
/// domain. A stand-in run never reads or writes it: its settings are a
/// domain of its own, the file `settings.plist` in the stand-in folder
/// (CFPreferences takes an absolute path as a domain name). So a stand-in
/// starts with its own settings, two stand-ins never share any, nothing is
/// left in ~/Library/Preferences, and real ones (ticked action items, the
/// chosen models, onboarding) are never read, moved or removed.
enum AppDefaults {
    /// This process's settings. Everything but AppKit's own keys (the
    /// tooltip delay in main.swift) and the one-time FnSpeak move, which
    /// never runs on a stand-in, goes through here.
    static let shared: UserDefaults = make(for: TestData.current)

    /// The file a stand-in's settings are kept in.
    static func file(in folder: URL) -> URL {
        folder.appendingPathComponent("settings.plist")
    }

    /// The domain a run's settings are in: the app's bundle id on a real
    /// run, the stand-in's settings file (without `.plist`) otherwise.
    static func domain(for mode: TestData.Mode) -> String? {
        switch mode {
        case .real: return Bundle.main.bundleIdentifier
        case .standIn(let folder): return TestData.resolved(file(in: folder)).deletingPathExtension().path
        // About to stop: settings that live nowhere but this process.
        case .refused: return NSTemporaryDirectory() + "FnSpeak-refused-\(getpid())/settings"
        }
    }

    /// The domain this process's settings are in, for the problem report.
    static var domainName: String? { domain(for: TestData.current) }

    static func make(for mode: TestData.Mode) -> UserDefaults {
        guard mode != .real, let domain = domain(for: mode) else { return .standard }
        // A path is never the bundle id, so this can't fail; if it ever did,
        // memory only, never the real domain.
        return UserDefaults(suiteName: domain) ?? UserDefaults(suiteName: "/dev/null/fnspeak-standin") ?? .standard
    }
}
