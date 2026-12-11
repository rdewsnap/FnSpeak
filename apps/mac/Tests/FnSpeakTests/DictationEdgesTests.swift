// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import AVFoundation
import XCTest
@testable import FnSpeak

/// The first and last words of a dictation: audio from before the live
/// session exists, and audio still on its way when the key comes up.
final class DictationEdgesTests: XCTestCase {
    private final class FakeLender: MicLender {
        var handler: ((AVAudioPCMBuffer) -> Void)?
        func lend(_ handler: @escaping (AVAudioPCMBuffer) -> Void) { self.handler = handler }
        func endLoan() { handler = nil }
    }

    private let lender = FakeLender()
    private let recorder = AudioRecorder()
    private var logLevel = ""
    private var next = 0

    override func setUp() {
        super.setUp()
        logLevel = Preferences.shared.logLevel
        Preferences.shared.logLevel = "error"
        AudioRecorder.lender = lender
    }

    override func tearDown() {
        recorder.stop()
        AudioRecorder.lender = nil
        Preferences.shared.logLevel = logLevel
        super.tearDown()
    }

    /// 100 ms at 16 kHz of a ramp that never repeats, so a lost, doubled or
    /// misplaced sample shows.
    private func buffer() -> AVAudioPCMBuffer {
        let buf = AVAudioPCMBuffer(pcmFormat: MeetingAudio.format, frameCapacity: 1_600)!
        buf.frameLength = 1_600
        for i in 0..<1_600 { buf.floatChannelData![0][i] = Float(next + i) / 1_000_000 }
        next += 1_600
        return buf
    }

    private func speak(_ buffers: Int) {
        for _ in 0..<buffers { lender.handler?(buffer()) }
    }

    // MARK: - First words

    func testASinkAttachedLateHearsEverythingOnceInOrder() throws {
        var chunks: [[Float]] = []
        try recorder.start()
        speak(7)
        recorder.feed { chunks.append($0) }
        XCTAssertEqual(chunks.count, 1, "what was said meanwhile comes at once")
        speak(6)
        let audio = recorder.stop()
        XCTAssertEqual(audio.count, 13 * 1_600)
        XCTAssertGreaterThan(chunks.count, 2)
        XCTAssertEqual(chunks.flatMap { $0 }, audio)
        XCTAssertTrue(zip(audio, audio.dropFirst()).allSatisfy { $0 < $1 }, "in the order it was said")
    }

    func testASinkAttachedBeforeAnyAudioMissesNothing() throws {
        var heard: [Float] = []
        try recorder.start()
        recorder.feed { heard += $0 }
        XCTAssertTrue(heard.isEmpty)
        speak(5)
        XCTAssertEqual(recorder.stop(), heard)
        XCTAssertEqual(heard.count, 5 * 1_600)
    }

    func testASinkAttachedWhileAudioArrivesOnAnotherThread() throws {
        var heard: [Float] = []
        try recorder.start()
        let buffers = (0..<200).map { _ in buffer() }
        let handler = try XCTUnwrap(lender.handler)
        let done = expectation(description: "spoken")
        DispatchQueue.global().async {
            for b in buffers { handler(b) }
            done.fulfill()
        }
        usleep(2_000)
        recorder.feed { heard += $0 }
        wait(for: [done], timeout: 10)
        let audio = recorder.stop()
        XCTAssertEqual(audio.count, 200 * 1_600)
        XCTAssertEqual(heard, audio)
    }

    func testWithNoSinkTheRecordingIsStillWhole() throws {
        try recorder.start()
        speak(4)
        XCTAssertEqual(recorder.stop().count, 4 * 1_600)
    }

    func testASinkAttachedAfterTheEndHearsNothing() throws {
        try recorder.start()
        speak(4)
        recorder.stop()
        recorder.feed { _ in XCTFail("the recording is over") }
        try recorder.start()
        speak(4)
        XCTAssertEqual(recorder.stop().count, 4 * 1_600, "nor does it hear the next one")
    }

    /// A session started again on the same recording hears it from the top.
    func testASecondSinkTakesOverFromTheStart() throws {
        var first: [Float] = [], second: [Float] = []
        try recorder.start()
        recorder.feed { first += $0 }
        speak(4)
        recorder.feed { second += $0 }
        let before = first.count
        speak(4)
        XCTAssertEqual(recorder.stop(), second)
        XCTAssertEqual(first.count, before)
    }

    // MARK: - Last words

    private func timed(_ work: () -> [Float]) -> (audio: [Float], seconds: TimeInterval) {
        let from = Date()
        let audio = work()
        return (audio, Date().timeIntervalSince(from))
    }

    func testTheBufferInFlightAtReleaseIsKept() throws {
        var heard: [Float] = []
        try recorder.start()
        recorder.feed { heard += $0 }
        speak(3)
        let last = buffer(), handler = try XCTUnwrap(lender.handler)
        DispatchQueue.global(qos: .userInteractive).asyncAfter(deadline: .now() + 0.03) { handler(last) }
        let (audio, seconds) = timed { recorder.stop(keepingTail: true) }
        XCTAssertEqual(audio.count, 4 * 1_600)
        XCTAssertEqual(heard, audio, "the live session gets it too")
        XCTAssertGreaterThan(seconds, 0.02)
    }

    func testTheWaitIsShortWhenNothingComes() throws {
        try recorder.start()
        speak(3)
        let (audio, seconds) = timed { recorder.stop(keepingTail: true) }
        XCTAssertEqual(audio.count, 3 * 1_600)
        XCTAssertGreaterThanOrEqual(seconds, AudioRecorder.tailWait * 0.9)
        XCTAssertLessThan(seconds, AudioRecorder.tailWait + 0.2)
    }

    func testNoWaitWhenThereIsNothingToWaitFor() throws {
        try recorder.start()
        XCTAssertLessThan(timed { recorder.stop(keepingTail: true) }.seconds, 0.08, "the microphone never came up")
        try recorder.start()
        speak(3)
        XCTAssertLessThan(timed { recorder.stop() }.seconds, 0.08, "cancelled")
        try recorder.start()
        speak(3)
        AudioRecorder.lender = nil
        XCTAssertLessThan(timed { recorder.stop(keepingTail: true) }.seconds, 0.08, "the meeting ended")
    }

    func testAudioAfterTheWaitIsDropped() throws {
        try recorder.start()
        speak(3)
        let handler = try XCTUnwrap(lender.handler)
        recorder.stop(keepingTail: true)
        handler(buffer())
        try recorder.start()
        speak(1)
        XCTAssertEqual(recorder.stop().count, 1_600)
    }

    func testOnlyABufferThatReachesTheReleaseEndsTheWait() {
        XCTAssertFalse(AudioRecorder.reachesRelease(bufferEnd: 9.99, released: 10))
        XCTAssertTrue(AudioRecorder.reachesRelease(bufferEnd: 10, released: 10))
        XCTAssertTrue(AudioRecorder.reachesRelease(bufferEnd: 10.05, released: 10))
        XCTAssertTrue(AudioRecorder.reachesRelease(bufferEnd: nil, released: 10), "a meeting's buffers have no time")
    }

    // MARK: - After sleep

    func testWakingTwiceWarmsUpOnce() {
        let center = NotificationCenter()
        var warmed = 0
        let wake = WakeWarmUp(center: center, after: 0.05) { warmed += 1 }
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        XCTAssertEqual(warmed, 0, "not in the middle of waking")
        let settled = expectation(description: "settled")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { settled.fulfill() }
        wait(for: [settled], timeout: 2)
        XCTAssertEqual(warmed, 1)
        withExtendedLifetime(wake) {}
    }
}
