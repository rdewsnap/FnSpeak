// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices

/// Reads what's on screen right before dictation: the frontmost app, its
/// window title, and the text around the cursor in the focused field.
/// Password fields are never read. Nothing here is stored.
enum ContextReader {
    static func current() -> Context {
        let app = NSWorkspace.shared.frontmostApplication
        var context = Context(
            appId: app?.bundleIdentifier ?? "",
            appName: app?.localizedName ?? "",
            windowTitle: "",
            url: nil,
            textBefore: "",
            style: nil
        )
        // Before anything else is read: a password is never kept.
        PrivateDictation.apply(PrivateDictation.now(), to: &context)
        let prefs = Preferences.shared
        AutomaticLists.push()
        // The style picked in settings for this app or its category; apps
        // with neither are left to the core.
        context.style = prefs.writingStyle(forApp: context.appId)
        guard !prefs.excludedApps.contains(context.appId), AXIsProcessTrusted(), let pid = app?.processIdentifier else { return context }

        let appElement = AXUIElementCreateApplication(pid)
        if let window = element(appElement, kAXFocusedWindowAttribute),
           let title = string(window, kAXTitleAttribute) {
            context.windowTitle = title
        }

        guard prefs.readFocusedField else { return context }
        guard let focused = focusedTextElement(), let value = value(of: focused) else { return context }
        let text = value as NSString
        let caret = caretReading(in: focused, text: text) ?? Caret(range: NSRange(location: text.length, length: 0), sure: true)
        (context.textBefore, context.textAfter) = around(text, selection: caret.range)
        if !caret.sure, caret.range.length == 0 { context.textAfter = unsureAfter(context.textAfter) }
        // With something selected, the full stop isn't right before what
        // gets replaced; with the caret unsure, it may not be either.
        let sureCaret = caret.range.length == 0 && caret.sure ? caret.range.location : nil
        InsertionMemory.noteKeyDown(field: focused, caret: sureCaret)
        context.lastInsert = InsertionMemory.lastInsert(appId: context.appId, field: focused, caret: sureCaret)
        context.screenNames = ScreenNames.near(focused)
        return context
    }

    /// Where the caret is, and whether that's certain.
    struct Caret: Equatable {
        var range: NSRange
        /// False when the reading could be a line break off: then nothing
        /// may be replaced on the strength of it.
        var sure: Bool
    }

    /// The longest text asked of an app to line the caret up. Bigger
    /// fields keep the caret as the app reports it, marked unsure.
    static let lineUpLimit = 20_000

    /// Chromium (Chrome, Electron apps) counts the caret in a rich text box
    /// without the line breaks between its paragraphs, while the value it
    /// reports has them: on the third line the caret reads two characters
    /// early, splitting "ship|." from its full stop. Its own text up to the
    /// caret (`prefix`, asked for by length) uses the same count, so lining
    /// that up with the value finds where the caret really is. The end of
    /// one line and the start of the next read the same in that count;
    /// `atLineStart` tells them apart (nil when it can't), and failing that
    /// the caret is put at the end of the line and marked unsure.
    static func realign(_ selection: NSRange, in text: NSString, prefix: (Int) -> String?,
                        atLineStart: () -> Bool? = { nil }) -> Caret {
        guard text.rangeOfCharacter(from: .newlines).location != NSNotFound else { return Caret(range: selection, sure: true) }
        func offset(_ location: Int) -> (Int, Bool)? {
            if location == 0 { return (0, true) }
            guard location <= lineUpLimit, let prefix = prefix(location) else { return nil }
            return lineUp(prefix as NSString, with: text)
        }
        guard var (start, startSure) = offset(selection.location) else { return Caret(range: selection, sure: false) }
        if !startSure, let lineStart = atLineStart() {
            // Past the one break; a second one (an empty line) leaves it unsure.
            if lineStart { start += 1 }
            startSure = !lineStart || start >= text.length || !isBreak(text.character(at: start))
        }
        guard selection.length > 0 else { return Caret(range: NSRange(location: start, length: 0), sure: startSure) }
        guard let (end, endSure) = offset(selection.location + selection.length), end >= start else {
            return Caret(range: NSRange(location: start, length: min(selection.length, max(0, text.length - start))), sure: false)
        }
        return Caret(range: NSRange(location: start, length: end - start), sure: startSure && endSure)
    }

