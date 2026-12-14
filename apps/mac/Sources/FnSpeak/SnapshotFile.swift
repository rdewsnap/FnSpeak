// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The one way snapshots, their notes and refused.txt are written. The
/// folder must pass the real-folder check, and the file is opened without
/// following a link (O_NOFOLLOW) and refused if it's a hard link, so a name
/// in the folder that leads to the real data (`pill-listening.png` linked
/// to notes.db) is never written through.
enum SnapshotFile {
    enum Failure: Error, Equatable {
        case unsafeFolder, notAPlainFile, openFailed(Int32), writeFailed(Int32)
    }

    static func write(_ data: Data, named name: String, in folder: URL, realFolders: [URL] = TestData.realFolders()) throws {
        guard let dir = TestData.resolvedIfPossible(folder), !name.contains("/"),
              TestData.isSafeSnapshotFolder(dir, realFolders: realFolders) else { throw Failure.unsafeFolder }
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let path = dir.appendingPathComponent(name).path
        let fd = open(path, O_WRONLY | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0o644)
        guard fd >= 0 else { throw Failure.openFailed(errno) }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG, info.st_nlink == 1 else { throw Failure.notAPlainFile }
        guard ftruncate(fd, 0) == 0 else { throw Failure.writeFailed(errno) }
        try data.withUnsafeBytes { buffer in
            var offset = 0
            while offset < buffer.count {
                let wrote = Darwin.write(fd, buffer.baseAddress! + offset, buffer.count - offset)
                guard wrote > 0 else { throw Failure.writeFailed(errno) }
                offset += wrote
            }
        }
    }

    static func write(_ text: String, named name: String, in folder: URL) throws {
        try write(Data(text.utf8), named: name, in: folder)
    }
}

extension Data {
    /// Write as a snapshot file: see SnapshotFile.
    func snapshot(named name: String, in folder: URL) throws {
        try SnapshotFile.write(self, named: name, in: folder)
    }
}

extension String {
    /// Write as a snapshot file: see SnapshotFile.
    func snapshot(named name: String, in folder: URL) throws {
        try SnapshotFile.write(Data(utf8), named: name, in: folder)
    }
}
