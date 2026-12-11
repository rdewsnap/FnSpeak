// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The audio of dictations whose text isn't there yet, one file each.
/// Owner-only, kept out of Time Machine and Spotlight, and never uploaded or
/// synced. `DictationSafetyNet` deletes a file as soon as its text arrives.
///
/// Not thread-safe: `DictationSafetyNet` calls it from one serial queue.
///
/// A file is a 16-byte header (the letters FNSK, then the version, the
/// number of samples and the length of the note, four bytes each), the note
/// (an `Origin` as JSON) and the samples: 16 kHz, mono, 16-bit. All of it
/// little-endian. Anything else in the folder is deleted by `sweep`.
final class KeptAudio {
    struct Item {
        let id: String
        let date: Date
        let seconds: Double
        /// The user has already been asked about it.
        var offered = false
    }

    /// Where a dictation was being turned into text.
    enum Place: String, Codable {
        case onThisMac
        /// Speech here, cleanup by the user's own model provider.
        case ownModel
        case cloud
    }

    /// How a dictation was made. Never any of its text.
    struct Origin: Codable, Equatable {
        var place: Place
        /// The app it was for.
        var appId: String?
    }

    static let limit = 5
    static let maxAge: TimeInterval = 24 * 3600

    private let root: URL
    private let fm = FileManager.default
    /// Marks a file the user has already been asked about.
    private static let offered = ".offered"
    private static let ending = ".kept"
    private static let noIndex = ".metadata_never_index"
    private static let magic = Data("FNSK".utf8)
    private static let version: UInt32 = 1
    private static let headerBytes = 16
    private static let longestNote = 4_096

    init(root: URL = ModelLocator.supportDirectory.appendingPathComponent("Unfinished", isDirectory: true)) {
        self.root = root
    }

    /// Starts with the time, which is how old the file is known to be.
    static func newId(at date: Date = Date()) -> String {
        "\(Int64(date.timeIntervalSince1970 * 1000))-\(UUID().uuidString.prefix(8))"
    }

    static func date(of id: String) -> Date? {
        id.split(separator: "-").first.flatMap { Double($0) }.map { Date(timeIntervalSince1970: $0 / 1000) }
    }

    /// The items allowed to stay, newest first.
    static func allowed(_ items: [Item], now: Date = Date()) -> [Item] {
        // A date in the future means the clock was changed: past a day of
        // that there's no telling how old the file is.
        Array(items.filter { abs(now.timeIntervalSince($0.date)) < maxAge }.sorted { $0.date > $1.date }.prefix(limit))
    }

    // MARK: - Files

    /// Save 16 kHz mono samples. Written beside its name and moved into
    /// place, so a file that's there is whole.
    func keep(_ samples: [Float], id: String, origin: Origin) throws {
        try prepareFolder()
        let half = root.appendingPathComponent(".\(id).tmp")
        guard fm.createFile(atPath: half.path, contents: try Self.encode(samples, origin), attributes: [.posixPermissions: 0o600]) else {
            try? fm.removeItem(at: half)
            throw CocoaError(.fileWriteUnknown)
        }
        try fm.moveItem(at: half, to: root.appendingPathComponent(id + Self.ending))
    }

