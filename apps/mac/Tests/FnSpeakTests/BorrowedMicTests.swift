// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import XCTest
@testable import FnSpeak

/// During a meeting, dictation reads the meeting's microphone instead of
/// opening its own. What the meeting hands over has to come out of the
/// recorder as the dictation's audio.
final class BorrowedMicTests: XCTestCase {
    private final class FakeLender: MicLender {
        var handler: ((AVAudioPCMBuffer, TimeInterval?) -> Void)?
        func lend(_ handler: @escaping (AVAudioPCMBuffer, TimeInterval?) -> Void) { self.handler = handler }
        func endLoan() { handler = nil }
    }

    private func buffer(frames: Int, value: Float) -> AVAudioPCMBuffer {
        let buf = AVAudioPCMBuffer(pcmFormat: MeetingAudio.format, frameCapacity: AVAudioFrameCount(frames))!
        buf.frameLength = AVAudioFrameCount(frames)
        for i in 0..<frames { buf.floatChannelData![0][i] = value * (i % 2 == 0 ? 1 : -1) }
        return buf
    }

    private var logLevel = ""

    // The recorder logs mid-meeting dictations at info, and the log is the
    // user's real one: keep fake recordings out of it.
    override func setUp() {
        super.setUp()
        logLevel = Preferences.shared.logLevel
        Preferences.shared.logLevel = "error"
    }

    override func tearDown() {
        AudioRecorder.lender = nil
        Preferences.shared.logLevel = logLevel
        super.tearDown()
    }

    func testBorrowedAudioBecomesTheDictation() throws {
        let lender = FakeLender()
        AudioRecorder.lender = lender
        let recorder = AudioRecorder()
        try recorder.start()
        XCTAssertNotNil(lender.handler, "recorder should borrow the meeting's mic")
        // One second of meeting mic in 100 ms buffers.
        for _ in 0..<10 { lender.handler?(buffer(frames: 1_600, value: 0.1), nil) }
        let audio = recorder.stop()
        XCTAssertNil(lender.handler, "loan should end with the recording")
        XCTAssertGreaterThan(audio.count, 14_000, "about a second of 16 kHz audio")
    }

    /// What the meeting gets while you dictate: silence of the same length,
    /// as plain samples, so there's no buffer to fail to make.
    func testMeetingHearsSilenceOfTheSameLength() {
        let loud = buffer(frames: 1_600, value: 0.3)
        let quiet = MeetingAudio.meetingSamples(from: loud, lentToDictation: true)
        XCTAssertEqual(quiet.count, 1_600)
        XCTAssertTrue(quiet.allSatisfy { $0 == 0 })
        XCTAssertEqual(loud.floatChannelData![0][0], 0.3, "the dictation keeps the real audio")
    }

    func testMeetingHearsTheMicWhenNotDictating() {
        let loud = buffer(frames: 1_600, value: 0.3)
        let heard = MeetingAudio.meetingSamples(from: loud, lentToDictation: false)
        XCTAssertEqual(heard.count, 1_600)
        XCTAssertEqual(heard[0], 0.3)
        XCTAssertEqual(heard[1], -0.3)
    }
}
