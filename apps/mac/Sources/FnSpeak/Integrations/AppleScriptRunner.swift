// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Runs AppleScript without holding up the app. `NSAppleScript` only works
/// on the main thread, where a script waits for the app it talks to: seconds
/// while Notes opens, two minutes if Notes has hung. So the script goes to
/// `osascript`, one at a time, and is given up on if it never ends. macOS
/// counts what it does as FnSpeak's, permission included.
enum AppleScriptRunner {
    struct Failure: Error, Equatable {
        /// The AppleScript error number, 0 when there isn't one.
        let code: Int
        let message: String
    }

    /// Past AppleScript's own two-minute wait for an answer, with time for
    /// the user to answer macOS's question the first time.
    static let timeout: TimeInterval = 180

    private static let queue = DispatchQueue(label: "com.fnspeak.applescript", qos: .userInitiated)

    /// `completion` gets nil when the script worked, on the main thread.
    static func run(_ source: String, timeout: TimeInterval = timeout, completion: @escaping (Failure?) -> Void) {
        queue.async {
            let failure = execute(source, timeout: timeout)
            DispatchQueue.main.async { completion(failure) }
        }
    }

    private static func execute(_ source: String, timeout: TimeInterval) -> Failure? {
        let script = Process()
        script.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        script.arguments = ["-"]
        let input = Pipe(), errors = Pipe()
        script.standardInput = input
        script.standardOutput = FileHandle.nullDevice
        script.standardError = errors
        // osascript quitting before it has read it all mustn't take FnSpeak with it.
        _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        do { try script.run() } catch { return Failure(code: 0, message: error.localizedDescription) }
        let giveUp = DispatchWorkItem { if script.isRunning { kill(script.processIdentifier, SIGKILL) } }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + timeout, execute: giveUp)
        // Through the pipe rather than the arguments, which any process can read.
        try? input.fileHandleForWriting.write(contentsOf: Data(source.utf8))
        try? input.fileHandleForWriting.close()
        let said = (try? errors.fileHandleForReading.readToEnd()) ?? Data()
        script.waitUntilExit()
        giveUp.cancel()
        if script.terminationReason == .uncaughtSignal { return Failure(code: -1712, message: "The app didn't answer.") }
        guard script.terminationStatus != 0 else { return nil }
        return failure(from: String(decoding: said, as: UTF8.self))
    }

    /// osascript's "12:34: execution error: Notes got an error: … (-1743)".
    static func failure(from text: String) -> Failure {
        var message = text.trimmingCharacters(in: .whitespacesAndNewlines)
        var code = 0
        if let end = message.range(of: #"\s*\(-?\d+\)$"#, options: .regularExpression) {
            code = Int(message[end].trimmingCharacters(in: CharacterSet(charactersIn: " ()\n"))) ?? 0
            message.removeSubrange(end)
        }
        if let start = message.range(of: #"^\d+:\d+: [a-z]+ error: "#, options: .regularExpression) { message.removeSubrange(start) }
        return Failure(code: code, message: message.isEmpty ? "unknown error" : message)
    }
}
