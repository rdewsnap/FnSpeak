// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// A small rolling log file at ~/Library/Logs/FnSpeak. It records what the
/// app did and how long it took, never what you said.
enum Log {
    enum Level: Int {
        case error = 0, info, debug

        init(setting: String) {
            switch setting {
            case "error": self = .error
            case "debug": self = .debug
            default: self = .info
            }
        }

        var tag: String {
            switch self {
            case .error: return "ERROR"
            case .info: return "INFO"
            case .debug: return "DEBUG"
            }
        }
    }

    static let directory = directory(mode: TestData.current, testing: NSClassFromString("XCTestCase") != nil)

    /// A run on a stand-in data folder (FNSPEAK_DATA_DIR) logs inside it,
    /// not into the real log next to a running copy's. So do the unit
    /// tests, in a temporary folder of their own.
    static func directory(mode: TestData.Mode, testing: Bool = false) -> URL {
        if let dir = mode.standIn {
            return dir.appendingPathComponent("Logs", isDirectory: true)
        }
        if testing {
            return FileManager.default.temporaryDirectory.appendingPathComponent("FnSpeakTests-Logs", isDirectory: true)
        }
        return FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/FnSpeak", isDirectory: true)
    }

    static var fileURL: URL { directory.appendingPathComponent("fnspeak.log") }

    private static let queue = DispatchQueue(label: "com.fnspeak.log", qos: .utility)
    private static let maxBytes = 1_000_000

    static func error(_ message: @autoclosure () -> String) { write(.error, message) }
    static func info(_ message: @autoclosure () -> String) { write(.info, message) }
    static func debug(_ message: @autoclosure () -> String) { write(.debug, message) }

    /// Thread-safe, and costly enough to make once rather than per line.
    private static let timestamp = ISO8601DateFormatter()

    /// The message is only built once the level says it will be written.
    private static func write(_ level: Level, _ message: () -> String) {
        guard level.rawValue <= Level(setting: Preferences.shared.logLevel).rawValue else { return }
        let line = "\(timestamp.string(from: Date())) [\(level.tag)] \(message())\n"
        queue.async {
            let fm = FileManager.default
            try? fm.createDirectory(at: directory, withIntermediateDirectories: true)
            if let size = (try? fm.attributesOfItem(atPath: fileURL.path))?[.size] as? Int, size > maxBytes {
                let old = directory.appendingPathComponent("fnspeak.log.1")
                try? fm.removeItem(at: old)
                try? fm.moveItem(at: fileURL, to: old)
            }
            if !fm.fileExists(atPath: fileURL.path) { fm.createFile(atPath: fileURL.path, contents: nil) }
            guard let handle = try? FileHandle(forWritingTo: fileURL) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(line.utf8))
        }
    }
}