    /// The text after an unsure caret, as the core should see it. The
    /// caret may sit past the line breaks that follow it (Chromium can't
    /// say, before a blank line), so the text after them is what's after:
    /// the dictation then ends with a space before it, never glued on.
    static func unsureAfter(_ after: String) -> String {
        String(after.drop(while: \.isNewline))
    }

    private static func isBreak(_ unit: unichar) -> Bool {
        unit == 0x0A || unit == 0x0D || unit == 0x2028 || unit == 0x2029
    }

    /// Whether Chromium's caret sits at the start of a paragraph: the step
    /// back from it in Chromium's own text crosses a paragraph boundary,
    /// which reads as no text, where at the end of a line it is the last
    /// character. Nil when the app doesn't say.
    static func caretAtParagraphStart(in element: AXUIElement) -> Bool? {
        guard let range = AXCalls.copy(element, "AXSelectedTextMarkerRange").value,
              CFGetTypeID(range) == AXTextMarkerRangeGetTypeID() else { return nil }
        let start = AXTextMarkerRangeCopyStartMarker(range as! AXTextMarkerRange)
        guard let previous = AXCalls.copy(element, "AXPreviousTextMarkerForTextMarker", for: start),
              let step = AXCalls.copy(element, "AXTextMarkerRangeForUnorderedTextMarkers", for: [previous, start] as CFArray),
              let text = AXCalls.copy(element, "AXStringForTextMarkerRange", for: step) as? String else { return nil }
        return text.allSatisfy(\.isNewline)
    }

    /// Where `prefix` ends in `text`, when `text` starts with it give or take
    /// line breaks that `prefix` leaves out, and whether a line break right
    /// there leaves it unsure which side the caret is on. Nil when the two
    /// differ otherwise.
    static func lineUp(_ prefix: NSString, with text: NSString) -> (Int, Bool)? {
        var at = 0
        for index in 0..<prefix.length {
            let unit = prefix.character(at: index)
            while at < text.length, text.character(at: at) != unit, isBreak(text.character(at: at)) { at += 1 }
            guard at < text.length, text.character(at: at) == unit else { return nil }
            at += 1
        }
        return (at, at >= text.length || !isBreak(text.character(at: at)))
    }

    /// Apps built on Chromium, known by the framework they ship. Native
    /// fields count the caret the way their value reads.
    static func isChromium(pid: pid_t) -> Bool {
        if let known = chromiumApps[pid] { return known }
        let frameworks = NSRunningApplication(processIdentifier: pid)?.bundleURL?.appendingPathComponent("Contents/Frameworks")
        let names = frameworks.flatMap { try? FileManager.default.contentsOfDirectory(atPath: $0.path) } ?? []
        let found = names.contains { name in
            name == "Electron Framework.framework"
                || (name.hasSuffix(".framework")
                    && FileManager.default.fileExists(atPath: frameworks!.appendingPathComponent(name).appendingPathComponent("Resources/chrome_100_percent.pak").path))
        }
        chromiumApps[pid] = found
        return found
    }

    private static var chromiumApps: [pid_t: Bool] = [:]

    /// The text before the selection and after it, capped so huge documents
    /// stay cheap (the core trims the text before further, and only looks
    /// at the start of the text after). Never splits a character.
    static func around(_ text: NSString, selection: NSRange, before: Int = 2000, after: Int = 200) -> (String, String) {
        let start = min(max(selection.location, 0), text.length)
        let end = min(start + max(selection.length, 0), text.length)
        var from = max(0, start - before)
        if from > 0, text.rangeOfComposedCharacterSequence(at: from).location < from {
            from = NSMaxRange(text.rangeOfComposedCharacterSequence(at: from))
        }
        var to = min(text.length, end + after)
        if to < text.length, to > end, NSMaxRange(text.rangeOfComposedCharacterSequence(at: to - 1)) > to {
            to = text.rangeOfComposedCharacterSequence(at: to - 1).location
        }
        return (text.substring(with: NSRange(location: from, length: max(0, start - from))),
                text.substring(with: NSRange(location: end, length: max(0, to - end))))
    }

    /// The focused element, unless it's a password field.
    static func focusedTextElement() -> AXUIElement? {
        guard AXIsProcessTrusted(), let focused = ElectronAccessibility.focusedElement().element else { return nil }
        return isPassword(focused) ? nil : focused
    }

