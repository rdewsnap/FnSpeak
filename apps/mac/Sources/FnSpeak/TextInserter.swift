// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices

/// Puts text into whatever app has focus.
///
/// Default is paste: copy to the clipboard, press ⌘V, then restore what was
/// there. It works almost everywhere. Apps where it doesn't can be switched
/// to direct Accessibility insertion or simulated typing in settings.
enum TextInserter {
    enum Method: String {
        case paste, ax, type
    }

    /// What has keyboard focus, as far as dictated text is concerned.
    enum Target {
        /// A text field: insert.
        case field
        /// Something that plainly isn't one (a button, a list, the desktop).
        case nothing
        /// Can't tell. Plenty of apps say little through Accessibility, so
        /// this is pasted into, with a way to copy the text if it went nowhere.
        /// Only for a focused element with a vague role (an Electron editor
        /// before its app describes it).
        case unknown
        /// Accessibility is off: the focus can't be read and ⌘V can't be
        /// pressed either, so the text goes on the card.
        case unreadable
    }

    /// What to do with a finished dictation.
    enum Delivery {
        /// Into the text box.
        case paste
        /// Paste anyway, and offer Copy on the pill in case it went nowhere.
        case pasteOfferingCopy
        /// Nowhere to put it: open the card to copy it or keep it as a note.
        case card
    }

    private static let textRoles: Set<String> = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField", "AXSecureTextField"]
    /// Roles an app reports when it isn't describing its contents at all
    /// (Electron and browsers until asked), or that may hold an editor.
    static let vagueRoles: Set<String> = ["AXWindow", "AXApplication", "AXGroup", "AXUnknown", "AXWebArea", "AXScrollArea", "AXSplitGroup", "AXLayoutArea"]
    /// Apps checked to describe everything through Accessibility, whose only
    /// text boxes report a text role. In these a vague role, or nothing
    /// focused at all, means there is nowhere for text to go. Finder covers
    /// the desktop: a scroll area holding a group, both "desktop". Checked
    /// on macOS 15 by walking each app's whole tree: the only elements with
    /// settable text were AXTextFields. Add an app only after doing the same.
    static let describesItself: Set<String> = ["com.apple.finder", "com.apple.systempreferences"]

    /// What the last `target()` call saw, for the log: roles and result
    /// codes only, never text.
    static var lastReading = ""
    /// Whether the last `target()` call got an element with a role back, as
    /// opposed to no answer from a busy app.
    static var lastAnswered = false
    /// The element `target` last found focused, to tell one field from another.
    static var lastElement: AXUIElement?

    /// What a paste made without knowing there was a text box turned out to be.
    enum BlindPaste: Equatable {
        /// A text box has focus now: it went in.
        case landed
        /// The app answered and still shows no text box: it went nowhere.
        case nowhere
        /// The app isn't saying: no telling.
        case cantTell
    }

    /// Judge a blind paste from what has focus a moment later. An app that
    /// takes typing from anywhere (a chat app with one box) moves focus to
    /// its box when it does; a web page with nothing selected stays as it was.
    ///
    /// An app that takes a paste into its one box wherever focus is (Claude
    /// Desktop) and still can't be read counts as landed rather than unknown.
    static func blindPaste(after now: Target, answered: Bool, appId: String? = nil) -> BlindPaste {
        if now == .field { return .landed }
        if !answered { return ElectronAccessibility.pasteLandsAnyway(bundleId: appId) ? .landed : .cantTell }
        return .nowhere
    }

    /// Whether there is somewhere for the text to go. Errs towards `.unknown`.
    static func target(trusted: Bool = AXIsProcessTrusted()) -> Target {
        // Without Accessibility neither the focus nor a pasted ⌘V gets
        // through: a blind paste here went nowhere and still said Pasted.
        guard trusted else {
            lastElement = nil
            lastReading = "Accessibility is off"
            lastAnswered = false
            return .unreadable
        }
        let frontmost = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
        let (focused, result) = ElectronAccessibility.focusedElement()
        lastElement = focused
        guard let element = focused else {
            // Nothing reports focus, or the query failed. Electron apps
            // and browsers do both with the cursor in a text box, so this
            // says nothing either way outside the apps that describe
            // themselves.
            let target = classify(role: nil, editableText: false, appId: frontmost)
            lastReading = "no element, AX result \(result.rawValue), \(target)"
            lastAnswered = false
            return target
        }
        var pid: pid_t = 0
        let appId = AXUIElementGetPid(element, &pid) == .success
            ? NSRunningApplication(processIdentifier: pid)?.bundleIdentifier ?? frontmost : frontmost
        var roleRaw: CFTypeRef?
        AXUIElementCopyAttributeValue(element, kAXRoleAttribute as CFString, &roleRaw)
        guard let role = roleRaw as? String else {
            lastReading = "element with no role, \(TextInserter.classify(role: nil, editableText: false, appId: appId))"
            lastAnswered = false
            return classify(role: nil, editableText: false, appId: appId)
        }
        let editable = !textRoles.contains(role) && hasEditableText(element)
        var subRaw: CFTypeRef?
        AXUIElementCopyAttributeValue(element, kAXSubroleAttribute as CFString, &subRaw)
        let target = classify(role: role, editableText: editable, appId: appId)
        lastReading = "role \(role)\((subRaw as? String).map { "/" + $0 } ?? ""), editable text \(editable), \(target)"
        lastAnswered = true
        return target
    }

