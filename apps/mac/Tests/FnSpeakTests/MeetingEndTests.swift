// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import XCTest
@testable import FnSpeak

/// When a recording meeting decides it's over: the pure decision over the
/// signals (a call that went away, silence on both sides, the calendar's end),
/// the speech gate that tells talk from a key click, the check for a call
/// that's still up, and the watcher that feeds them with a clock the tests
/// move by hand. Nothing here waits in real time.
final class MeetingEndTests: XCTestCase {
    typealias Monitor = MeetingEndMonitor
    let start = Date(timeIntervalSince1970: 1_800_000_000)

    /// Drives a monitor one second at a time from a start time.
    struct Run {
        var monitor: Monitor
        var t: TimeInterval = 0
        let start: Date
        var calendarEnd: Date?
        var farCaptured = true
        var callVisible: Bool?

        init(start: Date, calendarEnd: Date? = nil, farCaptured: Bool = true, callVisible: Bool? = nil) {
            self.start = start
            self.monitor = Monitor(start: start)
            self.calendarEnd = calendarEnd
            self.farCaptured = farCaptured
            self.callVisible = callVisible
        }

        /// One sample `step` seconds on. Returns the verdict.
        @discardableResult
        mutating func step(_ step: TimeInterval = 1, mic: Bool = false, far: Bool = false) -> Monitor.Verdict {
            t += step
            return monitor.observe(.init(now: start.addingTimeInterval(t), micSpeech: mic, farSpeech: far, farCaptured: farCaptured,
                                         callVisible: callVisible, calendarEnd: calendarEnd))
        }

        /// Steps for `seconds`; returns the first verdict that isn't `keep`, with the second it came at.
        mutating func run(_ seconds: Int, mic: Bool = false, far: Bool = false) -> (verdict: Monitor.Verdict, at: Int)? {
            for _ in 0..<seconds {
                let verdict = step(mic: mic, far: far)
                if verdict != .keep { return (verdict, Int(t)) }
            }
            return nil
        }
    }

    func isEnd(_ verdict: Monitor.Verdict?) -> Monitor.Report? {
        if case .end(let report)? = verdict { return report }
        return nil
    }

    // MARK: A call that goes away

    func testCallGoneThenSilenceEnds() {
        var run = Run(start: start, callVisible: true)
        XCTAssertNil(run.run(30, mic: true, far: true))
        run.callVisible = false
        // Gone for 10 s and 20 s of silence on both sides: the later of the two.
        // It asks; a call read as gone is never ended without a question.
        let result = run.run(120)
        XCTAssertEqual(result?.at, 30 + 20)
        XCTAssertEqual(result?.verdict, .ask)
        XCTAssertNil(isEnd(result?.verdict))
    }

