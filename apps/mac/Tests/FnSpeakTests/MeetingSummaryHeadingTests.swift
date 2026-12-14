// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// A summary opens with "## Summary", and the page already labels its box
/// "Summary": the word showed twice, one above the other.
final class MeetingSummaryHeadingTests: XCTestCase {
    private let summary = """
    ## Summary
    - The fence needs new posts.

    ## Decisions
    - Paint stays white.
    """

    func testTheOpeningHeadingGoesUnderALabelThatSaysTheSame() {
        XCTAssertEqual(MeetingMarkdown.blocks(summary, underTitle: "Summary"), [
            .bullet("The fence needs new posts.", 0),
            .heading("Decisions", 2),
            .bullet("Paint stays white.", 0),
        ])
    }

    func testCaseAndPunctuationDontMatter() {
        XCTAssertEqual(MeetingMarkdown.blocks("# summary:\n- One", underTitle: "Summary"), [.bullet("One", 0)])
    }

    func testOtherHeadingsStay() {
        XCTAssertEqual(MeetingMarkdown.blocks("## Overview\n- One", underTitle: "Summary"), [.heading("Overview", 2), .bullet("One", 0)])
        // A later "Summary" heading isn't the opening one.
        XCTAssertEqual(MeetingMarkdown.blocks("Intro\n## Summary\n- One", underTitle: "Summary"),
                       [.paragraph("Intro"), .heading("Summary", 2), .bullet("One", 0)])
    }

    func testWithoutATitleNothingIsDropped() {
        XCTAssertEqual(MeetingMarkdown.blocks(summary).first, .heading("Summary", 2))
    }
}
