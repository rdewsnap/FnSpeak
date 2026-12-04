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

    /// The focused element and the result code that came with it. Asks the
    /// whole system first; if the app in front is Electron or Chromium
    /// Embedded and says nothing, switches its Accessibility on once, waits for
    /// the tree, and looks again, also asking that app directly.
    static func focusedElement() -> (element: AXUIElement?, code: AXError) {
        var best = query(AXUIElementCreateSystemWide())
        if isAnswering(role: best.element.flatMap(role)) { return best }
        guard let app = NSWorkspace.shared.frontmostApplication else { return best }
        let pid = app.processIdentifier
        let bundleId = app.bundleIdentifier
        let frameworks = frameworkNames(app.bundleURL)
        let electron = hasMarker(frameworks: frameworks) || (bundleId.map(knownBundleIds.contains) ?? false)
        guard electron else { return best }

        lock.lock()
        let alreadyTried = tried.contains(pid)
        if !alreadyTried { tried.insert(pid) }
        lock.unlock()

        let appElement = AXUIElementCreateApplication(pid)
        let switching = shouldSwitchOn(bundleId: bundleId, frameworks: frameworks, answering: false, alreadyTried: alreadyTried)
        var setCode: AXError?
        var usedEnhanced = false
        if switching {
            var code = AXUIElementSetAttributeValue(appElement, "AXManualAccessibility" as CFString, kCFBooleanTrue)
            if needsEnhancedFallback(code: code) {
                usedEnhanced = true
                code = AXUIElementSetAttributeValue(appElement, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
            }
            setCode = code
        }
        // The system-wide answer can stay empty for these apps where asking
        // the app itself works, so the app is asked directly too.
        for attempt in 0..<(switching && setCode == .success ? 6 : 1) {
            if attempt > 0 { usleep(100_000) }
            let candidates = [query(AXUIElementCreateSystemWide()), query(appElement)]
            if let found = candidates.first(where: { isAnswering(role: $0.element.flatMap(role)) }) { best = found; break }
            if best.element == nil, let some = candidates.first(where: { $0.element != nil }) { best = some }
        }
        if let setCode {
            let now = best.element.flatMap(role).map { "role \($0)" } ?? "no element (code \(best.code.rawValue))"
            Log.info("Accessibility switched on for \(bundleId ?? "?") (pid \(pid)): \(usedEnhanced ? "AXEnhancedUserInterface" : "AXManualAccessibility") result \(setCode.rawValue); focus now \(now)")
        }
        return best
    }

    private static func query(_ source: AXUIElement) -> (element: AXUIElement?, code: AXError) {
        var raw: CFTypeRef?
        let code = AXUIElementCopyAttributeValue(source, kAXFocusedUIElementAttribute as CFString, &raw)
        guard code == .success, let raw, CFGetTypeID(raw) == AXUIElementGetTypeID() else { return (nil, code) }
        // swiftlint:disable:next force_cast
        return (raw as! AXUIElement, code)
    }

    private static func role(_ element: AXUIElement) -> String? {
        var raw: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, kAXRoleAttribute as CFString, &raw) == .success else { return nil }
        return raw as? String
    }

    private static func frameworkNames(_ bundleURL: URL?) -> [String] {
        guard let bundleURL else { return [] }
        let folder = bundleURL.appendingPathComponent("Contents/Frameworks")
        return (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
    }
}
