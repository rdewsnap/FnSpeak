// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ApplicationServices
import XCTest
@testable import FnSpeak

/// What the Mac app hands the core so a dictation joins up with the text
/// around the cursor: the text on both sides, and the last dictation when
/// the cursor is still in the field it went into.
final class CursorFitTests: XCTestCase {
    override func tearDown() {
        InsertionMemory.forget()
    }

    func testReadsTheTextOnBothSidesOfTheSelection() {
        let text = "The report is due Friday." as NSString
        let (before, after) = ContextReader.around(text, selection: NSRange(location: 11, length: 0))
        XCTAssertEqual(before, "The report ")
        XCTAssertEqual(after, "is due Friday.")
        // A selection is replaced, so what follows it is what's after.
        let (b, a) = ContextReader.around(text, selection: NSRange(location: 4, length: 7))
        XCTAssertEqual(b, "The ")
        XCTAssertEqual(a, "is due Friday.")
        // A caret past the end (some apps report one) is the end.
        let (end, none) = ContextReader.around(text, selection: NSRange(location: 99, length: 0))
        XCTAssertEqual(end, text as String)
        XCTAssertEqual(none, "")
    }

    // Chrome and Electron rich text boxes count the caret without their
    // paragraph breaks; their text up to the caret lines it back up.
    func testLinesUpACaretCountedWithoutParagraphBreaks() {
        let text = "First line.\n2. Second line.\n3. Third" as NSString
        // Mid-line on the second line: certain.
        XCTAssertEqual(ContextReader.lineUp("First line.2. Second", with: text)?.0, 21)
        XCTAssertEqual(ContextReader.lineUp("First line.2. Second", with: text)?.1, true)
        // Before a line break: the end of the line, but unsure.
        let end = ContextReader.lineUp("First line.2. Second line.", with: text)
        XCTAssertEqual(end?.0, 27)
        XCTAssertEqual(end?.1, false)
        let (before, after) = ContextReader.around(text, selection: NSRange(location: 27, length: 0))
        XCTAssertTrue(before.hasSuffix("Second line."))
        XCTAssertTrue(after.hasPrefix("\n3."))
        // The box's own text keeps a break it counted.
        XCTAssertEqual(ContextReader.lineUp("First line.2. Second line.\n3. ", with: text)?.0, 31)
        // Plain fields already agree.
        XCTAssertEqual(ContextReader.lineUp("First line.\n2.", with: text)?.0, 14)
        XCTAssertEqual(ContextReader.lineUp("", with: text)?.0, 0)
        // Anything but a missing break means the texts differ: no guess.
        XCTAssertNil(ContextReader.lineUp("First lime.", with: text))
        XCTAssertNil(ContextReader.lineUp("First line.\n2. Second line.\n3. Third and more", with: text))
    }

    /// What a Chromium box answers for its text up to `length`: the value
    /// without its line breaks, as Chrome does.
    private func chromium(_ text: NSString, asked: ((Int) -> Void)? = nil) -> (Int) -> String? {
        let flat = (text as String).replacingOccurrences(of: "\n", with: "") as NSString
        return { length in
            asked?(length)
            return length <= flat.length ? flat.substring(to: length) : nil
        }
    }

    // Review case: the end of "While I was out." and the start of "Next"
    // read the same. Either way nothing may be replaced on that reading.
    func testACaretBesideALineBreakIsUnsure() {
        let text = "Intro.\nWhile I was out.\nNext" as NSString
        let caret = ContextReader.realign(NSRange(location: 22, length: 0), in: text, prefix: chromium(text))
        XCTAssertEqual(caret, ContextReader.Caret(range: NSRange(location: 23, length: 0), sure: false))
        // When the box can say which side it is on, it is sure.
        let atEnd = ContextReader.realign(NSRange(location: 22, length: 0), in: text, prefix: chromium(text), atLineStart: { false })
        XCTAssertEqual(atEnd, ContextReader.Caret(range: NSRange(location: 23, length: 0), sure: true))
        let atStart = ContextReader.realign(NSRange(location: 22, length: 0), in: text, prefix: chromium(text), atLineStart: { true })
        XCTAssertEqual(atStart, ContextReader.Caret(range: NSRange(location: 24, length: 0), sure: true))
        // Review case: "draft notes\n|API endpoints." reads as the start of the line.
        let notes = "draft notes\nAPI endpoints." as NSString
        let line = ContextReader.realign(NSRange(location: 11, length: 0), in: notes, prefix: chromium(notes), atLineStart: { true })
        XCTAssertEqual(ContextReader.around(notes, selection: line.range).0, "draft notes\n")
        // Before an empty line, past the first break is still unsure.
        let gap = "One.\n\nTwo." as NSString
        let empty = ContextReader.realign(NSRange(location: 4, length: 0), in: gap, prefix: chromium(gap), atLineStart: { true })
        XCTAssertEqual(empty, ContextReader.Caret(range: NSRange(location: 5, length: 0), sure: false))
        // Review case: before "API endpoints." past a blank line, Chromium
        // can't say which break the caret is past; what's after it is
        // still the next line's text, so nothing is glued to it.
        let blank = "First.\n\nAPI endpoints." as NSString
        let past = ContextReader.realign(NSRange(location: 6, length: 0), in: blank, prefix: chromium(blank), atLineStart: { true })
        XCTAssertFalse(past.sure)
        XCTAssertEqual(ContextReader.unsureAfter(ContextReader.around(blank, selection: past.range).1), "API endpoints.")
        XCTAssertEqual(ContextReader.unsureAfter("\n\nNext"), "Next")
        XCTAssertEqual(ContextReader.unsureAfter("same line"), "same line")
        // Mid-line it is sure.
        let mid = ContextReader.realign(NSRange(location: 24, length: 0), in: text, prefix: chromium(text))
        XCTAssertEqual(mid, ContextReader.Caret(range: NSRange(location: 26, length: 0), sure: true))
    }

