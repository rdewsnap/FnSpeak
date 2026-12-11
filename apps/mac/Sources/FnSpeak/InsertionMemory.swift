// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ApplicationServices
import Foundation

/// The last dictation FnSpeak typed and where it went, so the next one can
/// carry it on ("While I was out." then "I saw a cow." becomes one
/// sentence). In memory only, and only ever handed back for the same app
/// and the same field. The core makes the final call: it checks that the
/// text before the cursor still ends with exactly this.
enum InsertionMemory {
    struct Entry {
        let text: String
        let appId: String
        /// The focused field it was typed into.
        let field: AXUIElement
        let at: Date
        /// Where in the field it ended, in UTF-16 units: the caret when the
        /// key went down, less what was deleted, plus what was typed. Nil
        /// when that caret wasn't known for sure; then it is never carried on.
        let end: Int?
    }

    /// The core won't carry on anything older; neither is it sent.
    static let window: TimeInterval = 60

    private(set) static var last: Entry?

    /// The caret read when the key went down, and its field.
    private static var keyDown: (field: AXUIElement, caret: Int)?

    /// Note where the caret was when the key went down: nil when unsure.
    static func noteKeyDown(field: AXUIElement, caret: Int?) {
        keyDown = caret.map { (field, $0) }
    }

    /// Remember a dictation just typed, after deleting `deleteBefore`
    /// characters. Without a field to tie it to there's no telling where it
    /// went, so nothing is kept.
    static func remember(_ text: String, appId: String, field: AXUIElement?, deleteBefore: Int = 0, at: Date = Date()) {
        guard let field, !text.isEmpty, !appId.isEmpty else { return forget() }
        let start = keyDown.flatMap { CFEqual($0.field, field) ? $0.caret : nil }
        last = Entry(text: text, appId: appId, field: field, at: at, end: start.map { max(0, $0 - deleteBefore) + text.utf16.count })
        keyDown = nil
    }

    static func forget() {
        last = nil
        keyDown = nil
    }

    /// The last dictation, if the cursor is in the field it was typed into
    /// and exactly where it ended: an earlier copy of the same words
    /// elsewhere in the field doesn't count.
    static func lastInsert(appId: String, field: AXUIElement?, caret: Int?, now: Date = Date()) -> LastInsert? {
        guard let last, let field, let caret, last.end == caret, matches(last, appId: appId, now: now), CFEqual(last.field, field) else {
            return nil
        }
        return LastInsert(text: last.text, ageMs: UInt64(max(0, now.timeIntervalSince(last.at)) * 1000))
    }

    /// Whether the cursor is still right after the remembered dictation, in
    /// its field, with nothing selected. The field was read when the key
    /// went down; this is checked again just before the full stop is
    /// replaced, in case the user clicked elsewhere meanwhile.
    static func stillAfterLast(appId: String) -> Bool {
        guard let last, matches(last, appId: appId, now: Date()),
              let field = ContextReader.focusedTextElement(), CFEqual(last.field, field),
              let value = ContextReader.value(of: field),
              let caret = ContextReader.caretReading(in: field, text: value as NSString), caret.sure, caret.range.length == 0,
              caret.range.location == last.end else { return false }
        return ContextReader.around(value as NSString, selection: caret.range).0.hasSuffix(last.text)
    }

    /// Same app, recent, and not FnSpeak's own windows (the notes bar
    /// takes dictations its own way).
    static func matches(_ entry: Entry, appId: String, now: Date) -> Bool {
        let age = now.timeIntervalSince(entry.at)
        return entry.appId == appId && appId != ownBundleId && age >= 0 && age <= window
    }

    private static let ownBundleId = Bundle.main.bundleIdentifier ?? "com.fnspeak.FnSpeak"
}
