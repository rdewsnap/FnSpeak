// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Notes search lists each meeting once, at its best match, so a meeting
/// that says the word twenty times doesn't fill the list with its title.
final class NotesSearchHitsTests: XCTestCase {
    private func hit(_ kind: SearchHitKind, note: Int64? = nil, meeting: Int64? = nil, _ snippet: String) -> SearchHit {
        SearchHit(kind: kind, noteId: note, meetingId: meeting, segmentId: kind == .segment ? 1 : nil,
                  title: "t", snippet: snippet, at: 0, startedMs: nil)
    }

    func testOneRowPerMeetingKeepingTheBestMatchAndEveryNote() {
        let hits = [
            hit(.segment, meeting: 1, "a"),
            hit(.note, note: 7, meeting: 1, "note in meeting 1"),
            hit(.meeting, meeting: 2, "b"),
            hit(.segment, meeting: 1, "c"),
            hit(.segment, meeting: 2, "d"),
            hit(.note, note: 8, "e"),
        ]
        let kept = NotesWindowModel.oneRowPerMeeting(hits).map(\.snippet)
        XCTAssertEqual(kept, ["a", "note in meeting 1", "b", "e"])
    }
}

/// A hit whose only match was its title shows its date under the title,
/// not the title again.
final class NotesSearchSubtitleTests: XCTestCase {
    private func hit(_ kind: SearchHitKind, _ snippet: String) -> SearchHit {
        SearchHit(kind: kind, noteId: kind == .note ? 1 : nil, meetingId: kind == .note ? nil : 2, segmentId: nil,
                  title: "Pricing review", snippet: snippet, at: 1_765_000_000, startedMs: nil)
    }

    func testASnippetIsShownAsIs() {
        XCTAssertEqual(hit(.meeting, "We **priced** it").subtitle, "We **priced** it")
    }

    func testNoSnippetShowsTheDate() {
        let date = Date(timeIntervalSince1970: 1_765_000_000)
        XCTAssertEqual(hit(.meeting, "").subtitle, date.formatted(date: .abbreviated, time: .shortened))
        XCTAssertEqual(hit(.note, " ").subtitle, "Edited " + date.formatted(date: .abbreviated, time: .omitted))
        XCTAssertNotEqual(hit(.meeting, "").subtitle, "Pricing review")
    }
}

/// A new search puts away an open item that isn't among its results.
final class NotesSearchSelectionTests: XCTestCase {
    private func hit(_ kind: SearchHitKind, note: Int64? = nil, meeting: Int64? = nil) -> SearchHit {
        SearchHit(kind: kind, noteId: note, meetingId: meeting, segmentId: kind == .segment ? 1 : nil,
                  title: "t", snippet: "s", at: 0, startedMs: nil)
    }

    func testAnOpenItemStaysOnlyWhenItMatched() {
        let hits = [hit(.note, note: 7, meeting: 3), hit(.segment, meeting: 4)]
        typealias S = NotesWindowModel.Selection
        XCTAssertEqual(NotesWindowModel.selection(S.note(7), keptIn: hits), .note(7))
        XCTAssertEqual(NotesWindowModel.selection(S.meeting(4), keptIn: hits), .meeting(4))
        XCTAssertNil(NotesWindowModel.selection(S.note(8), keptIn: hits))
        // A note taken in meeting 3 doesn't make meeting 3 a result.
        XCTAssertNil(NotesWindowModel.selection(S.meeting(3), keptIn: hits))
        XCTAssertNil(NotesWindowModel.selection(S.note(7), keptIn: []))
        XCTAssertNil(NotesWindowModel.selection(nil, keptIn: hits))
    }
}
