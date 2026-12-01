// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The live transcript follows new lines only while you're at the bottom.
/// Scroll up and it stays put; come back down, or jump, and it follows again.
final class TranscriptFollowTests: XCTestCase {
    /// A look at the scroll view: how far it's scrolled, how far the end of
    /// the transcript is below the visible bottom, and the view's height.
    func look(_ follow: inout TranscriptFollow, at offset: CGFloat, below: CGFloat, viewport: CGFloat = 600) {
        follow.observe(offset: offset, distanceFromBottom: below, viewportHeight: viewport)
    }

    func testFollowsFromTheStart() {
        XCTAssertTrue(TranscriptFollow().following)
    }

    func testANewLineBelowTheBottomKeepsFollowing() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        // A tall line lands: the end is now well below, until the view scrolls to it.
        look(&follow, at: 400, below: 180)
        XCTAssertTrue(follow.following)
        XCTAssertTrue(follow.shouldScrollToLatest)
    }

    func testScrollingUpStopsFollowing() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        look(&follow, at: 280, below: 120)
        XCTAssertFalse(follow.following)
        XCTAssertFalse(follow.shouldScrollToLatest)
        // New lines keep coming; it stays where you are.
        look(&follow, at: 280, below: 300)
        XCTAssertFalse(follow.following)
    }

    func testScrollingUpWhileTheStackRemeasuresStillStopsFollowing() {
        // A lazy stack's height changes as rows come into view; only the position matters.
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        look(&follow, at: 340, below: 90)
        look(&follow, at: 260, below: 150)
        XCTAssertFalse(follow.following)
    }

    func testALineOrTwoFromTheBottomStillCounts() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        look(&follow, at: 370, below: 30)
        XCTAssertTrue(follow.following)
    }

    func testScrollingBackToTheBottomFollowsAgain() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        look(&follow, at: 0, below: 400)
        XCTAssertFalse(follow.following)
        // Partway down is not the bottom.
        look(&follow, at: 200, below: 200)
        XCTAssertFalse(follow.following)
        look(&follow, at: 390, below: 10)
        XCTAssertTrue(follow.following)
    }

    func testTheScrollToTheLatestLineDoesNotCountAsScrollingAway() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        look(&follow, at: 400, below: 180)
        // The animated scroll down passes through these on its way.
        look(&follow, at: 460, below: 120)
        look(&follow, at: 520, below: 60)
        look(&follow, at: 580, below: 0)
        XCTAssertTrue(follow.following)
    }

    func testJumpingToTheLatestFollowsAgain() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        look(&follow, at: 0, below: 400)
        XCTAssertFalse(follow.following)
        follow.jumpToLatest()
        XCTAssertTrue(follow.following)
        // The jump's own scroll, from where you were, still follows.
        look(&follow, at: 50, below: 350)
        look(&follow, at: 400, below: 0)
        XCTAssertTrue(follow.following)
    }

    func testResizingTheViewDoesNotStopFollowing() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0, viewport: 600)
        look(&follow, at: 300, below: 300, viewport: 400)
        XCTAssertTrue(follow.following)
    }

    func testAShortTranscriptIsAlwaysAtTheBottom() {
        // Shorter than the view: the end is above the visible bottom.
        var follow = TranscriptFollow()
        look(&follow, at: 0, below: -300)
        XCTAssertTrue(follow.following)
    }

    func testShowJumpButtonOnlyWhenAwayFromTheBottom() {
        var follow = TranscriptFollow()
        look(&follow, at: 400, below: 0)
        XCTAssertFalse(follow.showsJumpButton)
        look(&follow, at: 100, below: 300)
        XCTAssertTrue(follow.showsJumpButton)
    }
}
