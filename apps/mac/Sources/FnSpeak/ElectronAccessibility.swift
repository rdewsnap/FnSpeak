// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices

/// Reads the focused element, and switches on Accessibility inside Electron
/// and Chromium Embedded apps when they say nothing.
///
/// Those apps build their accessibility tree for other apps only when asked.
/// Until then the focused element is "no value" (-25212) and the window holds
/// a handful of groups, so a text box can't be seen. Setting
/// `AXManualAccessibility` on the app's element asks for the tree. It is what
/// Electron documents, and unlike `AXEnhancedUserInterface` it has no
/// window-animation side effects. The older attribute is only used for an app
/// that doesn't know the newer one (Spotify answers "unsupported").
///
/// Checked on macOS 15 against Claude Desktop: setting it took the window
/// tree from about 10 nodes to about 570 and the app's focused element from
/// "no value" to an element with a role.
enum ElectronAccessibility {
    /// Framework folders inside an app bundle that mark it as Electron or
    /// Chromium Embedded. Browsers (Chrome, Edge, Brave) are left alone on
    /// purpose: a full tree costs them speed on every page.
    static let frameworkMarkers: Set<String> = ["Electron Framework.framework", "Chromium Embedded Framework.framework"]

    /// Electron apps recognised by bundle id when the bundle can't be read.
    static let knownBundleIds: Set<String> = [
        "com.anthropic.claudefordesktop", "com.todesktop.230313mzl4w4u92", "com.microsoft.VSCode",
        "com.tinyspeck.slackmacgap", "com.hnc.Discord", "md.obsidian", "notion.id",
    ]

    /// Apps that take a paste into their one text box wherever focus is, so a
    /// paste there landed even when Accessibility can't show the box.
    static let takesPasteAnywhere: Set<String> = ["com.anthropic.claudefordesktop"]

    // MARK: - Decisions (pure)

    /// Whether a folder listing of `Contents/Frameworks` marks an Electron or
    /// Chromium Embedded app.
    static func hasMarker(frameworks: [String]) -> Bool {
        frameworks.contains(where: frameworkMarkers.contains)
    }

    /// Whether to switch Accessibility on for an app now: it is built on
    /// Electron or Chromium Embedded, it isn't already describing a focused
    /// element, and it hasn't been tried (this process id) before.
    static func shouldSwitchOn(bundleId: String?, frameworks: [String], answering: Bool, alreadyTried: Bool) -> Bool {
        guard !answering, !alreadyTried else { return false }
        return hasMarker(frameworks: frameworks) || (bundleId.map(knownBundleIds.contains) ?? false)
    }

    /// An element with a role that says something about the focus: a text
    /// role, or a specific one (a button). Vague roles (a window, a web area)
    /// are what an app reports before its tree is built.
    static func isAnswering(role: String?) -> Bool {
        guard let role else { return false }
        return !TextInserter.vagueRoles.contains(role)
    }

    /// Whether `AXManualAccessibility` failed in a way that means the app
    /// doesn't know it: attribute unsupported or the call not allowed here.
    static func needsEnhancedFallback(code: AXError) -> Bool {
        code == .attributeUnsupported || code == .actionUnsupported
    }

    /// Whether a paste with no readable text box can be taken as landed.
    static func pasteLandsAnyway(bundleId: String?) -> Bool {
        bundleId.map(takesPasteAnywhere.contains) ?? false
    }

    // MARK: - Reading

    private static let lock = NSLock()
    private static var tried = Set<pid_t>()
    /// How many times each process has refused the switch.
    private static var refusals: [pid_t: Int] = [:]
    /// An app that refuses the switch this often always will.
    static let maxTries = 3
    private static var observers: [NSObjectProtocol] = []