    /// The focused element's text can be set: a settable selection or a
    /// settable value that is text or empty (a slider's value is settable too).
    private static func hasEditableText(_ element: AXUIElement) -> Bool {
        for attribute in [kAXSelectedTextAttribute, kAXValueAttribute] {
            var settable: DarwinBoolean = false
            if AXUIElementIsAttributeSettable(element, attribute as CFString, &settable) == .success, settable.boolValue {
                var value: CFTypeRef?
                AXUIElementCopyAttributeValue(element, attribute as CFString, &value)
                if value == nil || value is String { return true }
            }
        }
        return false
    }

    /// The rule behind `target()`, without Accessibility. `role` is nil when
    /// nothing reports focus; `appId` is the app that owns the element (or
    /// the frontmost app when there is none).
    static func classify(role: String?, editableText: Bool, appId: String?) -> Target {
        let plain = appId.map(describesItself.contains) ?? false
        guard let role else { return plain ? .nothing : .unknown }
        if textRoles.contains(role) || editableText { return .field }
        if vagueRoles.contains(role) { return plain ? .nothing : .unknown }
        return .nothing
    }

    /// Where a finished dictation goes. Besides the plain cases, this catches
    /// clicking out of the field mid-dictation: it began in a text field and
    /// the same app now reports only something vague (its window, a web
    /// page). A different app that says little may well have an editor
    /// focused, so that is pasted into, with Copy on the pill.
    static func delivery(started: Target, now: Target, sameApp: Bool) -> Delivery {
        switch now {
        case .field: return .paste
        case .nothing, .unreadable: return .card
        case .unknown: return started == .field && sameApp ? .card : .pasteOfferingCopy
        }
    }

    /// Insert `text` at the cursor. `replacingPrevious` characters before
    /// the cursor are replaced along with it: the full stop that becomes a
    /// comma when a dictation carries on the one before.
    static func insert(_ text: String, bundleId: String?, replacingPrevious count: Int = 0) {
        guard !text.isEmpty else { return }
        let override = bundleId.flatMap { Preferences.shared.insertionOverrides[$0] }.flatMap(Method.init(rawValue:))
        switch override ?? .paste {
        case .paste:
            selectPrevious(count)
            paste(text)
        case .ax:
            switch insertViaAccessibility(text, replacingPrevious: count) {
            case .inserted: break
            case .selected: paste(text)
            case .failed:
                selectPrevious(count)
                paste(text)
            }
        case .type:
            selectPrevious(count)
            type(text)
        }
    }

    /// Shift-← `count` times. Key presses, so they land before the paste
    /// or typing posted after them.
    private static func selectPrevious(_ count: Int) {
        for _ in 0..<max(count, 0) {
            postKey(123, flags: .maskShift) // ←
        }
    }

