// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import AudioToolbox
import Foundation

/// The capture folder: one folder per day, each with an `index.jsonl` and a
/// FLAC file per dictation. Everything is readable by this user only, kept
/// out of Time Machine and Spotlight, and never uploaded or synced.
///
/// Not thread-safe: `CaptureController` calls it from one serial queue.
final class CaptureStore {
    let root: URL
    private let fm = FileManager.default

    static var defaultRoot: URL {
        ModelLocator.supportDirectory.appendingPathComponent("Capture", isDirectory: true)
    }

    init(root: URL = CaptureStore.defaultRoot) {
        self.root = root
    }

    // MARK: - Folders

    /// Make the folder (and the day's) if needed, user-only.
    @discardableResult
    func dayFolder(_ day: String) throws -> URL {
        try prepareRoot()
        let folder = root.appendingPathComponent(day, isDirectory: true)
        try makePrivateDirectory(folder)
        return folder
    }

    private func prepareRoot() throws {
        try makePrivateDirectory(root)
        let noIndex = root.appendingPathComponent(".metadata_never_index")
        if !fm.fileExists(atPath: noIndex.path) {
            fm.createFile(atPath: noIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
        var url = root
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    private func makePrivateDirectory(_ url: URL) throws {
        if !fm.fileExists(atPath: url.path) {
            try fm.createDirectory(at: url, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        }
        // Also tightens a folder made some other way.
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
    }

    private func index(_ day: String) -> URL {
        root.appendingPathComponent(day, isDirectory: true).appendingPathComponent("index.jsonl")
    }

    // MARK: - Records

    func append(_ record: CaptureRecord, day: String) throws {
        try dayFolder(day)
        var data = try record.line()
        data.append(0x0A)
        let url = index(day)
        if !fm.fileExists(atPath: url.path) {
            fm.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o600])
        }
        let handle = try FileHandle(forWritingTo: url)
        defer { try? handle.close() }
        try handle.seekToEnd()
        try handle.write(contentsOf: data)
    }

    /// Change the record `id` in `day`'s index. Returns false if it isn't there.
    @discardableResult
    func update(id: String, day: String, _ change: (inout CaptureRecord) -> Void) throws -> Bool {
        let url = index(day)
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return false }
        var found = false
        var lines: [String] = []
        for line in text.split(separator: "\n", omittingEmptySubsequences: true) {
            guard !found, let data = line.data(using: .utf8),
                  var record = try? CaptureRecord.decoder.decode(CaptureRecord.self, from: data), record.id == id else {
                lines.append(String(line))
                continue
            }
            change(&record)
            lines.append(String(decoding: try record.line(), as: UTF8.self))
            found = true
        }
        guard found else { return false }
        try writePrivate(Data((lines.joined(separator: "\n") + "\n").utf8), to: url)
        return true
    }

    func records(day: String) -> [CaptureRecord] {
        guard let text = try? String(contentsOf: index(day), encoding: .utf8) else { return [] }
        return text.split(separator: "\n").compactMap { line in
            line.data(using: .utf8).flatMap { try? CaptureRecord.decoder.decode(CaptureRecord.self, from: $0) }
        }
    }

    /// Written to a temporary file and moved into place, user-only.
    private func writePrivate(_ data: Data, to url: URL) throws {
        let temp = url.deletingLastPathComponent().appendingPathComponent(".\(url.lastPathComponent).\(UUID().uuidString)")
        guard fm.createFile(atPath: temp.path, contents: data, attributes: [.posixPermissions: 0o600]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        _ = try fm.replaceItemAt(url, withItemAt: temp)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    // MARK: - Audio

    /// Save 16 kHz mono samples as 16-bit FLAC. Returns the file name.
    func saveAudio(_ samples: [Float], id: String, day: String) throws -> String {
        let folder = try dayFolder(day)
        let name = "\(id).flac"
        let url = folder.appendingPathComponent(name)
        try Self.writeFLAC(samples, to: url)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        return name
    }

    /// 16-bit FLAC through ExtAudioFile: AVAudioFile writes FLAC from a
    /// 24-bit source whatever it's asked, which is twice the size.
    static func writeFLAC(_ samples: [Float], to url: URL) throws {
        var pcm = samples.map { Int16((max(-1, min(1, $0)) * 32_767).rounded()) }
        // Flag 1: from 16-bit source data.
        var fileFormat = AudioStreamBasicDescription(mSampleRate: 16_000, mFormatID: kAudioFormatFLAC, mFormatFlags: 1, mBytesPerPacket: 0,
                                                     mFramesPerPacket: 0, mBytesPerFrame: 0, mChannelsPerFrame: 1, mBitsPerChannel: 0, mReserved: 0)
        var clientFormat = AudioStreamBasicDescription(mSampleRate: 16_000, mFormatID: kAudioFormatLinearPCM,
                                                       mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
                                                       mBytesPerPacket: 2, mFramesPerPacket: 1, mBytesPerFrame: 2, mChannelsPerFrame: 1,
                                                       mBitsPerChannel: 16, mReserved: 0)
        var file: ExtAudioFileRef?
        var status = ExtAudioFileCreateWithURL(url as CFURL, kAudioFileFLACType, &fileFormat, nil, AudioFileFlags.eraseFile.rawValue, &file)
        guard status == noErr, let file else { throw NSError(domain: NSOSStatusErrorDomain, code: Int(status)) }
        defer { ExtAudioFileDispose(file) }
        status = ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, UInt32(MemoryLayout<AudioStreamBasicDescription>.size), &clientFormat)
        guard status == noErr else { throw NSError(domain: NSOSStatusErrorDomain, code: Int(status)) }
        guard !pcm.isEmpty else { return }
        status = pcm.withUnsafeMutableBytes { raw in
            var list = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(mNumberChannels: 1, mDataByteSize: UInt32(raw.count), mData: raw.baseAddress))
            return ExtAudioFileWrite(file, UInt32(raw.count / 2), &list)
        }
        guard status == noErr else { throw NSError(domain: NSOSStatusErrorDomain, code: Int(status)) }
    }

    // MARK: - Housekeeping

    func dayNames() -> [String] {
        ((try? fm.contentsOfDirectory(atPath: root.path)) ?? []).filter(CaptureRules.isDayName).sorted()
    }

    /// Delete day folders older than `days` days. Returns how many went.
    @discardableResult
    func purge(keepDays days: Int, now: Date = Date()) -> Int {
        let expired = CaptureRules.expiredDays(dayNames(), keepDays: days, now: now)
        for day in expired { try? fm.removeItem(at: root.appendingPathComponent(day, isDirectory: true)) }
        return expired.count
    }

    func deleteAll() throws {
        if fm.fileExists(atPath: root.path) { try fm.removeItem(at: root) }
    }

    /// Bytes on disk and how many dictations.
    func usage() -> (bytes: Int64, records: Int) {
        var bytes: Int64 = 0
        var records = 0
        for day in dayNames() {
            let folder = root.appendingPathComponent(day, isDirectory: true)
            for name in (try? fm.contentsOfDirectory(atPath: folder.path)) ?? [] {
                let size = (try? fm.attributesOfItem(atPath: folder.appendingPathComponent(name).path)[.size] as? NSNumber)?.int64Value ?? 0
                bytes += size
            }
            records += self.records(day: day).count
        }
        return (bytes, records)
    }
}
#endif