    /// A password field has focus, as far as Accessibility can tell.
    static func isOnPassword() -> Bool {
        guard AXIsProcessTrusted(), let focused = ElectronAccessibility.focusedElement().element else { return false }
        return isPassword(focused)
    }

    /// The same, or nil when the app in front didn't answer in time, so
    /// nobody knows. A caller with something to lose takes that as yes.
    static func passwordFocus() -> Bool? {
        guard AXIsProcessTrusted() else { return false }
        let focus = ElectronAccessibility.focusedElement()
        guard let focused = focus.element else { return focus.code == .cannotComplete ? nil : false }
        return passwordAnswer(role: AXCalls.copy(focused, kAXRoleAttribute), subrole: AXCalls.copy(focused, kAXSubroleAttribute))
    }

    /// From reading the focused element's role and subrole: a password, not
    /// one, or nil when a read timed out and nothing said password.
    static func passwordAnswer(role: (value: CFTypeRef?, code: AXError), subrole: (value: CFTypeRef?, code: AXError)) -> Bool? {
        if isPassword(role: role.value as? String, subrole: subrole.value as? String) { return true }
        return role.code == .cannotComplete || subrole.code == .cannotComplete ? nil : false
    }

    private static func isPassword(_ element: AXUIElement) -> Bool {
        isPassword(role: string(element, kAXRoleAttribute), subrole: string(element, kAXSubroleAttribute))
    }

    static func isPassword(role: String?, subrole: String?) -> Bool {
        role == "AXSecureTextField" || subrole == "AXSecureTextField"
    }

    /// What has the focus inside one app, whichever app is in front.
    static func focusedElement(in pid: pid_t) -> AXUIElement? {
        element(AXUIElementCreateApplication(pid), kAXFocusedUIElementAttribute)
    }

    static func value(of element: AXUIElement) -> String? {
        string(element, kAXValueAttribute)
    }

    /// Start of the selection, in UTF-16 units.
    static func caret(in element: AXUIElement) -> Int? {
        selection(in: element).map(\.location)
    }

    /// The selection, or the caret as an empty one, in UTF-16 units of the
    /// field's value (`text`, read here when not given).
    static func selection(in element: AXUIElement, text: NSString? = nil) -> NSRange? {
        caretReading(in: element, text: text)?.range
    }

    /// The selection, and whether it is certain (see `realign`).
    static func caretReading(in element: AXUIElement, text: NSString? = nil) -> Caret? {
        guard let raw = copy(element, kAXSelectedTextRangeAttribute), CFGetTypeID(raw) == AXValueGetTypeID() else { return nil }
        var range = CFRange()
        guard AXValueGetValue(raw as! AXValue, .cfRange, &range) else { return nil }
        let selection = NSRange(location: max(range.location, 0), length: max(range.length, 0))
        guard let pid = AXCalls.pid(of: element), isChromium(pid: pid),
              let text = text ?? value(of: element).map({ $0 as NSString }) else { return Caret(range: selection, sure: true) }
        return realign(selection, in: text, prefix: { length in
            var range = CFRange(location: 0, length: length)
            guard let param = AXValueCreate(.cfRange, &range) else { return nil }
            return AXCalls.copy(element, kAXStringForRangeParameterizedAttribute, for: param) as? String
        }, atLineStart: { caretAtParagraphStart(in: element) })
    }

    private static func copy(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
        AXCalls.copy(element, name).value
    }

    private static func string(_ element: AXUIElement, _ name: String) -> String? {
        copy(element, name) as? String
    }

    private static func element(_ parent: AXUIElement, _ name: String) -> AXUIElement? {
        guard let value = copy(parent, name), CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        return (value as! AXUIElement)
    }

    /// Accessibility calls are made on the main thread, on the hotkey path,
    /// and by default wait about six seconds for an app that has stopped
    /// answering. Cap every element's wait so a hung app costs a moment, not
    /// a frozen pill. Set on the system-wide element, it applies to all.
    /// `AXCalls` sees that a run of calls only waits once.
    static func limitWaits() {
        AXUIElementSetMessagingTimeout(AXUIElementCreateSystemWide(), 1.5)
    }

    static func requestAccessibility(prompt: Bool) -> Bool {
        let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: prompt] as CFDictionary
        return AXIsProcessTrustedWithOptions(options)
    }
}
