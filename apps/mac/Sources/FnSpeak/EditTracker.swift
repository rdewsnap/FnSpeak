// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The bookkeeping behind `EditWatcher`, kept free of Accessibility so it
/// can be tested: given looks at the field over time, decide when the user
/// has fixed the dictation and what the fix was.
///
/// Two ways an edit gets reported:
/// - it holds still between two looks a few seconds apart (`settled`), or
/// - the dictation vanishes from the field, as when a chat box is sent and
///   empties (`look`). Then the last edit seen holding still for two looks
///   in a row is the fix, since it's what the user sent.
struct EditTracker {
    struct Edit: Equatable {
        /// What FnSpeak typed, and the same region of the field after the fix.
        let inserted: String
        let edited: String
        /// From inserting the dictation to first seeing this edit.
        let secondsAfter: TimeInterval
    }

    /// The field right after insertion, and where the dictation sits in it.
    let original: [UInt16]
    let start: Int
    let end: Int
    /// Edits reaching further than this outside the dictation are other work.
    static let maxSpill = 200

    /// The latest edit seen the same in two looks in a row.
    private(set) var lastStableEdit: Edit?
    /// The dictation left the field with no fix seen first (sent as it was,
    /// or deleted): nothing more to learn from this field, and whatever is
    /// typed into it next is new writing.
    private(set) var done = false
    /// The edit from the previous look, and when it was first seen.
    private var previous: (edited: [UInt16], since: TimeInterval)?
    private var settling: (edited: [UInt16], since: TimeInterval)?

    init(original: [UInt16], start: Int, end: Int) {
        self.original = original
        self.start = start
        self.end = end
    }

    /// A frequent look at the field. Returns the fix if the dictation has
    /// just gone from the field and an edit had held still before it went.
    mutating func look(_ now: [UInt16], at seconds: TimeInterval) -> Edit? {
        guard let (inserted, edited) = region(in: now) else {
            previous = nil
            return nil
        }
        if Self.isGone(edited) {
            done = true
            return lastStableEdit
        }
        if edited == inserted {
            previous = nil
            settling = nil
            lastStableEdit = nil
            return nil
        }
        let since = previous.flatMap { $0.edited == edited ? $0.since : nil } ?? seconds
        if let previous, previous.edited == edited {
            lastStableEdit = Edit(inserted: Self.text(inserted), edited: Self.text(edited), secondsAfter: since)
        }
        previous = (edited, since)
        return nil
    }

    /// The slower look: report an edit once it's the same as at the last
    /// such look, so a half-typed fix isn't taken for the finished one. A
    /// dictation gone from the field reports the last edit that held still.
    mutating func settled(_ now: [UInt16], at seconds: TimeInterval) -> Edit? {
        guard let (inserted, edited) = region(in: now) else { return nil }
        if edited == inserted {
            settling = nil
            return nil
        }
        if Self.isGone(edited) {
            done = true
            return lastStableEdit
        }
        if let settling, settling.edited == edited {
            return Edit(inserted: Self.text(inserted), edited: Self.text(edited), secondsAfter: settling.since)
        }
        settling = (edited, previous.flatMap { $0.edited == edited ? $0.since : nil } ?? seconds)
        return nil
    }

    /// The last look before giving up or moving on (leaving the field,
    /// another app, a new dictation). What's there now counts if it was
    /// already there at the look before, so a fix caught half typed isn't
    /// taken for the finished one; otherwise the last edit that held still.
    func final(_ now: [UInt16], at seconds: TimeInterval) -> Edit? {
        guard let (inserted, edited) = region(in: now), edited != inserted else { return nil }
        if Self.isGone(edited) { return lastStableEdit }
        if let seen = [previous, settling].compactMap({ $0 }).first(where: { $0.edited == edited }) {
            return Edit(inserted: Self.text(inserted), edited: Self.text(edited), secondsAfter: seen.since)
        }
        return lastStableEdit
    }

    /// The dictated region before and after editing: whatever lies between
    /// the unchanged text in front of it and the unchanged text behind it.
    func region(in now: [UInt16]) -> ([UInt16], [UInt16])? {
        let old = original
        var prefix = 0
        while prefix < min(old.count, now.count, start), old[prefix] == now[prefix] { prefix += 1 }
        var suffix = 0
        let tail = old.count - end
        while suffix < min(tail, now.count - prefix), old[old.count - 1 - suffix] == now[now.count - 1 - suffix] { suffix += 1 }
        guard start - prefix <= Self.maxSpill, tail - suffix <= Self.maxSpill else { return nil }

        let inserted = Array(old[prefix..<(old.count - suffix)])
        var edited = Array(now[prefix..<(now.count - suffix)])
        // Anything typed after the dictation is new writing, not a fix.
        let cap = inserted.count * 2 + Self.maxSpill
        if edited.count > cap { edited = Array(edited[..<cap]) }
        return (inserted, edited)
    }

    /// Nothing of the dictation left: sent, cleared or deleted.
    private static func isGone(_ edited: [UInt16]) -> Bool {
        text(edited).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private static func text(_ units: [UInt16]) -> String {
        String(decoding: units, as: UTF16.self)
    }
}
