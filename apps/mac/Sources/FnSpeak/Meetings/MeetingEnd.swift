// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// How long each signal has to hold before a recording meeting is ended, or
/// the user is asked. See `MeetingEndMonitor` for how they combine.
///
/// The reasoning in one place: ending a recording early loses what was said
/// afterwards, while recording on costs a longer transcript, so the numbers
/// lean towards asking and towards waiting. Nothing ends without a question
/// first; an unanswered question ends it after a minute.
struct MeetingEndRules: Equatable {
    /// The call's window or link has to be gone this long, so a title
    /// that changes for a moment, or one call handing over to the next,
    /// isn't taken for the end.
    var goneDebounce: TimeInterval = 10
    /// Silence on both sides after the call is gone. Short, because with the
    /// call gone nothing more can arrive from the far side; it only waits
    /// for the last words and a goodbye to finish.
    var callGoneSilence: TimeInterval = 20
    /// Silence with no call to go by (a meeting started by hand with no call
    /// found, an in-person one, or no system audio so the far side can't be
    /// heard). A pause in a meeting can be a minute or two, so three minutes.
    /// It only asks.
    var noCallSilence: TimeInterval = 180
    /// Silence while a call is plainly still up: everyone reading, or on
    /// hold. Long, because the call app says it isn't over. Only asks.
    var callUpSilence: TimeInterval = 600
    /// Silence needed once the calendar event's end has passed. The end alone
    /// is nothing (meetings overrun); this is the quicker question when the
    /// room has also gone quiet.
    var calendarPassedSilence: TimeInterval = 120
    /// After "Keep going", how long it stays quiet before asking again.
    var keepGoingSilence: TimeInterval = 600
    /// An unanswered question ends the meeting after this long.
    var askTimeout: TimeInterval = 60
    /// Samples further apart than this mean the Mac slept or stalled: what was
    /// "silent" meanwhile wasn't being recorded, so the clocks start again.
    var staleGap: TimeInterval = 30

    static let standard = MeetingEndRules()
}

/// The decision: keep recording, ask whether it's over, or end it. A value
/// that is fed what was seen, one sample at a time, with the time in each
/// sample, so tests move the clock by hand.
///
/// Signals:
/// - speech on the mic or on the far side (the system audio), which resets
///   the clocks. A muted user with the far side talking is still a meeting.
/// - whether the call's window or link is up: only counts once one was seen,
///   so a meeting started by hand with no call found isn't judged on one.
/// - whether the far side can be heard at all. With system audio off, "both
///   sides quiet" can't be known, so the quick end is never used.
/// - the calendar event's end, as support only.
struct MeetingEndMonitor {
    struct Sample: Equatable {
        var now: Date
        /// Speech heard on the microphone, or the user is dictating, since the last sample.
        var micSpeech = false
        /// Speech heard from the Mac's audio since the last sample.
        var farSpeech = false
        /// The Mac's audio is being recorded.
        var farCaptured = false
        /// Whether the call's window or link is up; nil when the check hasn't answered yet.
        var callVisible: Bool?
        var calendarEnd: Date?
    }

    enum Verdict: Equatable {
        case keep
        /// Show the question and start its minute.
        case ask
        /// Take the question back: someone spoke, or the Mac slept.
        case withdrawAsk
        case end(Report)
    }

    /// Numbers only: why a meeting ended and what the signals were, for the log.
    struct Report: Equatable {
        enum Why: Equatable {
            case askTimedOut, answeredEnd
        }
        var why: Why
        var silent: Int
        var micSilent: Int
        var farSilent: Int
        var farCaptured: Bool
        var callSeen: Bool
        var callGoneFor: Int?
        var calendarPassed: Bool
        var keptGoing: Bool