    func testCallGoneButSomeoneStillTalkingKeepsRecording() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(10, mic: true)
        run.callVisible = false
        XCTAssertNil(run.run(600, far: true), "audio from the far side is still arriving")
        XCTAssertEqual(run.run(60)?.at, 600 + 10 + 20, "20 s after the talk stops")
    }

    func testCallAppCrashWaitsForSilenceBeforeEnding() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(60, mic: true, far: true)
        run.callVisible = false
        // The far side's last words are still being heard for 8 s after the window goes.
        XCTAssertNil(run.run(8, far: true))
        XCTAssertEqual(run.run(60)?.at, 60 + 8 + 20)
    }

    func testAWindowThatBlinksAwayDoesNotEnd() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(5, mic: true)
        run.callVisible = false
        XCTAssertNil(run.run(6), "gone for 6 s is under the 10 s debounce, silent for 6 s")
        run.callVisible = true
        XCTAssertNil(run.run(120), "back again, and a call that's up isn't asked about for ten minutes")
    }

    func testSwitchingFromOneCallToAnotherKeepsTheMeeting() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(20, mic: true, far: true)
        run.callVisible = false          // the first call's window closes
        XCTAssertNil(run.run(7))         // the next one takes a few seconds to come up
        run.callVisible = true
        XCTAssertNil(run.run(300), "the second call counts as the call")
        // And when that one ends the clocks start from there, not from the first.
        run.callVisible = false
        // The silence is long over by then, so only the 10 s debounce is left to wait for.
        XCTAssertEqual(run.run(200)?.at, 20 + 7 + 300 + 1 + 10)
    }

    // MARK: No call to go by

    func testNoCallSignalNeedsThreeMinutesAndOnlyAsks() {
        // A meeting started by hand with no call detected, or an in-person one.
        var run = Run(start: start, callVisible: false)
        XCTAssertNil(run.run(179, mic: false))
        let result = run.run(10)
        XCTAssertEqual(result?.at, 180)
        XCTAssertEqual(result?.verdict, .ask)
    }

    func testNoSystemAudioMeansSilenceOnlyEvenWhenTheCallWentAway() {
        var run = Run(start: start, farCaptured: false, callVisible: true)
        _ = run.run(30, mic: true)
        run.callVisible = false
        // Can't hear the far side, so a call window going away isn't enough on its own.
        XCTAssertNil(run.run(179))
        XCTAssertEqual(run.run(5)?.verdict, .ask)
    }

    func testNoSystemAudioMicSpeechStillResetsTheClock() {
        var run = Run(start: start, farCaptured: false)
        XCTAssertNil(run.run(170))
        _ = run.step(mic: true)
        XCTAssertNil(run.run(170))
        XCTAssertEqual(run.run(20)?.verdict, .ask)
    }

    func testACallThatShowsUpLaterCountsOnceSeen() {
        var run = Run(start: start, callVisible: false)
        _ = run.run(60, mic: true)
        run.callVisible = true
        _ = run.run(30, mic: true, far: true)
        run.callVisible = false
        XCTAssertEqual(run.run(100)?.verdict, .ask)
    }

    func testAnUnknownProbeChangesNothing() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(20, mic: true)
        run.callVisible = nil
        XCTAssertNil(run.run(500), "no answer yet from the check: the call stays up")
        run.callVisible = false
        XCTAssertEqual(run.run(60)?.verdict, .ask)
    }

    func testACallGoneForGoodNeverEndsWithoutAskingFirst() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(30, mic: true, far: true)
        run.callVisible = false
        let first = run.run(3600)
        XCTAssertEqual(first?.verdict, .ask)
        // The question gets its full minute before anything ends.
        XCTAssertNil(run.run(59))
        XCTAssertEqual(isEnd(run.run(5)?.verdict)?.why, .askTimedOut)
    }

    func testACallSeenAndStillUpUsesTheLongLimitEvenWithoutSystemAudio() {
        var run = Run(start: start, farCaptured: false, callVisible: true)
        _ = run.run(10, mic: true)
        XCTAssertNil(run.run(599), "the call app says the call is up: not the three-minute rule")
        XCTAssertEqual(run.run(5)?.at, 10 + 600)
    }

    func testFarSideCanBeHeardNeedsRealSoundFromTheTap() {
        XCTAssertFalse(MeetingAudio.farSideCanBeHeard(capturing: true, usesTap: true, tapHeardSound: false), "zeros from a denied permission")
        XCTAssertTrue(MeetingAudio.farSideCanBeHeard(capturing: true, usesTap: true, tapHeardSound: true))
        XCTAssertTrue(MeetingAudio.farSideCanBeHeard(capturing: true, usesTap: false, tapHeardSound: false))
        XCTAssertFalse(MeetingAudio.farSideCanBeHeard(capturing: false, usesTap: true, tapHeardSound: true))
    }

    func testAnUnreadableWindowListIsUnknownNotGone() {
        var failed = true
        let chrome = MeetingDetector.App(bundleId: "com.google.Chrome", name: "Chrome", readFailed: { failed }, titles: { [] })
        XCTAssertNil(MeetingDetector.callStillUpOrUnknown(apps: [chrome], audioUsers: []))
        failed = false
        XCTAssertEqual(MeetingDetector.callStillUpOrUnknown(apps: [chrome], audioUsers: []), false)
    }

    func testABrowserUsingAudioIsACallUpWhateverTabIsInFront() {
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [app("com.google.Chrome", titles: ["Inbox"])], audioUsers: ["com.google.Chrome.helper"]))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [app("com.google.Chrome", titles: ["Inbox"])], audioUsers: ["com.google.Chromex"]))
    }

    func testSafariCountsAsUpWhileAWebKitProcessUsesAudio() {
        let safari = app("com.apple.Safari", titles: ["Inbox"])
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [safari], audioUsers: ["com.apple.WebKit.GPU"]))
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [safari], audioUsers: ["com.apple.WebKit.WebContent"]))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [safari], audioUsers: []))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [], audioUsers: ["com.apple.WebKit.GPU"]), "Safari not running")
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [app("com.google.Chrome", titles: ["Inbox"])], audioUsers: ["com.apple.WebKit.GPU"]))
    }

    // MARK: A call that's up but quiet

    func testAQuietCallIsAskedAboutAfterTenMinutesNotBefore() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(10, mic: true, far: true)
        XCTAssertNil(run.run(599))
        let result = run.run(5)
        XCTAssertEqual(result?.at, 10 + 600)
        XCTAssertEqual(result?.verdict, .ask)
    }

    func testMutedWithTheFarSideTalkingKeepsRecording() {
        // The mic hears nothing for half an hour; the far side talks every so often.
        var run = Run(start: start, callVisible: true)
        for _ in 0..<(30 * 60 / 5) {
            XCTAssertEqual(run.step(1, far: true), .keep)
            XCTAssertNil(run.run(4))
        }
    }

    func testALongMonologueFromTheFarSideNeverEnds() {
        var run = Run(start: start, callVisible: true)
        XCTAssertNil(run.run(3 * 3600, far: true))
        run.callVisible = false
        XCTAssertNil(run.run(600, far: true))
    }

    func testNeverEndsOrAsksWhileTheUserKeepsTalking() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(5, mic: true)
        run.callVisible = false
        XCTAssertNil(run.run(3600, mic: true), "the far side is quiet and the call window is gone, but the user is speaking")
    }

    // MARK: The calendar

    func testTheCalendarEndPassingAloneDoesNothing() {
        var run = Run(start: start, calendarEnd: start.addingTimeInterval(60), callVisible: true)
        XCTAssertNil(run.run(3 * 3600, far: true), "an overrun with people talking")
        XCTAssertNil(run.run(60, mic: true))
    }

    func testCalendarEndPlusSilenceAsksSoonerThanSilenceAlone() {
        var run = Run(start: start, calendarEnd: start.addingTimeInterval(300), callVisible: true)
        _ = run.run(299, mic: true, far: true)
        // The calendar end has just passed; 120 s of silence on top of it.
        let result = run.run(200)
        XCTAssertEqual(result?.at, 299 + 120)
        XCTAssertEqual(result?.verdict, .ask)
    }

    func testSilenceBeforeTheCalendarEndStaysUnderTheLongerRule() {
        var run = Run(start: start, calendarEnd: start.addingTimeInterval(3600), callVisible: true)
        XCTAssertNil(run.run(599))
    }

    func testCalendarEndLowersTheNoCallRuleToo() {
        var run = Run(start: start, calendarEnd: start.addingTimeInterval(10), callVisible: false)
        XCTAssertEqual(run.run(400)?.at, 120)
    }

    // MARK: Speech resets the clocks

    func testSpeechResetsEveryClock() {
        var run = Run(start: start, callVisible: false)
        XCTAssertNil(run.run(170))
        _ = run.step(mic: true)
        XCTAssertNil(run.run(170))
        _ = run.step(far: true)
        XCTAssertNil(run.run(170))
        XCTAssertEqual(run.run(20)?.verdict, .ask)
    }

    // MARK: Asking

    func testNoAnswerEndsTheMeetingAfterAMinute() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)
        XCTAssertNil(run.run(59))
        let end = run.run(5)
        XCTAssertEqual(end?.at, 180 + 60)
        XCTAssertEqual(isEnd(end?.verdict)?.why, .askTimedOut)
    }

    func testSpeakingWhileAskedWithdrawsTheQuestion() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)
        _ = run.run(30)
        XCTAssertEqual(run.step(mic: true), .withdrawAsk)
        XCTAssertNil(run.run(170), "no end from the question that was withdrawn, and the clocks start again")
        XCTAssertEqual(run.run(20)?.verdict, .ask)
    }

    func testTheFarSideSpeakingWhileAskedWithdrawsIt() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)
        XCTAssertEqual(run.step(far: true), .withdrawAsk)
    }

    func testKeepGoingHoldsOffForTenMoreMinutesOfSilence() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)    // asked at 180 s
        run.monitor.keepGoing()
        XCTAssertFalse(run.monitor.isAsking)
        XCTAssertNil(run.run(599))
        let result = run.run(5)
        XCTAssertEqual(result?.at, 180 + 600)
        XCTAssertEqual(result?.verdict, .ask)
    }

    func testKeepGoingEndsWhenSpeechIsHeardAgain() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)
        run.monitor.keepGoing()
        _ = run.step(mic: true)
        // Normal rules again: 3 minutes.
        XCTAssertNil(run.run(179))
        XCTAssertEqual(run.run(5)?.verdict, .ask)
    }

    func testKeepGoingAlsoHoldsOffTheCallGoneEnd() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(700, mic: false, far: false) // a quiet call, asked at 600
        run.monitor.keepGoing()
        run.callVisible = false
        XCTAssertNil(run.run(300), "kept going: not ended 20 s after the call window went away")
    }

    func testAnsweringEndGivesAReport() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)
        let report = run.monitor.endReport()
        XCTAssertEqual(report.why, .answeredEnd)
        XCTAssertEqual(report.silent, Int(run.t))
    }

    // MARK: The Mac sleeping

    func testAMacThatSleptDoesNotEndTheMeetingOnWaking() {
        var run = Run(start: start, callVisible: true)
        _ = run.run(30, mic: true, far: true)
        run.callVisible = false
        _ = run.run(5, far: false)
        // An hour with the lid shut, then the first sample on waking.
        XCTAssertEqual(run.step(3600), .keep)
        // After that the usual rules run from the wake.
        let result = run.run(60)
        XCTAssertEqual(result?.at, 30 + 5 + 3600 + 20)
    }

    func testAMacThatSleptWithoutACallStillAsksOnlyAfterThreeMinutes() {
        var run = Run(start: start, callVisible: false)
        _ = run.run(10, mic: true)
        XCTAssertEqual(run.step(7200), .keep)
        XCTAssertNil(run.run(170))
        XCTAssertEqual(run.run(20)?.verdict, .ask)
    }

    func testSleepWhileAskedWithdrawsTheQuestion() {
        var run = Run(start: start, callVisible: false)
        XCTAssertEqual(run.run(200)?.verdict, .ask)
        XCTAssertEqual(run.step(3600), .withdrawAsk)
    }

    // MARK: What's logged

    func testTheReportCarriesNumbersOnly() {
        var run = Run(start: start, calendarEnd: start.addingTimeInterval(5), callVisible: true)
        _ = run.run(40, mic: true, far: true)
        run.callVisible = false
        XCTAssertEqual(run.run(60)?.verdict, .ask)
        let result = run.run(100)
        let report = isEnd(result?.verdict)
        XCTAssertEqual(report?.why, .askTimedOut)
        XCTAssertEqual(report?.silent, 80)
        XCTAssertEqual(report?.micSilent, 80)
        XCTAssertEqual(report?.farSilent, 80)
        XCTAssertEqual(report?.farCaptured, true)
        XCTAssertEqual(report?.callSeen, true)
        XCTAssertEqual(report?.callGoneFor, 79)
        XCTAssertEqual(report?.calendarPassed, true)
        XCTAssertEqual(report?.logLine, "ended automatically, no answer to the question: silent 80 s (mic 80 s, far side 80 s), system audio on, call gone for 79 s, calendar end passed, kept going no")
    }

    // MARK: Speech, not clicks

    func testAKeyClickIsNotSpeech() {
        var gate = SpeechGate()
        gate.add(level: 0.5, at: start)
        gate.add(level: 0.5, at: start.addingTimeInterval(0.05))
        XCTAssertFalse(gate.take())
    }

    func testHalfASecondOfLoudSoundIsSpeech() {
        var gate = SpeechGate()
        for i in 0..<10 { gate.add(level: 0.3, at: start.addingTimeInterval(Double(i) * 0.05)) }
        XCTAssertTrue(gate.take())
        XCTAssertFalse(gate.take(), "taken once; nothing since")
    }

    func testQuietRoomNoiseIsNotSpeech() {
        var gate = SpeechGate()
        // Below the floor the core transcribes at (RMS 0.006, level 0.072).
        for i in 0..<100 { gate.add(level: 0.06, at: start.addingTimeInterval(Double(i) * 0.05)) }
        XCTAssertFalse(gate.take())
    }

    func testClicksSpreadOverSecondsAreNotSpeech() {
        var gate = SpeechGate()
        for i in 0..<20 { gate.add(level: 0.5, at: start.addingTimeInterval(Double(i) * 0.4)) }
        XCTAssertFalse(gate.take())
    }

    // MARK: Is the call still up

    func app(_ id: String, name: String = "App", titles: [String] = []) -> MeetingDetector.App {
        MeetingDetector.App(bundleId: id, name: name, titles: { titles })
    }

    func testZoomIsUpWhileItsMeetingWindowIs() {
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [app("us.zoom.xos", titles: ["Zoom Meeting"])], audioUsers: []))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [app("us.zoom.xos", titles: ["Zoom Workplace"])], audioUsers: ["us.zoom.xos"]))
    }

    func testSlackIsUpWhileAHuddleWindowIs() {
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [app("com.tinyspeck.slackmacgap", titles: ["Huddle with Sam"])], audioUsers: []))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [app("com.tinyspeck.slackmacgap", titles: ["general - Acme"])], audioUsers: []))
    }

    func testABrowserTabIsUpWhileItsTitleShowsACall() {
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [app("com.google.Chrome", titles: ["Inbox", "Meet - abc-defg-hij"])], audioUsers: []))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [app("com.google.Chrome", titles: ["Inbox"])], audioUsers: ["com.apple.Safari"]))
    }

    func testAnAppThatStaysOpenCountsOnlyWhileItUsesAudio() {
        let teams = app("com.microsoft.teams2")
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [teams], audioUsers: []))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [teams], audioUsers: ["com.apple.Safari"]))
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [teams], audioUsers: ["com.microsoft.teams2"]))
        // Its helper process plays the call.
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [teams], audioUsers: ["com.microsoft.teams2.helper"]))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [teams], audioUsers: ["com.microsoft.teams2x"]))
    }

    func testWithoutAProcessListAnOpenAppCounts() {
        XCTAssertTrue(MeetingDetector.callStillUp(apps: [app("com.apple.FaceTime")], audioUsers: nil))
    }

    func testOtherAppsNeverCount() {
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [app("com.apple.Notes", titles: ["Meet - abc"])], audioUsers: ["com.apple.Notes"]))
        XCTAssertFalse(MeetingDetector.callStillUp(apps: [], audioUsers: nil))
    }

    // MARK: The watcher, on a clock the test moves

    /// What the watcher did, in order.
    final class Log {
        var shown = 0, hidden = 0
        var finished: [Monitor.Report] = []
        var probes = 0
    }

    final class Env {
        var now: Date
        var enabled = true
        var dictating = false
        var farCaptured = true
        var calendarEnd: Date?
        var call: Bool? = false
        var canShow = true
        var visible = true
        let log = Log()
        init(now: Date) { self.now = now }

        func watcher() -> MeetingEndWatcher {
            var hooks = MeetingEndWatcher.Hooks(
                now: { [unowned self] in self.now },
                probeCall: { [unowned self] done in
                    self.log.probes += 1
                    done(self.call)
                },
                isEnabled: { [unowned self] in self.enabled },
                isDictating: { [unowned self] in self.dictating },
                farCaptured: { [unowned self] in self.farCaptured },
                calendarEnd: { [unowned self] in self.calendarEnd },
                showAsk: { [unowned self] in self.log.shown += 1; return self.canShow },
                hideAsk: { [unowned self] in self.log.hidden += 1 },
                finish: { [unowned self] report in self.log.finished.append(report) })
            hooks.probeEvery = 5
            hooks.askVisible = { [unowned self] in self.visible }
            return MeetingEndWatcher(start: now, hooks: hooks)
        }

        /// Whole seconds of the clock, one tick each, with the user's speech in them.
        func advance(_ seconds: Int, watcher: MeetingEndWatcher, speaking: ((Int) -> (mic: Bool, far: Bool))? = nil) {
            for second in 0..<seconds {
                now = now.addingTimeInterval(1)
                if let level = speaking?(second) {
                    // Half a second of loud samples a second, the way a voice looks.
                    for i in 0..<10 {
                        let at = now.addingTimeInterval(-0.5 + Double(i) * 0.05)
                        if level.mic { watcher.noteLevel(.mic, 0.4, at: at) }
                        if level.far { watcher.noteLevel(.system, 0.4, at: at) }
                    }
                }
                watcher.tick()
            }
        }
    }

    func testWatcherEndsAfterTheCallWentAndItsQuiet() {
        let env = Env(now: start)
        env.call = true
        let watcher = env.watcher()
        env.advance(30, watcher: watcher, speaking: { _ in (true, true) })
        env.call = false
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1, "the call going away only asks")
        XCTAssertTrue(env.log.finished.isEmpty)
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.finished.first?.why, .askTimedOut)
        // Once it has ended it stays quiet.
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.finished.count, 1)
    }

    func testAQuestionThatCantBeShownNeverEndsTheMeeting() {
        let env = Env(now: start)
        env.canShow = false
        let watcher = env.watcher()
        env.advance(400, watcher: watcher)
        XCTAssertGreaterThan(env.log.shown, 1, "asked again each second")
        XCTAssertTrue(env.log.finished.isEmpty, "its minute never ran unseen")
        env.canShow = true
        env.advance(5, watcher: watcher)
        XCTAssertTrue(env.log.finished.isEmpty)
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.finished.first?.why, .askTimedOut)
    }

    func testAQuestionThatLeavesTheScreenIsTakenBack() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(185, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1)
        env.visible = false
        env.advance(100, watcher: watcher)
        XCTAssertTrue(env.log.finished.isEmpty, "off screen, so the minute can't end the meeting")
    }

    func testWatcherAsksThenEndsWithoutAnAnswer() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(185, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1)
        XCTAssertTrue(env.log.finished.isEmpty)
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.finished.count, 1)
        XCTAssertEqual(env.log.finished.first?.why, .askTimedOut)
        XCTAssertEqual(env.log.hidden, 1)
    }

    func testWatcherAnswerEndStopsThroughTheSamePath() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(185, watcher: watcher)
        watcher.answer(.end)
        XCTAssertEqual(env.log.finished.count, 1)
        XCTAssertEqual(env.log.finished.first?.why, .answeredEnd)
        env.advance(120, watcher: watcher)
        XCTAssertEqual(env.log.finished.count, 1)
    }

    func testWatcherKeepGoingHidesTheQuestionAndHoldsOff() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(185, watcher: watcher)
        watcher.answer(.keepGoing)
        XCTAssertEqual(env.log.hidden, 1)
        env.advance(300, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1, "not asked again inside ten minutes of silence")
        XCTAssertTrue(env.log.finished.isEmpty)
        env.advance(500, watcher: watcher)
        XCTAssertEqual(env.log.shown, 2, "asked again 600 s of silence after the answer")
    }

    func testWatcherSeesSpeechAsAnAnswer() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(185, watcher: watcher)
        env.advance(3, watcher: watcher, speaking: { _ in (true, false) })
        XCTAssertEqual(env.log.hidden, 1)
        env.advance(100, watcher: watcher)
        XCTAssertTrue(env.log.finished.isEmpty)
    }

    func testDictatingCountsAsTheUserSpeaking() {
        let env = Env(now: start)
        env.call = true
        let watcher = env.watcher()
        env.advance(10, watcher: watcher, speaking: { _ in (true, false) })
        env.call = false
        // The meeting hears silence from the mic while a dictation has it; the user is talking.
        env.dictating = true
        env.advance(300, watcher: watcher)
        XCTAssertTrue(env.log.finished.isEmpty)
        env.dictating = false
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1, "asks, rather than ending")
        env.advance(61, watcher: watcher)
        XCTAssertEqual(env.log.finished.count, 1)
    }

    func testWatcherDoesNothingWithTheSettingOff() {
        let env = Env(now: start)
        env.enabled = false
        let watcher = env.watcher()
        env.advance(1000, watcher: watcher)
        XCTAssertEqual(env.log.shown, 0)
        XCTAssertTrue(env.log.finished.isEmpty)
    }

    func testTurningTheSettingOffWhileAskedTakesTheQuestionBack() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(185, watcher: watcher)
        env.enabled = false
        env.advance(5, watcher: watcher)
        XCTAssertEqual(env.log.hidden, 1)
        env.advance(300, watcher: watcher)
        XCTAssertTrue(env.log.finished.isEmpty)
    }

    func testWatcherChecksTheCallEveryFiveSeconds() {
        let env = Env(now: start)
        let watcher = env.watcher()
        env.advance(30, watcher: watcher, speaking: { _ in (true, true) })
        XCTAssertEqual(env.log.probes, 6)
    }

    func testWatcherPassesTheCalendarEnd() {
        let env = Env(now: start)
        env.call = true
        env.calendarEnd = start.addingTimeInterval(60)
        let watcher = env.watcher()
        env.advance(60, watcher: watcher, speaking: { _ in (true, true) })
        env.advance(110, watcher: watcher)
        XCTAssertEqual(env.log.shown, 0)
        env.advance(15, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1)
    }

    func testWatcherAfterTheMacSleptWaitsForSilenceFromWaking() {
        let env = Env(now: start)
        env.call = true
        let watcher = env.watcher()
        env.advance(20, watcher: watcher, speaking: { _ in (true, true) })
        env.call = false
        env.advance(3, watcher: watcher)
        // The Mac sleeps for an hour: one tick on waking.
        env.now = env.now.addingTimeInterval(3600)
        watcher.tick()
        XCTAssertTrue(env.log.finished.isEmpty)
        env.advance(60, watcher: watcher)
        XCTAssertEqual(env.log.shown, 1, "asks, rather than ending")
        env.advance(61, watcher: watcher)
        XCTAssertEqual(env.log.finished.count, 1)
    }
    // MARK: The question on the pill

    /// Draws the "Meeting over?" pill to a PNG, on a grey stand-in for a desktop,
    /// when FNSPEAK_RENDER_PILLS names a folder. Skipped otherwise.
    func testDrawMeetingOverPill() throws {
        guard let folder = ProcessInfo.processInfo.environment["FNSPEAK_RENDER_PILLS"] else {
            throw XCTSkip("Set FNSPEAK_RENDER_PILLS to a folder to draw the Meeting over? pill.")
        }
        let out = URL(fileURLWithPath: folder, isDirectory: true)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        _ = NSApplication.shared
        let ask = Overlay.MeetingEndAsk(heading: "Quiet for a while. Ends in a minute.")
        for (name, scale) in [("meeting-over-pill", CGFloat(2)), ("meeting-over-pill-small", 1)] {
            let view = Overlay.previewView(endAsk: ask, scale: scale)
            let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.backgroundColor = NSColor(white: 0.62, alpha: 1)
            window.contentView = view
            window.orderFrontRegardless()
            RunLoop.main.run(until: Date().addingTimeInterval(0.8))
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            try rep.representation(using: .png, properties: [:])?.write(to: out.appendingPathComponent("\(name).png"))
            window.orderOut(nil)
        }
    }
}
