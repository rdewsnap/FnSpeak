// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Copies a note or meeting summary into Apple Notes with AppleScript. The
/// first time, macOS asks whether FnSpeak may control Notes.
enum AppleNotes {
    enum SendError: LocalizedError {
        case notAllowed
        case failed(String)

        var errorDescription: String? {
            switch self {
            case .notAllowed:
                return "FnSpeak isn't allowed to control Notes. Turn it on in System Settings → Privacy & Security → Automation → FnSpeak."
            case .failed(let message):
                return "Couldn't send to Apple Notes: \(message)"
            }
        }
    }

    /// Create a note in the folder from settings (made if it's missing), in
    /// the default Notes account.
    static func send(title: String, markdown: String, completion: @escaping (Result<Void, Error>) -> Void) {
        // Never from a stand-in data run into the real Notes app.
        guard TestData.allowsOutsideWrites() else { return completion(.failure(SendError.failed("Off on a test-data run"))) }
        let folder = Preferences.shared.appleNotesFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        let heading = title.trimmingCharacters(in: .whitespacesAndNewlines)
        // Notes takes the title from the first line of the body.
        let body = "<h1>\(MarkdownHTML.escape(heading.isEmpty ? "Untitled" : heading))</h1>\n" + MarkdownHTML.html(strippingTitle(markdown, heading))
        let source = script(folder: folder.isEmpty ? "FnSpeak" : folder, body: body)
        AppleScriptRunner.run(source) { failure in
            guard let failure else { return completion(.success(())) }
            Log.error("Apple Notes: \(failure.code) \(failure.message)")
            // -1743: the user said no (or hasn't been asked and can't be).
            completion(.failure(failure.code == -1743 || failure.code == -1744 ? SendError.notAllowed : SendError.failed(failure.message)))
        }
    }

    /// `send`, with an alert if it fails.
    static func sendShowingErrors(title: String, markdown: String, done: ((Bool) -> Void)? = nil) {
        send(title: title, markdown: markdown) { result in
            switch result {
            case .success:
                done?(true)
            case .failure(let error):
                done?(false)
                showAlert(error)
            }
        }
    }

    /// Whether macOS lets FnSpeak add to Notes.
    enum Access {
        case allowed
        /// The user said no. FnSpeak is listed under Automation, switched off.
        case refused
        /// Never asked, or Notes isn't open so macOS won't say. FnSpeak
        /// isn't listed under Automation until it has asked once.
        case unknown
    }

    /// Looks without asking, so it never puts up the macOS prompt, and
    /// answers on the main thread. macOS may take its time to say.
    static func readAccess(_ completion: @escaping (Access) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            let found = access
            DispatchQueue.main.async { completion(found) }
        }
    }

    private static var access: Access {
        let target = NSAppleEventDescriptor(bundleIdentifier: "com.apple.Notes")
        guard let desc = target.aeDesc else { return .unknown }
        switch AEDeterminePermissionToAutomateTarget(desc, typeWildCard, typeWildCard, false) {
        case noErr: return .allowed
        case OSStatus(errAEEventNotPermitted): return .refused
        default: return .unknown
        }
    }

    /// Ask now, with something harmless, instead of waiting for the first
    /// note to be sent. Opens Notes if it isn't running.
    static func requestAccess(completion: @escaping (Access) -> Void) {
        AppleScriptRunner.run("tell application \"Notes\" to count folders") { failure in
            guard let failure else { return completion(.allowed) }
            Log.error("Apple Notes access: \(failure.code)")
            completion(failure.code == -1743 ? .refused : .unknown)
        }
    }

    static func openAutomationSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation") {
            NSWorkspace.shared.open(url)
        }
    }

    // MARK: - Private

    static func script(folder: String, body: String) -> String {
        let folder = quoted(folder)
        return """
        tell application "Notes"
            tell default account
                if not (exists folder \(folder)) then make new folder with properties {name:\(folder)}
                make new note at folder \(folder) with properties {body:\(quoted(body))}
            end tell
        end tell
        """
    }

    /// An AppleScript string literal: the only way text gets into a script.
    /// Not arguments to `osascript`, which any process could read.
    static func quoted(_ text: String) -> String {
        // Literal: without it a quote followed by an accent mark is one
        // character to Swift, and goes through unescaped.
        "\"" + text.replacingOccurrences(of: "\\", with: "\\\\", options: .literal).replacingOccurrences(of: "\"", with: "\\\"", options: .literal) + "\""
    }

    /// Markdown that starts with `# <title>` would show the title twice.
    private static func strippingTitle(_ markdown: String, _ title: String) -> String {
        let trimmed = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, trimmed.hasPrefix("# \(title)") else { return trimmed }
        return String(trimmed.dropFirst(title.count + 2)).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func showAlert(_ error: Error) {
        let alert = NSAlert()
        alert.messageText = "Couldn't send to Apple Notes"
        alert.informativeText = error.localizedDescription
        if case SendError.notAllowed = error {
            alert.addButton(withTitle: "Open Automation Settings")
            alert.addButton(withTitle: "Cancel")
            NSApp.activate(ignoringOtherApps: true)
            if alert.runModal() == .alertFirstButtonReturn { openAutomationSettings() }
        } else {
            NSApp.activate(ignoringOtherApps: true)
            alert.runModal()
        }
    }
}