        var logLine: String {
            let lead: String
            switch why {
            case .askTimedOut: lead = "ended automatically, no answer to the question"
            case .answeredEnd: lead = "ended by answering the question"
            }
            let call = callSeen ? (callGoneFor.map { "call gone for \($0) s" } ?? "call still up") : "no call seen"
            return "\(lead): silent \(silent) s (mic \(micSilent) s, far side \(farSilent) s), "
                + "system audio \(farCaptured ? "on" : "off"), \(call), "
                + "calendar end \(calendarPassed ? "passed" : "not passed"), kept going \(keptGoing ? "yes" : "no")"
        }
    }

    let rules: MeetingEndRules
    private var lastSample: Sample?
    private var lastMic: Date
    private var lastFar: Date
    private var callSeen = false
    private var goneSince: Date?
    private var askedAt: Date?
    /// When "Keep going" was pressed, if nothing has been said since.
    private var keptGoingAt: Date?

    var isAsking: Bool { askedAt != nil }

    /// Starting counts as hearing something, so a meeting isn't silent from before it began.
    init(start: Date, rules: MeetingEndRules = .standard) {
        self.rules = rules
        lastMic = start
        lastFar = start
    }

    mutating func observe(_ sample: Sample) -> Verdict {
        let now = sample.now
        let stale = lastSample.map { abs(now.timeIntervalSince($0.now)) > rules.staleGap } ?? false
        lastSample = sample
        if stale {
            lastMic = now
            lastFar = now
            if goneSince != nil { goneSince = now }
        }
        if let visible = sample.callVisible {
            if visible {
                callSeen = true
                goneSince = nil
            } else if callSeen, goneSince == nil {
                goneSince = now
            }
        }
        if sample.micSpeech { lastMic = now }
        if sample.farSpeech { lastFar = now }
        let spoke = sample.micSpeech || sample.farSpeech
        if spoke { keptGoingAt = nil }

        // Anyone speaking, or a sleep, is an answer of sorts: the question goes.
        if askedAt != nil, spoke || stale {
            askedAt = nil
            return .withdrawAsk
        }
        // A sample after a sleep decides nothing; the clocks run from here.
        if stale { return .keep }

        if let askedAt {
            return now.timeIntervalSince(askedAt) >= rules.askTimeout ? .end(report(.askTimedOut)) : .keep
        }

        let silence = silentFor(sample)
        let calendarPassed = sample.calendarEnd.map { now >= $0 } ?? false
        // The call only says anything while the far side can be heard too.
        let callUsable = callSeen && sample.farCaptured

        if let keptGoingAt {
            return now.timeIntervalSince(keptGoingAt) >= rules.keepGoingSilence && silence >= rules.keepGoingSilence ? ask(now) : .keep
        }
        if callUsable, let goneSince, now.timeIntervalSince(goneSince) >= rules.goneDebounce {
            // Only ever asks: a call read as gone can be a tab switch or a window
            // the check couldn't read, and ending on that loses the rest of the meeting.
            return silence >= rules.callGoneSilence ? ask(now) : .keep
        }
        // A call that was seen and is still up (or only just gone, inside the
        // debounce) gets the long limit, heard far side or not.
        let callUp = callSeen && (goneSince.map { now.timeIntervalSince($0) < rules.goneDebounce } ?? true)
        var needed = callUp ? rules.callUpSilence : rules.noCallSilence
        if calendarPassed { needed = min(needed, rules.calendarPassedSilence) }
        return silence >= needed ? ask(now) : .keep
    }

    /// "Keep going" was pressed: quiet for `keepGoingSilence` more before asking again.
    mutating func keepGoing() {
        askedAt = nil
        keptGoingAt = lastSample?.now ?? lastMic
    }

    /// The question went away without an answer (the setting was turned off).
    mutating func cancelAsk() {
        askedAt = nil
    }

    /// "End" was pressed: the numbers as they stand.
    func endReport() -> Report { report(.answeredEnd) }

    private mutating func ask(_ now: Date) -> Verdict {
        askedAt = now
        return .ask
    }

    /// How long both sides have been quiet; the mic alone when the far side isn't recorded.
    private func silentFor(_ sample: Sample) -> TimeInterval {
        let last = sample.farCaptured ? max(lastMic, lastFar) : lastMic
        return max(0, sample.now.timeIntervalSince(last))
    }

