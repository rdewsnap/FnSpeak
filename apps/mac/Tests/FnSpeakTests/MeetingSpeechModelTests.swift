// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Meetings are only transcribed on this Mac, so a Mac without its speech
/// model isn't ready to record one, and prompts shouldn't offer it.
final class MeetingSpeechModelTests: XCTestCase {
    func testNotReadyWithoutTheSpeechModel() {
        XCTAssertFalse(MeetingController.ready(loaded: true, micAllowed: true, hasLocalSpeech: false))
        XCTAssertTrue(MeetingController.ready(loaded: true, micAllowed: true, hasLocalSpeech: true))
        XCTAssertFalse(MeetingController.ready(loaded: false, micAllowed: true, hasLocalSpeech: true))
        XCTAssertFalse(MeetingController.ready(loaded: true, micAllowed: false, hasLocalSpeech: true))
    }

    func testTheMeetingReasonLeadsToTheModelsWithTheSpeakerModel() {
        XCTAssertEqual(OfflineModels.message(for: OfflineModels.meetingCode), "Meetings need the models on this Mac.")
        XCTAssertEqual(OfflineModels.toInstall(after: OfflineModels.meetingCode, isPresent: { _ in false }), [.whisper, .cleanup, .speakers])
    }
}