    /// Nil when the file isn't there, or isn't whole.
    func read(_ id: String) -> (audio: [Float], origin: Origin)? {
        guard let url = url(id), let data = try? Data(contentsOf: url), let header = Self.header(data, fileSize: data.count) else { return nil }
        let pcm = [UInt8](data.dropFirst(header.start))
        let audio = pcm.withUnsafeBytes { raw in
            (0..<header.samples).map { Float(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: $0 * 2, as: Int16.self))) / 32_767 }
        }
        return (audio, header.origin)
    }

    func remove(_ id: String) {
        while let url = url(id) {
            guard (try? fm.removeItem(at: url)) != nil else { return }
        }
    }

    /// What's there, newest first.
    func items() -> [Item] {
        names().compactMap { name in
            guard name.hasSuffix(Self.ending), let samples = samples(inFile: name) else { return nil }
            let id = Self.id(ofFile: name)
            guard let date = Self.date(of: id) else { return nil }
            return Item(id: id, date: date, seconds: Double(samples) / 16_000, offered: name.hasSuffix(Self.offered + Self.ending))
        }.sorted { $0.date > $1.date }
    }

    /// Delete what's too old or past the limit, and anything that isn't a
    /// whole file of ours. `sparing` are still being worked on: neither
    /// deleted nor counted.
    func sweep(now: Date = Date(), sparing: Set<String> = []) {
        let all = items().filter { !sparing.contains($0.id) }
        let allowed = Set(Self.allowed(all, now: now).map(\.id))
        let staying = allowed.union(sparing)
        for name in names() where name != Self.noIndex {
            if name.hasSuffix(Self.ending), staying.contains(Self.id(ofFile: name)) { continue }
            try? fm.removeItem(at: root.appendingPathComponent(name))
        }
    }

    /// The newest file the user hasn't been asked about. All of them count
    /// as asked about from now on.
    func takeUnoffered() -> Item? {
        let fresh = items().filter { !$0.offered }
        for item in fresh { markOffered(item.id) }
        return fresh.first
    }

    func markOffered(_ id: String) {
        try? fm.moveItem(at: root.appendingPathComponent(id + Self.ending), to: root.appendingPathComponent(id + Self.offered + Self.ending))
    }

    private func names() -> [String] {
        (try? fm.contentsOfDirectory(atPath: root.path)) ?? []
    }

    private static func id(ofFile name: String) -> String {
        String(name.prefix { $0 != "." })
    }

    /// How many samples a file holds, or nil if it isn't a whole one.
    private func samples(inFile name: String) -> Int? {
        guard let file = try? FileHandle(forReadingFrom: root.appendingPathComponent(name)) else { return nil }
        defer { try? file.close() }
        guard let size = try? file.seekToEnd(), (try? file.seek(toOffset: 0)) != nil,
              let start = try? file.read(upToCount: Self.headerBytes + Self.longestNote) else { return nil }
        return Self.header(start, fileSize: Int(size))?.samples
    }

    private func url(_ id: String) -> URL? {
        [id + Self.ending, id + Self.offered + Self.ending].map(root.appendingPathComponent).first { fm.fileExists(atPath: $0.path) }
    }

    private func prepareFolder() throws {
        try fm.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        // Also tightens a folder made some other way.
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        let noIndex = root.appendingPathComponent(Self.noIndex).path
        if !fm.fileExists(atPath: noIndex) { fm.createFile(atPath: noIndex, contents: nil, attributes: [.posixPermissions: 0o600]) }
        var url = root
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    // MARK: - Format

    private static func encode(_ samples: [Float], _ origin: Origin) throws -> Data {
        let note = try JSONEncoder().encode(origin)
        guard note.count <= longestNote else { throw CocoaError(.fileWriteUnknown) }
        var data = Data(capacity: headerBytes + note.count + samples.count * 2)
        data.append(magic)
        for value in [version, UInt32(samples.count), UInt32(note.count)] {
            withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
        }
        data.append(note)
        let pcm = samples.map { Int16((max(-1, min(1, $0)) * 32_767).rounded()).littleEndian }
        pcm.withUnsafeBytes { data.append(contentsOf: $0) }
        return data
    }

    /// What the start of a file says, if it's one of ours and as long as it
    /// should be. `start` is where its samples begin.
    private static func header(_ data: Data, fileSize: Int) -> (samples: Int, start: Int, origin: Origin)? {
        guard data.count > headerBytes, data.prefix(4) == magic else { return nil }
        let numbers = data.dropFirst(4).prefix(12).withUnsafeBytes { raw in
            (0..<3).map { Int(UInt32(littleEndian: raw.loadUnaligned(fromByteOffset: $0 * 4, as: UInt32.self))) }
        }
        let (samples, note) = (numbers[1], numbers[2])
        let start = headerBytes + note
        guard numbers[0] == Int(version), samples > 0, note <= longestNote, data.count >= start, fileSize == start + samples * 2,
              let origin = try? JSONDecoder().decode(Origin.self, from: data.dropFirst(headerBytes).prefix(note)) else { return nil }
        return (samples, start, origin)
    }
}