    private func report(_ why: Report.Why) -> Report {
        let now = lastSample?.now ?? lastMic
        let sample = lastSample
        return Report(why: why,
                      silent: Int(sample.map(silentFor) ?? 0),
                      micSilent: Int(max(0, now.timeIntervalSince(lastMic))),
                      farSilent: Int(max(0, now.timeIntervalSince(lastFar))),
                      farCaptured: sample?.farCaptured ?? false,
                      callSeen: callSeen,
                      callGoneFor: goneSince.map { Int(max(0, now.timeIntervalSince($0))) },
                      calendarPassed: sample?.calendarEnd.map { now >= $0 } ?? false,
                      keptGoing: keptGoingAt != nil)
    }
}

/// Tells talk from a click. A stream's level is reported about every 50 ms;
/// speech is a good share of a second above the floor the core transcribes
/// at, where a key click or a cough is a few samples.
struct SpeechGate {
    /// `LevelTally.speechFloor` (RMS 0.006) in the 0…1 level the stream reports (RMS times 12).
    static let level: Float = LevelTally.speechFloor * 12
    /// Loud samples needed within `window` seconds: about 0.3 s of sound.
    static let needed = 6
    static let window: TimeInterval = 1

    private var loud: [Date] = []
    private var heard = false

    mutating func add(level: Float, at now: Date) {
        loud.removeAll { now.timeIntervalSince($0) > Self.window }
        guard level > Self.level else { return }
        loud.append(now)
        if loud.count >= Self.needed { heard = true }
    }

    /// Whether there was speech since the last call, and clears it.
    mutating func take() -> Bool {
        defer { heard = false }
        return heard
    }
}

extension MeetingDetector {
    /// Whether a call is still up, as far as the apps and what they're doing
    /// say. Zoom, Slack and browsers by their windows (an app that stays open
    /// all day says nothing); any other call app by being open and using the
    /// audio. `audioUsers` are the bundle ids of the processes using audio;
    /// nil when that can't be read, when an open app has to be enough.
    static func callStillUp(apps: [App], audioUsers: Set<String>?) -> Bool {
        apps.contains { app in
            // A browser or one of its helper processes using audio is a call up
            // whichever tab is in front: switching tabs hides the call's title.
            if browserBundleIds.contains(app.bundleId), let audioUsers, usesAudio(app, audioUsers) { return true }
            guard callName(of: app, strict: true) != nil else { return false }
            if app.bundleId == "us.zoom.xos" || app.bundleId == "com.tinyspeck.slackmacgap" || browserBundleIds.contains(app.bundleId) {
                return true
            }
            guard let audioUsers else { return true }
            // The call's audio often runs in a helper process: "com.microsoft.teams2.helper".
            return usesAudio(app, audioUsers)
        }
    }

    /// `callStillUp`, but nil when it says no only because a window list
    /// couldn't be read (Accessibility timed out or isn't allowed): unknown,
    /// which the end rules treat as the call still being up.
    static func callStillUpOrUnknown(apps: [App], audioUsers: Set<String>?) -> Bool? {
        if callStillUp(apps: apps, audioUsers: audioUsers) { return true }
        let windowApps = apps.filter {
            $0.bundleId == "us.zoom.xos" || $0.bundleId == "com.tinyspeck.slackmacgap" || browserBundleIds.contains($0.bundleId)
        }
        return windowApps.contains { $0.readFailed() } ? nil : false
    }

    private static func usesAudio(_ app: App, _ audioUsers: Set<String>) -> Bool {
        if audioUsers.contains(where: { $0 == app.bundleId || $0.hasPrefix(app.bundleId + ".") }) { return true }
        // Safari's page audio runs in WebKit's own processes (com.apple.WebKit.GPU,
        // .WebContent), which don't carry Safari's id. Safari being in the app
        // list means it is running.
        return app.bundleId == "com.apple.Safari" && audioUsers.contains { $0.hasPrefix("com.apple.WebKit.") }
    }
}