    /// Press Return, e.g. to send a message after dictating it. The delay
    /// lets the target app take in a paste first.
    static func pressReturn(after delay: TimeInterval = 0.15) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
            postKey(36, flags: []) // ↩
        }
    }

    /// Select the previous `count` characters and replace them with `text`.
    /// Used by the swap-to-raw shortcut right after a dictation.
    static func replacePrevious(_ count: Int, with text: String) {
        selectPrevious(count)
        paste(text)
    }

    // MARK: - Methods

    // Markers from nspasteboard.org that ask clipboard managers (Maccy,
    // Paste, Raycast, Alfred…) not to record an entry. Different apps honour
    // different ones, so all three go on.
    private static let transient = NSPasteboard.PasteboardType("org.nspasteboard.TransientType")
    private static let concealed = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
    private static let autoGenerated = NSPasteboard.PasteboardType("org.nspasteboard.AutoGeneratedType")

    /// Seconds before the clipboard is put back after pasting. Not in the UI:
    /// `defaults write com.fnspeak.FnSpeak clipboardRestoreDelay -float 1`
    /// for an app that still pastes the old clipboard.
    private static var restoreDelay: TimeInterval {
        let value = UserDefaults.standard.object(forKey: "clipboardRestoreDelay") as? Double ?? 0.6
        return min(max(value, 0.1), 5)
    }

    /// The clipboard as it was before FnSpeak's pastes. Main thread only.
    private static var restores = RestoreChain<[NSPasteboardItem]>()

    /// Run `work` once no paste is waiting to put the clipboard back, so
    /// something written meanwhile isn't overwritten or snapshotted as the
    /// user's. Main thread.
    static func whenClipboardFree(_ work: @escaping () -> Void) {
        guard restores.isIdle else {
            return DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { whenClipboardFree(work) }
        }
        work()
    }

    /// Quitting: put the user's clipboard back now if a paste hasn't yet,
    /// so FnSpeak's text (a password, say) isn't left on it. Main thread.
    static func restoreClipboardNow() {
        let pb = NSPasteboard.general
        guard let saved = restores.restoreNow(now: pb.changeCount) else { return }
        pb.clearContents()
        let restorable = saved.filter(filesAnswer)
        if !restorable.isEmpty { pb.writeObjects(restorable) }
    }

    /// The app pasted into reads the clipboard some time after ⌘V: another
    /// paste can't replace it sooner than this.
    static let pasteSpacing: TimeInterval = 0.15
    private static var lastPaste: Date?

    /// How long to hold the next paste, so the last one's app still reads
    /// its own text.
    static func waitBeforePaste(lastPaste: Date?, now: Date) -> TimeInterval {
        guard let lastPaste else { return 0 }
        return max(0, pasteSpacing - now.timeIntervalSince(lastPaste))
    }

    private static func paste(_ text: String) {
        let wait = waitBeforePaste(lastPaste: lastPaste, now: Date())
        if wait > 0 { Thread.sleep(forTimeInterval: wait) }
        defer { lastPaste = Date() }
        let pb = NSPasteboard.general
        // Still holding the text of a paste not yet put back: what goes back
        // is what was there before that one, never FnSpeak's own text.
        let saved = restores.willPaste(changeCount: pb.changeCount) { snapshot(pb) }

        pb.clearContents()
        pb.declareTypes([.string, transient, concealed, autoGenerated], owner: nil)
        pb.setString(text, forType: .string)
        for marker in [transient, concealed, autoGenerated] { pb.setData(Data(), forType: marker) }
        let changeCount = pb.changeCount
        restores.didPaste(saved: saved, changeCount: changeCount)

        postKey(9, flags: .maskCommand) // ⌘V

        // Slow apps read the clipboard well after ⌘V; restoring too soon
        // pastes the old contents.
        DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + restoreDelay) {
            let restorable = saved.filter(filesAnswer)
            DispatchQueue.main.async {
                // Not if the user copied something meanwhile, nor if a later
                // paste took over (it puts back the same clipboard itself).
                guard restores.restore(for: changeCount, now: pb.changeCount) != nil else { return }
                pb.clearContents()
                if !restorable.isEmpty { pb.writeObjects(restorable) }
            }
        }
    }

    /// Whether every file this clipboard item points at can be looked up
    /// promptly. Writing a file reference makes the pasteboard look the file
    /// up, and on a volume that has stopped answering (a pulled card, a dead
    /// share) that never returns. It froze the whole app, pill and all, so an
    /// item like that is left out of the restore.
    private static func filesAnswer(_ item: NSPasteboardItem) -> Bool {
        let paths = [NSPasteboard.PasteboardType.fileURL, NSPasteboard.PasteboardType("NSFilenamesPboardType")]
            .compactMap { item.string(forType: $0) }
            .flatMap { value -> [String] in
                if let url = URL(string: value), url.isFileURL { return [url.path] }
                let list = value.data(using: .utf8).flatMap { try? PropertyListSerialization.propertyList(from: $0, format: nil) as? [String] }
                return list ?? []
            }
        guard !paths.isEmpty else { return true }
        let answered = DispatchSemaphore(value: 0)
        // A thread of its own: if the lookup hangs, this is all that's lost.
        Thread.detachNewThread {
            var info = stat()
            for path in paths { _ = stat(path, &info) }
            answered.signal()
        }
        if answered.wait(timeout: .now() + 0.5) == .success { return true }
        Log.error("Clipboard: a copied file didn't answer, so it wasn't put back")
        return false
    }

    private enum AXOutcome {
        case inserted
        /// The characters to replace are selected, but the text didn't go in.
        case selected
        case failed
    }

    private static func insertViaAccessibility(_ text: String, replacingPrevious count: Int) -> AXOutcome {
        let system = AXUIElementCreateSystemWide()
        var focused: CFTypeRef?
        guard AXUIElementCopyAttributeValue(system, kAXFocusedUIElementAttribute as CFString, &focused) == .success,
              let element = focused else { return .failed }
        // swiftlint:disable:next force_cast
        let el = element as! AXUIElement
        // Give the insert the old default wait rather than the short app-wide
        // one: a set that times out still lands later, and falling back to
        // paste then would put the text in twice.
        AXUIElementSetMessagingTimeout(el, 6)
        var selected = false
        if count > 0 {
            guard let range = selectedRange(el), range.location >= count else { return .failed }
            var wider = CFRange(location: range.location - count, length: range.length + count)
            guard let value = AXValueCreate(.cfRange, &wider),
                  AXUIElementSetAttributeValue(el, kAXSelectedTextRangeAttribute as CFString, value) == .success else { return .failed }
            selected = true
        }
        if AXUIElementSetAttributeValue(el, kAXSelectedTextAttribute as CFString, text as CFString) == .success { return .inserted }
        return selected ? .selected : .failed
    }

    private static func selectedRange(_ element: AXUIElement) -> CFRange? {
        var raw: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, kAXSelectedTextRangeAttribute as CFString, &raw) == .success,
              let raw, CFGetTypeID(raw) == AXValueGetTypeID() else { return nil }
        var range = CFRange()
        // swiftlint:disable:next force_cast
        return AXValueGetValue(raw as! AXValue, .cfRange, &range) ? range : nil
    }

    private static func type(_ text: String) {
        let source = CGEventSource(stateID: .combinedSessionState)
        let utf16 = Array(text.utf16)
        var index = 0
        while index < utf16.count {
            let chunk = Array(utf16[index..<min(index + 20, utf16.count)])
            for down in [true, false] {
                let event = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: down)
                event?.keyboardSetUnicodeString(stringLength: chunk.count, unicodeString: chunk)
                event?.post(tap: .cghidEventTap)
            }
            index += 20
            usleep(4_000)
        }
    }

    private static func postKey(_ key: CGKeyCode, flags: CGEventFlags) {
        let source = CGEventSource(stateID: .combinedSessionState)
        for down in [true, false] {
            let event = CGEvent(keyboardEventSource: source, virtualKey: key, keyDown: down)
            event?.flags = flags
            event?.post(tap: .cghidEventTap)
        }
    }

    private static func snapshot(_ pb: NSPasteboard) -> [NSPasteboardItem] {
        (pb.pasteboardItems ?? []).map { item in
            let copy = NSPasteboardItem()
            for type in item.types {
                if let data = item.data(forType: type) { copy.setData(data, forType: type) }
            }
            return copy
        }
    }
}

