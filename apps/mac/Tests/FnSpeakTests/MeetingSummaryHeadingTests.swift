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

    func testABoldLineThatOnlySaysTheTitleGoesToo() {
        XCTAssertEqual(MeetingMarkdown.blocks("**Summary**\n- One", underTitle: "Summary"), [.bullet("One", 0)])
        XCTAssertEqual(MeetingMarkdown.blocks("__Summary:__\n\n- One", underTitle: "Summary"), [.bullet("One", 0)])
        // Bold text that says more, or a plain paragraph, stays.
        XCTAssertEqual(MeetingMarkdown.blocks("**Summary of the call**\n- One", underTitle: "Summary"),
                       [.paragraph("**Summary of the call**"), .bullet("One", 0)])
        XCTAssertEqual(MeetingMarkdown.blocks("Summary\n- One", underTitle: "Summary"), [.paragraph("Summary"), .bullet("One", 0)])
        XCTAssertEqual(MeetingMarkdown.blocks("**Summary** and more **text**\n- One", underTitle: "Summary").first,
                       .paragraph("**Summary** and more **text**"))
    }

    func testWithoutATitleNothingIsDropped() {
        XCTAssertEqual(MeetingMarkdown.blocks(summary).first, .heading("Summary", 2))
    }
}
