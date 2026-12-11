// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Pastes close together never put FnSpeak's own text back on the clipboard.
final class RestoreChainTests: XCTestCase {
    func testASecondPasteBeforeTheFirstIsPutBackRestoresTheUsersClipboard() {
        var chain = RestoreChain<String>()
        // A (a password) pastes over the user's clipboard at 1, leaving 2.
        let savedA = chain.willPaste(changeCount: 1) { "user's" }
        chain.didPaste(saved: savedA, changeCount: 2)
        // B pastes before A put anything back: it must not snapshot A's text.
        let savedB = chain.willPaste(changeCount: 2) { "the password" }
        XCTAssertEqual(savedB, "user's")
        chain.didPaste(saved: savedB, changeCount: 3)
        // A's restore comes due: B is to do it.
        XCTAssertNil(chain.restore(for: 2, now: 3))
        XCTAssertEqual(chain.restore(for: 3, now: 3), "user's")
    }

    func testSomethingCopiedMeanwhileIsLeftAlone() {
        var chain = RestoreChain<String>()
        chain.didPaste(saved: chain.willPaste(changeCount: 1) { "user's" }, changeCount: 2)
        XCTAssertNil(chain.restore(for: 2, now: 3))
        // And a paste after that snapshots the new copy.
        XCTAssertEqual(chain.willPaste(changeCount: 3) { "copied later" }, "copied later")
    }

    func testAPasteAfterTheRestoreSnapshotsAfresh() {
        var chain = RestoreChain<String>()
        chain.didPaste(saved: chain.willPaste(changeCount: 1) { "user's" }, changeCount: 2)
        XCTAssertEqual(chain.restore(for: 2, now: 2), "user's")
        XCTAssertEqual(chain.willPaste(changeCount: 3) { "fresh" }, "fresh")
    }

    func testACardWaitsWhileAPasteIsStillToBePutBack() {
        var chain = RestoreChain<String>()
        XCTAssertTrue(chain.isIdle)
        chain.didPaste(saved: chain.willPaste(changeCount: 1) { "user's" }, changeCount: 2)
        XCTAssertFalse(chain.isIdle)
        _ = chain.restore(for: 2, now: 2)
        XCTAssertTrue(chain.isIdle)
    }

    func testQuittingPutsTheUsersClipboardBackAtOnce() {
        var chain = RestoreChain<String>()
        chain.didPaste(saved: chain.willPaste(changeCount: 1) { "user's" }, changeCount: 2)
        XCTAssertEqual(chain.restoreNow(now: 2), "user's")
        // The delayed restore then finds nothing to do.
        XCTAssertNil(chain.restore(for: 2, now: 2))
        XCTAssertNil(chain.restoreNow(now: 2))
    }

    func testQuittingLeavesSomethingCopiedSinceAlone() {
        var chain = RestoreChain<String>()
        chain.didPaste(saved: chain.willPaste(changeCount: 1) { "user's" }, changeCount: 2)
        XCTAssertNil(chain.restoreNow(now: 3))
    }
}
