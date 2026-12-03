// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class SnippetRulesTests: XCTestCase {
    private func snippet(_ trigger: String, _ text: String, team: Bool = false) -> Snippet {
        Snippet(id: trigger, trigger: trigger, text: text, team: team, teamId: team ? "t1" : nil,
                teamName: team ? "Acme" : nil, canEdit: !team, shadowed: false)
    }

    func testAddNeedsATriggerAndText() {
        XCTAssertTrue(SnippetRules.canAdd(trigger: "my calendar link", text: "https://cal.example.com", problem: nil, saving: false))
        XCTAssertFalse(SnippetRules.canAdd(trigger: "  ", text: "https://cal.example.com", problem: nil, saving: false))
        XCTAssertFalse(SnippetRules.canAdd(trigger: "my calendar link", text: " \n ", problem: nil, saving: false))
    }

    func testAddWaitsForATriggerProblemOrASave() {
        XCTAssertFalse(SnippetRules.canAdd(trigger: "hello", text: "Hi there", problem: "Use two or more words", saving: false))
        XCTAssertFalse(SnippetRules.canAdd(trigger: "my calendar link", text: "x", problem: nil, saving: true))
    }

    func testMultiLineTextCounts() {
        XCTAssertTrue(SnippetRules.canAdd(trigger: "my sign off", text: "\nBest,\nSam", problem: nil, saving: false))
        XCTAssertEqual(SnippetRules.firstLine("\n\nBest,\nSam"), "Best,")
        XCTAssertEqual(SnippetRules.firstLine(""), "")
    }

    func testYoursAndTheTeamsApartInTriggerOrder() {
        let all = [snippet("zoom link", "https://zoom.example.com"), snippet("address please", "1 Main St"),
                   snippet("team wiki", "https://wiki.example.com", team: true)]
        let lists = SnippetRules.visible(all, query: "")
        XCTAssertEqual(lists.personal.map(\.trigger), ["address please", "zoom link"])
        XCTAssertEqual(lists.team.map(\.trigger), ["team wiki"])
    }

    func testSearchLooksAtTriggerAndText() {
        let all = [snippet("zoom link", "https://zoom.example.com"), snippet("address please", "1 Main St")]
        XCTAssertEqual(SnippetRules.visible(all, query: "ZOOM").personal.map(\.trigger), ["zoom link"])
        XCTAssertEqual(SnippetRules.visible(all, query: "main st").personal.map(\.trigger), ["address please"])
        XCTAssertTrue(SnippetRules.visible(all, query: "nothing like it").personal.isEmpty)
        XCTAssertEqual(SnippetRules.visible(all, query: "  ").personal.count, 2)
    }

    func testANewDraftStartsFromTheAddRow() {
        let draft = SnippetDraft(trigger: "my sign off", text: "Best,")
        XCTAssertNil(draft.snippet)
        XCTAssertEqual(draft.trigger, "my sign off")
        XCTAssertEqual(draft.text, "Best,")
    }
}
