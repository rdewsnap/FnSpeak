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
        let selection = selection(in: focused, text: text) ?? NSRange(location: text.length, length: 0)
        (context.textBefore, context.textAfter) = around(text, selection: selection)
        // With something selected, the full stop isn't right before what gets replaced.
        if selection.length == 0 { context.lastInsert = InsertionMemory.lastInsert(appId: context.appId, field: focused) }
        context.screenNames = ScreenNames.near(focused)
        return context
    }

    /// Chromium (Chrome, Electron apps) counts the caret in a rich text box
    /// without the line breaks between its paragraphs, while the value it
    /// reports has them: on the third line the caret reads two characters
    /// early, splitting "ship|." from its full stop. Its own text up to the
    /// caret uses the same count, so lining that up with the value finds
    /// where the caret really is. Nil when the two already agree.
    static func realigned(_ selection: NSRange, in text: NSString, of element: AXUIElement) -> NSRange? {
        let breaks = CharacterSet.newlines
        guard selection.location > 0, selection.location <= 20_000, text.rangeOfCharacter(from: breaks).location != NSNotFound else { return nil }
        func offset(_ location: Int) -> Int? {
            var range = CFRange(location: 0, length: location)
            guard let param = AXValueCreate(.cfRange, &range),
                  let prefix = AXCalls.copy(element, kAXStringForRangeParameterizedAttribute, for: param) as? String else { return nil }
            return lineUp(prefix as NSString, with: text)
        }
        guard let start = offset(selection.location) else { return nil }
        let end = selection.length == 0 ? start : offset(selection.location + selection.length)
        guard let end, end >= start, start != selection.location || end != selection.location + selection.length else { return nil }
        return NSRange(location: start, length: end - start)
    }

    /// Where `prefix` ends in `text`, when `text` starts with it give or take
    /// line breaks that `prefix` leaves out. Nil when they differ otherwise.
    static func lineUp(_ prefix: NSString, with text: NSString) -> Int? {
        let isBreak = { (unit: unichar) in unit == 0x0A || unit == 0x0D || unit == 0x2028 || unit == 0x2029 }
        var at = 0
        for index in 0..<prefix.length {
            let unit = prefix.character(at: index)
            while at < text.length, text.character(at: at) != unit, isBreak(text.character(at: at)) { at += 1 }
            guard at < text.length, text.character(at: at) == unit else { return nil }
            at += 1
        }
        return at
    }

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
        return isPassword(focused)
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
        guard let raw = copy(element, kAXSelectedTextRangeAttribute), CFGetTypeID(raw) == AXValueGetTypeID() else { return nil }
        var range = CFRange()
        guard AXValueGetValue(raw as! AXValue, .cfRange, &range) else { return nil }
        let selection = NSRange(location: max(range.location, 0), length: max(range.length, 0))
        guard let text = text ?? value(of: element).map({ $0 as NSString }) else { return selection }
        return realigned(selection, in: text, of: element) ?? selection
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
