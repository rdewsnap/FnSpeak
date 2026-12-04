// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Watches a recording meeting for its end. Once a second it hands
/// `MeetingEndMonitor` what was heard on each side since the last look, and
/// whether the call is still up (asked every few seconds, off the main
/// thread), and does what the monitor says: shows or takes back the "Meeting
/// over?" question, or finishes the meeting.
///
/// Everything it needs from the app comes through `Hooks`, so a test supplies
/// the clock and the answers. Main thread only.
final class MeetingEndWatcher {
    struct Hooks {
        var now: () -> Date
        /// Asks whether a call is up, and calls back on the main thread (nil: couldn't tell).
        var probeCall: (_ done: @escaping (Bool?) -> Void) -> Void
        /// The "End meetings automatically" setting, read each second so it can change mid-meeting.
        var isEnabled: () -> Bool
        /// FnSpeak has the mic for a dictation: the user is speaking, though the meeting hears silence.
        var isDictating: () -> Bool
        /// The Mac's audio is being recorded.
        var farCaptured: () -> Bool
        var calendarEnd: () -> Date?
        /// Shows the question; false when it can't be put on screen.
        var showAsk: () -> Bool
        var hideAsk: () -> Void
        /// Stop the meeting, by the same path as the Stop button.
        var finish: (MeetingEndMonitor.Report) -> Void
        /// The question is still on screen. Without it the minute's timeout mustn't run.
        var askVisible: () -> Bool = { true }
        /// How often the call is looked at.
        var probeEvery: TimeInterval = 5

        init(now: @escaping () -> Date, probeCall: @escaping (_ done: @escaping (Bool?) -> Void) -> Void,
             isEnabled: @escaping () -> Bool, isDictating: @escaping () -> Bool, farCaptured: @escaping () -> Bool,
             calendarEnd: @escaping () -> Date?, showAsk: @escaping () -> Bool, hideAsk: @escaping () -> Void,
             finish: @escaping (MeetingEndMonitor.Report) -> Void) {
            self.now = now
            self.probeCall = probeCall
            self.isEnabled = isEnabled
            self.isDictating = isDictating
            self.farCaptured = farCaptured
            self.calendarEnd = calendarEnd
            self.showAsk = showAsk
            self.hideAsk = hideAsk
            self.finish = finish
        }
    }

    enum Answer { case end, keepGoing }

    private var hooks: Hooks
    private var monitor: MeetingEndMonitor
    private var micGate = SpeechGate()
    private var farGate = SpeechGate()
    private var callVisible: Bool?
    private var lastProbe: Date?
    private var probing = false
    private var asking = false
    private var finished = false
    private var timer: Timer?

    init(start: Date, hooks: Hooks, rules: MeetingEndRules = .standard) {
        self.hooks = hooks
        monitor = MeetingEndMonitor(start: start, rules: rules)
    }

    /// Looks once a second until `stop`.
    func start() {
        guard timer == nil else { return }
        let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in self?.tick() }
        timer.tolerance = 0.2
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    /// The meeting is over by another route: stop looking, and take back any question.
    func stop() {
        timer?.invalidate()
        timer = nil
        finished = true
        endAsking()
    }

    /// A stream's level, from the audio's level callback (main thread).
    func noteLevel(_ source: AudioSource, _ level: Float, at time: Date? = nil) {
        let now = time ?? hooks.now()
        switch source {
        case .mic: micGate.add(level: level, at: now)
        case .system: farGate.add(level: level, at: now)
        }
    }

    func tick() {
        guard !finished else { return }
        let now = hooks.now()
        probeIfDue(now)
        let mic = micGate.take()
        let far = farGate.take()
        guard hooks.isEnabled() else {
            // Switched off mid-meeting: no question left hanging, and the clocks start fresh if it comes back.
            if asking {
                monitor.cancelAsk()
                endAsking()
            }
            return
        }
        let sample = MeetingEndMonitor.Sample(now: now, micSpeech: mic || hooks.isDictating(), farSpeech: far,
                                              farCaptured: hooks.farCaptured(), callVisible: callVisible,
                                              calendarEnd: hooks.calendarEnd())
        switch monitor.observe(sample) {
        case .keep:
            // A question that went off screen can't run its timeout unseen.
            if asking, !hooks.askVisible() { withdrawUnseenAsk() }
        case .ask:
            if hooks.showAsk() {
                asking = true
            } else {
                // Couldn't be shown: never count its minute. Asked again next second.
                monitor.cancelAsk()
            }
        case .withdrawAsk:
            endAsking()
        case .end(let report):
            conclude(report)
        }
    }

    /// The user answered the question on the pill.
    func answer(_ answer: Answer) {
        guard !finished, asking else { return }
        switch answer {
        case .keepGoing:
            monitor.keepGoing()
            endAsking()
        case .end:
            conclude(monitor.endReport())
        }
    }

    private func conclude(_ report: MeetingEndMonitor.Report) {
        finished = true
        timer?.invalidate()
        timer = nil
        endAsking()
        hooks.finish(report)
    }

    private func withdrawUnseenAsk() {
        monitor.cancelAsk()
        endAsking()
    }

    private func endAsking() {
        guard asking else { return }
        asking = false
        hooks.hideAsk()
    }

    private func probeIfDue(_ now: Date) {
        guard !probing, lastProbe.map({ now.timeIntervalSince($0) >= hooks.probeEvery }) ?? true else { return }
        lastProbe = now
        probing = true
        hooks.probeCall { [weak self] visible in
            guard let self else { return }
            self.probing = false
            if let visible { self.callVisible = visible }
        }
    }
}