    func testRealignsBothEndsOfASelectionFromTheStart() {
        let text = "Line one.\nThis is the replacement.\nEnd" as NSString
        // "Line one.This is the replacement" is 32 in Chromium's count.
        let caret = ContextReader.realign(NSRange(location: 0, length: 32), in: text, prefix: chromium(text))
        XCTAssertEqual(caret, ContextReader.Caret(range: NSRange(location: 0, length: 33), sure: true))
        XCTAssertEqual(ContextReader.around(text, selection: caret.range).1, ".\nEnd")
    }

    func testNeverAsksForMoreThanTheLimit() {
        let text = (String(repeating: "word\n", count: 30_000)) as NSString
        var asked: [Int] = []
        let caret = ContextReader.realign(NSRange(location: 100, length: 100_001 - 100), in: text, prefix: chromium(text) { asked.append($0) })
        XCTAssertTrue(asked.allSatisfy { $0 <= ContextReader.lineUpLimit }, "\(asked)")
        XCTAssertFalse(caret.sure)
        let far = ContextReader.realign(NSRange(location: 100_001, length: 0), in: text, prefix: chromium(text) { asked.append($0) })
        XCTAssertEqual(far, ContextReader.Caret(range: NSRange(location: 100_001, length: 0), sure: false))
        XCTAssertTrue(asked.allSatisfy { $0 <= ContextReader.lineUpLimit })
    }

    func testOnlyChromiumAppsAreRealigned() {
        XCTAssertFalse(ContextReader.isChromium(pid: getpid()))
        // A field with no line breaks is taken as read.
        let caret = ContextReader.realign(NSRange(location: 3, length: 0), in: "One line" as NSString) { _ in XCTFail("asked"); return nil }
        XCTAssertEqual(caret, ContextReader.Caret(range: NSRange(location: 3, length: 0), sure: true))
    }

    func testCapsBothSidesWithoutSplittingACharacter() {
        let text = (String(repeating: "a", count: 10) + "😀" + "b" + "😀" + String(repeating: "c", count: 10)) as NSString
        // The caret sits between "b" and the second emoji.
        let caret = 13
        let (before, after) = ContextReader.around(text, selection: NSRange(location: caret, length: 0), before: 2, after: 1)
        XCTAssertEqual(before, "b", "the first emoji's low half is left out, not garbled")
        XCTAssertEqual(after, "", "half an emoji is left out")
        let (_, whole) = ContextReader.around(text, selection: NSRange(location: caret, length: 0), before: 2, after: 2)
        XCTAssertEqual(whole, "😀")
    }

    func testHandsBackTheLastDictationOnlyForTheSameAppAndField() {
        let field = AXUIElementCreateApplication(getpid())
        let other = AXUIElementCreateApplication(1)
        let typed = Date()
        // Typed at 10, so it ends at 26.
        InsertionMemory.noteKeyDown(field: field, caret: 10)
        InsertionMemory.remember("While I was out.", appId: "com.apple.TextEdit", field: field, at: typed)
        let soon = typed.addingTimeInterval(5)
        let last = InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: AXUIElementCreateApplication(getpid()), caret: 26, now: soon)
        XCTAssertEqual(last?.text, "While I was out.")
        XCTAssertEqual(last?.ageMs, 5_000)
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.Notes", field: field, caret: 26, now: soon), "another app")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: other, caret: 26, now: soon), "another field")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: nil, caret: 26, now: soon), "no field to compare")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: field, caret: 26, now: typed.addingTimeInterval(61)), "too long ago")
    }

    // Review case: "While I was out. Keep this." typed earlier, the same
    // words dictated on a later line, then the caret moved back after the
    // first copy. Only the exact spot the dictation ended counts.
    func testOnlyTheSpotTheLastDictationEndedCounts() {
        let field = AXUIElementCreateApplication(getpid())
        // "While I was out. Keep this.\n" is 28 long; dictated at its end.
        InsertionMemory.noteKeyDown(field: field, caret: 28)
        InsertionMemory.remember("While I was out.", appId: "com.apple.TextEdit", field: field)
        XCTAssertNotNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: field, caret: 44))
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: field, caret: 16), "the earlier copy")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: field, caret: nil), "caret unsure")
        // Carried on: the full stop went, the comma and the rest came in.
        InsertionMemory.noteKeyDown(field: field, caret: 44)
        InsertionMemory.remember(", I saw a cow.", appId: "com.apple.TextEdit", field: field, deleteBefore: 1)
        XCTAssertEqual(InsertionMemory.last?.end, 57)
        // No caret noted for the field: never carried on.
        InsertionMemory.noteKeyDown(field: field, caret: nil)
        InsertionMemory.remember("Next.", appId: "com.apple.TextEdit", field: field)
        XCTAssertNil(InsertionMemory.last?.end)
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: field, caret: 5))
    }

    func testForgetsWhenItCantTellWhereTheTextWent() {
        InsertionMemory.remember("While I was out.", appId: "com.apple.TextEdit", field: AXUIElementCreateApplication(getpid()))
        InsertionMemory.remember("Next.", appId: "com.apple.TextEdit", field: nil)
        XCTAssertNil(InsertionMemory.last)
    }

    func testTheCoreDescribesTheCursorWithoutTheText() {
        XCTAssertEqual(describeCursor(textBefore: "my secret plan.", textAfter: "and more"), "before: ends \".\", after: starts lower")
    }
}
