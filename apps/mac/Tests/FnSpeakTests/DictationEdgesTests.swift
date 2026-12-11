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
        var handler: ((AVAudioPCMBuffer, TimeInterval?) -> Void)?
        func lend(_ handler: @escaping (AVAudioPCMBuffer, TimeInterval?) -> Void) { self.handler = handler }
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

    /// The clock key events and audio buffers carry.
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    private func speak(_ buffers: Int) {
        for _ in 0..<buffers { lender.handler?(buffer(), nil) }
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
            for b in buffers { handler(b, nil) }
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
        DispatchQueue.global(qos: .userInteractive).asyncAfter(deadline: .now() + 0.03) { handler(last, nil) }
        let (audio, seconds) = timed { recorder.stop(releasedAt: now) }
        XCTAssertEqual(audio.count, 4 * 1_600)
        XCTAssertEqual(heard, audio, "the live session gets it too")
        XCTAssertGreaterThan(seconds, 0.02)
    }

    func testTheWaitIsShortWhenNothingComes() throws {
        try recorder.start()
        speak(3)
        let (audio, seconds) = timed { recorder.stop(releasedAt: now) }
        XCTAssertEqual(audio.count, 3 * 1_600)
        XCTAssertGreaterThanOrEqual(seconds, AudioRecorder.tailWait * 0.9)
        XCTAssertLessThan(seconds, AudioRecorder.tailWait + 0.2)
    }

    func testNoWaitWhenThereIsNothingToWaitFor() throws {
        try recorder.start()
        XCTAssertLessThan(timed { recorder.stop(releasedAt: now) }.seconds, 0.08, "the microphone never came up")
        try recorder.start()
        speak(3)
        XCTAssertLessThan(timed { recorder.stop() }.seconds, 0.08, "cancelled")
        try recorder.start()
        speak(3)
        AudioRecorder.lender = nil
        XCTAssertLessThan(timed { recorder.stop(releasedAt: now) }.seconds, 0.08, "the meeting ended")
    }

    func testAudioAfterTheWaitIsDropped() throws {
        try recorder.start()
        speak(3)
        let handler = try XCTUnwrap(lender.handler)
        recorder.stop(releasedAt: now)
        handler(buffer(), nil)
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

    /// The meeting's buffers say when they were recorded, so one wholly from
    /// before the release doesn't stand in for the one that covers it.
    func testABufferFromBeforeTheReleaseDoesNotEndTheWait() throws {
        try recorder.start()
        speak(3)
        let early = buffer(), covering = buffer(), handler = try XCTUnwrap(lender.handler)
        let released = now
        let queue = DispatchQueue(label: "mic", qos: .userInteractive)
        queue.asyncAfter(deadline: .now() + 0.02) { handler(early, released - 0.05) }
        queue.asyncAfter(deadline: .now() + 0.06) { handler(covering, released + 0.05) }
        XCTAssertEqual(recorder.stop(releasedAt: released).count, 4 * 1_600 + 800, "up to the release and no further")
    }

    func testNoWaitOnceTheReleaseIsAlreadyCovered() throws {
        try recorder.start()
        let released = now
        lender.handler?(buffer(), released + 0.05)
        let (audio, seconds) = timed { recorder.stop(releasedAt: released) }
        XCTAssertEqual(audio.count, 800)
        XCTAssertLessThan(seconds, 0.08)
    }

    // MARK: - Nothing from after the key came up

    /// The main thread was busy when the key came up and the microphone went
    /// on recording.
    func testAudioRecordedAfterTheReleaseIsCutOff() throws {
        try recorder.start()
        let t = now
        for i in 1...5 { lender.handler?(buffer(), t - 1 + Double(i) * 0.1) }
        let audio = recorder.stop(releasedAt: t - 0.75)
        XCTAssertEqual(audio.count, 4_000, accuracy: 1)
        XCTAssertEqual(audio.last ?? 0, Float(audio.count - 1) / 1_000_000, "the start is kept, the end dropped")
    }

    func testAReleaseFromBeforeTheMicrophoneOpenedLeavesNothing() throws {
        let released = now - 0.5
        try recorder.start()
        lender.handler?(buffer(), now)
        XCTAssertTrue(recorder.stop(releasedAt: released).isEmpty)
    }

    /// Esc, auto-stop and the Mac sleeping carry no time: no wait, no cut.
    func testAStopWithNoReleaseNeitherWaitsNorCuts() throws {
        try recorder.start()
        lender.handler?(buffer(), now + 5)
        let (audio, seconds) = timed { recorder.stop() }
        XCTAssertEqual(audio.count, 1_600)
        XCTAssertLessThan(seconds, 0.08)
    }

    /// A clock that makes no sense is ignored rather than losing the words.
    func testAReleaseTimeThatCannotBeRightIsIgnored() throws {
        for wrong in [1, now + 1_000] {
            try recorder.start()
            lender.handler?(buffer(), now)
            XCTAssertEqual(recorder.stop(releasedAt: wrong).count, 1_600)
        }
    }

    func testTheLiveSessionHearsNothingFromAfterTheRelease() throws {
        var heard: [Float] = []
        try recorder.start()
        recorder.feed { heard += $0 }
        let t = now
        for i in 1...3 { lender.handler?(buffer(), t - 1 + Double(i) * 0.1) }
        recorder.hold(from: t - 0.65)
        for i in 4...9 { lender.handler?(buffer(), t - 1 + Double(i) * 0.1) }
        XCTAssertLessThanOrEqual(heard.count, 5_600)
        let audio = recorder.stop(releasedAt: t - 0.65)
        XCTAssertEqual(audio.count, 5_600, accuracy: 1)
        XCTAssertEqual(heard, audio)
        XCTAssertFalse(recorder.heardPastRelease)
    }

    /// The key came up while the live session was still being made.
    func testTheBacklogHandedOverStopsAtTheRelease() throws {
        var heard: [Float] = []
        try recorder.start()
        let t = now
        for i in 1...9 { lender.handler?(buffer(), t - 1 + Double(i) * 0.1) }
        XCTAssertFalse(recorder.isHeld)
        recorder.hold(from: t - 0.6)
        XCTAssertTrue(recorder.isHeld, "so nothing live is attached at all")
        recorder.feed { heard += $0 }
        XCTAssertEqual(heard.count, 6_400, accuracy: 1)
        recorder.stop()
        XCTAssertEqual(heard.count, 6_400, accuracy: 1, "nor on the way out")
    }

    /// The release turned out not to end the recording: nothing is lost.
    func testAHoldLetGoSendsWhatItKept() throws {
        var heard: [Float] = []
        try recorder.start()
        recorder.feed { heard += $0 }
        let t = now
        recorder.hold(from: t - 0.9)
        for i in 1...9 { lender.handler?(buffer(), t - 1 + Double(i) * 0.1) }
        recorder.hold(from: nil)
        let audio = recorder.stop()
        XCTAssertEqual(audio.count, 9 * 1_600)
        XCTAssertEqual(heard, audio)
    }

    /// No event tap to see the release coming: the live session was given
    /// words from after it, so its text can't be used.
    func testALiveSessionThatHeardTooMuchSaysSo() throws {
        try recorder.start()
        recorder.feed { _ in }
        let t = now
        for i in 1...9 { lender.handler?(buffer(), t - 1 + Double(i) * 0.1) }
        recorder.stop(releasedAt: t - 0.7)
        XCTAssertTrue(recorder.heardPastRelease)
        try recorder.start()
        recorder.stop()
        XCTAssertFalse(recorder.heardPastRelease)
    }

    // MARK: - After sleep

    func testWakingTwiceWarmsUpOnce() {
        let center = NotificationCenter()
        var warmed = 0
        let wake = WakeWarmUp(center: center, after: 0.05) { _ in warmed += 1 }
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        XCTAssertEqual(warmed, 0, "not in the middle of waking")
        let settled = expectation(description: "settled")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { settled.fulfill() }
        wait(for: [settled], timeout: 2)
        XCTAssertEqual(warmed, 1)
        withExtendedLifetime(wake) {}
    }

    func testADictationBeforeTheWarmUpCallsItOff() {
        let center = NotificationCenter()
        let wake = WakeWarmUp(center: center, after: 0.05) { _ in XCTFail("a dictation has begun since the wake") }
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        wake.dictationBegan()
        let settled = expectation(description: "settled")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { settled.fulfill() }
        wait(for: [settled], timeout: 2)
    }

    func testADictationDuringTheWarmUpAbandonsIt() {
        let center = NotificationCenter()
        let warming = expectation(description: "warming")
        var wanted: (() -> Bool)?
        let wake = WakeWarmUp(center: center, after: 0.01) { wanted = $0; warming.fulfill() }
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        wait(for: [warming], timeout: 2)
        XCTAssertEqual(wanted?(), true)
        wake.dictationBegan()
        XCTAssertEqual(wanted?(), false)
    }

    func testTheKeychainIsReadOffTheMainThread() {
        let used = expectation(description: "used")
        EngineController.readToken({ XCTAssertFalse(Thread.isMainThread); return "t" }, wanted: { true }) {
            XCTAssertTrue(Thread.isMainThread)
            XCTAssertEqual($0, "t")
            used.fulfill()
        }
        wait(for: [used], timeout: 2)
    }

    func testATokenReadForAnAbandonedWarmUpIsNotUsed() {
        let read = expectation(description: "read")
        var wanted = true
        EngineController.readToken({ DispatchQueue.main.sync { wanted = false }; read.fulfill(); return "t" }, wanted: { wanted }) { _ in
            XCTFail("a dictation began meanwhile")
        }
        wait(for: [read], timeout: 2)
        RunLoop.main.run(until: Date() + 0.1)
    }
}
