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
        // Caret at the end of the second line, read as 26 instead of 27.
        let end = ContextReader.lineUp("First line.2. Second line.", with: text)
        XCTAssertEqual(end, 27)
        let (before, after) = ContextReader.around(text, selection: NSRange(location: end!, length: 0))
        XCTAssertTrue(before.hasSuffix("Second line."))
        XCTAssertTrue(after.hasPrefix("\n3."))
        // At the start of a line the box's own text keeps the break.
        XCTAssertEqual(ContextReader.lineUp("First line.2. Second line.\n3. ", with: text), 31)
        // Plain fields already agree.
        XCTAssertEqual(ContextReader.lineUp("First line.\n2.", with: text), 14)
        XCTAssertEqual(ContextReader.lineUp("", with: text), 0)
        // Anything but a missing break means the texts differ: no guess.
        XCTAssertNil(ContextReader.lineUp("First lime.", with: text))
        XCTAssertNil(ContextReader.lineUp("First line.\n2. Second line.\n3. Third and more", with: text))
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
        InsertionMemory.remember("While I was out.", appId: "com.apple.TextEdit", field: field, at: typed)
        let soon = typed.addingTimeInterval(5)
        let last = InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: AXUIElementCreateApplication(getpid()), now: soon)
        XCTAssertEqual(last?.text, "While I was out.")
        XCTAssertEqual(last?.ageMs, 5_000)
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.Notes", field: field, now: soon), "another app")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: other, now: soon), "another field")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: nil, now: soon), "no field to compare")
        XCTAssertNil(InsertionMemory.lastInsert(appId: "com.apple.TextEdit", field: field, now: typed.addingTimeInterval(61)), "too long ago")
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