    /// Marks a process as tried; false when it already was.
    static func claim(pid: pid_t) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return tried.insert(pid).inserted
    }

    /// Forgets a process that quit, so the set doesn't grow and a reused
    /// process id isn't taken for an app already switched on.
    static func forget(pid: pid_t) {
        lock.lock()
        tried.remove(pid)
        refusals[pid] = nil
        lock.unlock()
    }

    /// Records how a switch-on went. A failure (likely an app still
    /// launching) releases the process id so the next activation or
    /// dictation tries once more, up to `maxTries`; a success, or the last
    /// try, keeps it claimed.
    @discardableResult
    static func settle(pid: pid_t, code: AXError) -> Bool {
        guard code != .success else { return true }
        lock.lock()
        defer { lock.unlock() }
        refusals[pid, default: 0] += 1
        if refusals[pid, default: 0] < maxTries { tried.remove(pid) }
        return false
    }

    static func hasTried(pid: pid_t) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return tried.contains(pid)
    }

    /// Switches Accessibility on for an Electron app as soon as it comes to
    /// the front, off the main thread, so by the time the user dictates it
    /// is already built and no dictation waits on it. Also forgets apps that
    /// quit. Call once at launch.
    static func startWatching() {
        guard observers.isEmpty else { return }
        let center = NSWorkspace.shared.notificationCenter
        observers.append(center.addObserver(forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main) { note in
            guard let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication else { return }
            DispatchQueue.global(qos: .utility).async { prepare(app) }
        })
        observers.append(center.addObserver(forName: NSWorkspace.didTerminateApplicationNotification, object: nil, queue: .main) { note in
            guard let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication else { return }
            forget(pid: app.processIdentifier)
        })
    }

    /// Switches the app's Accessibility on once, if it is Electron.
    private static func prepare(_ app: NSRunningApplication) {
        guard AXIsProcessTrusted(), app.processIdentifier > 0 else { return }
        let bundleId = app.bundleIdentifier
        let frameworks = frameworkNames(app.bundleURL)
        let pid = app.processIdentifier
        guard shouldSwitchOn(bundleId: bundleId, frameworks: frameworks, answering: false, alreadyTried: hasTried(pid: pid)),
              claim(pid: pid) else { return }
        let (code, enhanced) = switchOn(AXUIElementCreateApplication(pid))
        settle(pid: pid, code: code)
        Log.info("Accessibility switched on for \(bundleId ?? "?") (pid \(pid)) on activation: \(enhanced ? "AXEnhancedUserInterface" : "AXManualAccessibility") result \(code.rawValue)")
    }

    private static func switchOn(_ appElement: AXUIElement) -> (code: AXError, enhanced: Bool) {
        var code = AXCalls.set(appElement, "AXManualAccessibility", kCFBooleanTrue)
        guard needsEnhancedFallback(code: code) else { return (code, false) }
        code = AXCalls.set(appElement, "AXEnhancedUserInterface", kCFBooleanTrue)
        return (code, true)
    }

    /// The focused element and the result code that came with it. Asks the
    /// whole system first; if the app in front is Electron or Chromium
    /// Embedded and says nothing, switches its Accessibility on (once, if it
    /// wasn't already when the app came to the front) and asks that app
    /// directly. It never waits for the tree to build: the mic is about to
    /// open, and the tree is ready from the next time.
    static func focusedElement() -> (element: AXUIElement?, code: AXError) {
        var best = query(AXUIElementCreateSystemWide())
        if isAnswering(role: best.element.flatMap(role)) { return best }
        guard let app = NSWorkspace.shared.frontmostApplication else { return best }
        let pid = app.processIdentifier
        let bundleId = app.bundleIdentifier
        let frameworks = frameworkNames(app.bundleURL)
        let electron = hasMarker(frameworks: frameworks) || (bundleId.map(knownBundleIds.contains) ?? false)
        guard electron else { return best }

        let alreadyTried = hasTried(pid: pid)
        let switching = shouldSwitchOn(bundleId: bundleId, frameworks: frameworks, answering: false, alreadyTried: alreadyTried) && claim(pid: pid)
        let appElement = AXUIElementCreateApplication(pid)
        var setCode: AXError?
        var usedEnhanced = false
        if switching {
            let result = switchOn(appElement)
            setCode = result.code
            settle(pid: pid, code: result.code)
            usedEnhanced = result.enhanced
        }
        // The system-wide answer can stay empty for these apps where asking
        // the app itself works, so the app is asked directly too.
        let candidates = [best, query(appElement)]
        if let found = candidates.first(where: { isAnswering(role: $0.element.flatMap(role)) }) {
            best = found
        } else if best.element == nil, let some = candidates.first(where: { $0.element != nil }) {
            best = some
        }
        if let setCode {
            let now = best.element.flatMap(role).map { "role \($0)" } ?? "no element (code \(best.code.rawValue))"
            Log.info("Accessibility switched on for \(bundleId ?? "?") (pid \(pid)): \(usedEnhanced ? "AXEnhancedUserInterface" : "AXManualAccessibility") result \(setCode.rawValue); focus now \(now)")
        }
        return best
    }

    private static func query(_ source: AXUIElement) -> (element: AXUIElement?, code: AXError) {
        let (raw, code) = AXCalls.copy(source, kAXFocusedUIElementAttribute)
        guard code == .success, let raw, CFGetTypeID(raw) == AXUIElementGetTypeID() else { return (nil, code) }
        // swiftlint:disable:next force_cast
        return (raw as! AXUIElement, code)
    }

    private static func role(_ element: AXUIElement) -> String? {
        AXCalls.copy(element, kAXRoleAttribute).value as? String
    }

    private static func frameworkNames(_ bundleURL: URL?) -> [String] {
        guard let bundleURL else { return [] }
        let folder = bundleURL.appendingPathComponent("Contents/Frameworks")
        return (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
    }
}