/// Which paste puts the clipboard back, and with what. Pastes in quick
/// succession share one snapshot: the clipboard from before the first, so a
/// later paste never takes an earlier one's text (a password, say) for the
/// user's and puts it back.
struct RestoreChain<Saved> {
    private var pending: (saved: Saved, changeCount: Int)?

    /// About to paste over a clipboard at `changeCount`. If it still holds
    /// the last paste's text, what that paste saved; otherwise a snapshot.
    mutating func willPaste(changeCount: Int, snapshot: () -> Saved) -> Saved {
        if let pending, pending.changeCount == changeCount { return pending.saved }
        return snapshot()
    }

    /// The paste wrote its text, leaving the clipboard at `changeCount`.
    mutating func didPaste(saved: Saved, changeCount: Int) {
        pending = (saved, changeCount)
    }

    /// No paste is waiting to put the clipboard back.
    var isIdle: Bool { pending == nil }

    /// Quitting: what to put back now for the paste still waiting, if the
    /// clipboard still holds its text.
    mutating func restoreNow(now: Int) -> Saved? {
        guard let pending else { return nil }
        return restore(for: pending.changeCount, now: now)
    }

    /// Time to put back what the paste at `changeCount` saved, the clipboard
    /// now being at `now`. Nil when a later paste is to do it, or when
    /// something else has been copied since.
    mutating func restore(for changeCount: Int, now: Int) -> Saved? {
        guard let pending, pending.changeCount == changeCount else { return nil }
        self.pending = nil
        return now == changeCount ? pending.saved : nil
    }
}
