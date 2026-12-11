// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The audio of dictations whose text isn't there yet, one WAV file each.
/// Owner-only, kept out of Time Machine and Spotlight, and never uploaded or
/// synced. `DictationSafetyNet` deletes a file as soon as its text arrives.
///
/// Not thread-safe: `DictationSafetyNet` calls it from one serial queue.
final class KeptAudio {
    struct Item {
        let id: String
        let date: Date
        let seconds: Double
    }

    static let limit = 5
    static let maxAge: TimeInterval = 24 * 3600

    private let root: URL
    private let fm = FileManager.default
    /// Marks a file that a launch has already asked about.
    private static let offered = ".offered"
    private static let headerBytes = 44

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
    func keep(_ samples: [Float], id: String) throws {
        try prepareFolder()
        let half = root.appendingPathComponent(".\(id).tmp")
        guard fm.createFile(atPath: half.path, contents: Self.wav(samples), attributes: [.posixPermissions: 0o600]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        try fm.moveItem(at: half, to: root.appendingPathComponent("\(id).wav"))
    }

    func audio(_ id: String) -> [Float]? {
        guard let url = url(id), let data = try? Data(contentsOf: url), data.count > Self.headerBytes else { return nil }
        let pcm = [UInt8](data.dropFirst(Self.headerBytes))
        return pcm.withUnsafeBytes { raw in
            (0..<raw.count / 2).map { Float(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: $0 * 2, as: Int16.self))) / 32_767 }
        }
    }

    func remove(_ id: String) {
        while let url = url(id) {
            guard (try? fm.removeItem(at: url)) != nil else { return }
        }
    }

    /// What's there, newest first.
    func items() -> [Item] {
        names().compactMap { name in
            let id = String(name.prefix { $0 != "." })
            guard let date = Self.date(of: id) else { return nil }
            let size = (try? fm.attributesOfItem(atPath: root.appendingPathComponent(name).path)[.size] as? NSNumber)?.doubleValue ?? 0
            return Item(id: id, date: date, seconds: max(0, size - Double(Self.headerBytes)) / 32_000)
        }.sorted { $0.date > $1.date }
    }

    /// Delete what's too old or past the limit. `sparing` are still being
    /// worked on: neither deleted nor counted.
    func sweep(now: Date = Date(), sparing: Set<String> = []) {
        let all = items().filter { !sparing.contains($0.id) }
        let allowed = Set(Self.allowed(all, now: now).map(\.id))
        for item in all where !allowed.contains(item.id) { remove(item.id) }
        for name in (try? fm.contentsOfDirectory(atPath: root.path)) ?? [] where name.hasSuffix(".tmp") {
            try? fm.removeItem(at: root.appendingPathComponent(name))
        }
    }

    /// The newest file no launch has asked about. All of them count as asked
    /// about from now on.
    func takeUnoffered() -> Item? {
        let fresh = items().filter { fm.fileExists(atPath: root.appendingPathComponent("\($0.id).wav").path) }
        for item in fresh {
            try? fm.moveItem(at: root.appendingPathComponent("\(item.id).wav"), to: root.appendingPathComponent("\(item.id)\(Self.offered).wav"))
        }
        return fresh.first
    }

    private func names() -> [String] {
        ((try? fm.contentsOfDirectory(atPath: root.path)) ?? []).filter { $0.hasSuffix(".wav") }
    }

    private func url(_ id: String) -> URL? {
        ["\(id).wav", "\(id)\(Self.offered).wav"].map(root.appendingPathComponent).first { fm.fileExists(atPath: $0.path) }
    }

    private func prepareFolder() throws {
        try fm.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        // Also tightens a folder made some other way.
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        let noIndex = root.appendingPathComponent(".metadata_never_index").path
        if !fm.fileExists(atPath: noIndex) { fm.createFile(atPath: noIndex, contents: nil, attributes: [.posixPermissions: 0o600]) }
        var url = root
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    /// 16 kHz mono 16-bit, with the usual 44-byte header.
    private static func wav(_ samples: [Float]) -> Data {
        let pcm = samples.map { Int16((max(-1, min(1, $0)) * 32_767).rounded()).littleEndian }
        let bytes = UInt32(pcm.count * 2)
        var data = Data(capacity: headerBytes + Int(bytes))
        func add<T: FixedWidthInteger>(_ value: T) { withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) } }
        data.append(contentsOf: "RIFF".utf8)
        add(36 + bytes)
        data.append(contentsOf: "WAVEfmt ".utf8)
        add(UInt32(16))
        add(UInt16(1)) // PCM
        add(UInt16(1)) // mono
        add(UInt32(16_000))
        add(UInt32(32_000))
        add(UInt16(2))
        add(UInt16(16))
        data.append(contentsOf: "data".utf8)
        add(bytes)
        pcm.withUnsafeBytes { data.append(contentsOf: $0) }
        return data
    }
}
