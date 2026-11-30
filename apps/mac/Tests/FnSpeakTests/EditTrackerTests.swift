// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// What the edit watcher makes of successive looks at a field after a
/// dictation went into it.
final class EditTrackerTests: XCTestCase {
    private let dictated = "I watched the talk Karpathi gave on tokenizers."

    private func tracker(before: String = "", after: String = "") -> EditTracker {
        let field = before + dictated + after
        let start = (before as NSString).length
        return EditTracker(original: Array(field.utf16), start: start, end: start + (dictated as NSString).length)
    }

    private func look(_ t: inout EditTracker, _ field: String, at seconds: TimeInterval) -> EditTracker.Edit? {
        t.look(Array(field.utf16), at: seconds)
    }

    /// The owner's case: fix the name, press Return, and the chat box empties
    /// before the old once-every-few-seconds look ever saw the fix.
    func testAFixSentStraightAwayIsStillCaught() {
        var t = tracker()
        let fixed = dictated.replacingOccurrences(of: "Karpathi", with: "Karpathy")
        XCTAssertNil(look(&t, dictated, at: 1))
        XCTAssertNil(look(&t, fixed, at: 3))
        XCTAssertNil(look(&t, fixed, at: 4))
        // Sent: the field is empty now.
        let edit = look(&t, "", at: 5)
        XCTAssertEqual(edit?.inserted, dictated)
        XCTAssertEqual(edit?.edited, fixed)
        XCTAssertEqual(edit?.secondsAfter, 3)
    }

    /// A state seen only once might be a fix half typed.
    func testAHalfTypedFixIsNotReportedWhenTheFieldEmpties() {
        var t = tracker()
        XCTAssertNil(look(&t, dictated.replacingOccurrences(of: "Karpathi", with: "Karpath"), at: 2))
        XCTAssertNil(look(&t, "", at: 3))
    }

    /// Without a send, an edit that holds still is reported as before.
    func testAnEditThatHoldsStillIsReported() {
        var t = tracker(before: "Notes so far. ", after: " More later.")
        let fixed = "Notes so far. " + dictated.replacingOccurrences(of: "Karpathi", with: "Karpathy") + " More later."
        XCTAssertNil(t.settled(Array(fixed.utf16), at: 9))
        let edit = t.settled(Array(fixed.utf16), at: 13)
        XCTAssertEqual(edit?.edited, dictated.replacingOccurrences(of: "Karpathi", with: "Karpathy"))
        XCTAssertEqual(edit?.secondsAfter, 9)
    }

    /// Sent as it was: the next message typed into the box is new writing.
    func testADictationSentUneditedEndsTheWatch() {
        var t = tracker()
        XCTAssertNil(look(&t, dictated, at: 1))
        XCTAssertNil(look(&t, "", at: 2))
        XCTAssertTrue(t.done)
    }

    /// Leaving the field mid-fix doesn't report the half-typed state.
    func testLeavingMidFixReportsOnlyWhatHeldStill() {
        var t = tracker()
        let half = dictated.replacingOccurrences(of: "Karpathi", with: "Karpat")
        XCTAssertNil(look(&t, half, at: 2))
        XCTAssertNil(t.final(Array(dictated.replacingOccurrences(of: "Karpathi", with: "Karpathy").utf16), at: 2.5))
        let fixed = dictated.replacingOccurrences(of: "Karpathi", with: "Karpathy")
        XCTAssertNil(look(&t, fixed, at: 3))
        XCTAssertEqual(t.final(Array(fixed.utf16), at: 3.5)?.edited, fixed)
    }

    /// Undoing an edit and making it again starts the wait over.
    func testARevertedEditStartsOver() {
        var t = tracker()
        let fixed = Array(dictated.replacingOccurrences(of: "Karpathi", with: "Karpathy").utf16)
        XCTAssertNil(t.settled(fixed, at: 8))
        XCTAssertNil(t.settled(Array(dictated.utf16), at: 12))
        XCTAssertNil(t.settled(fixed, at: 16))
        XCTAssertEqual(t.settled(fixed, at: 20)?.secondsAfter, 16)
    }

    func testDeletingTheDictationTeachesNothing() {
        var t = tracker()
        XCTAssertNil(look(&t, dictated, at: 1))
        XCTAssertNil(look(&t, "", at: 2))
        XCTAssertNil(t.lastStableEdit)
    }

    func testTextTypedFarAwayIsNotPartOfTheDictation() {
        var t = tracker(before: String(repeating: "x", count: 300))
        // Something 300 characters before the dictation changed: not a fix to it.
        let field = "y" + String(repeating: "x", count: 299) + dictated
        XCTAssertNil(look(&t, field, at: 2))
        XCTAssertNil(look(&t, field, at: 3))
        XCTAssertNil(t.lastStableEdit)
    }
}
