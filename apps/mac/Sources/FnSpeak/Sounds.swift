// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import CoreAudio

/// The short sounds played when dictation starts and stops, if enabled.
/// They are the ones macOS ships, so there is nothing to bundle.
///
/// When the start sound plays depends on where sound is going. A Bluetooth
/// headset that is also the microphone switches to its call mode when the
/// microphone opens, and drops what it is playing while it switches: a
/// start sound played at the key was never heard, and the first thing the
/// user heard was the stop sound, at release. So on such a headset the
/// start sound waits until the microphone is delivering audio and the
/// headset's output has finished switching, which is also the honest moment
/// to start talking. Anywhere else (speakers, wired headphones, a Bluetooth
/// output with another microphone) nothing switches, and it plays at once.
enum Sounds {
    /// What the pickers offer: the gentler system sounds, shortest first.
    static let choices = ["Tink", "Pop", "Bottle", "Purr", "Morse", "Ping", "Glass", "Frog", "Funk", "Submarine", "Blow", "Hero"]
    /// A choice that plays nothing, for a sound at one end only.
    static let none = "None"
    static let defaultStart = "Tink"
    static let defaultStop = "Pop"

    // MARK: - Deciding when

    /// Where a dictation's sounds would go and which microphone it opens,
    /// as Core Audio reported them at the key.
    struct Situation: Equatable {
        var outputBluetooth = false
        /// The output's nominal rate in Hz, 0 if unknown.
        var outputRate: Double = 0
        var outputUID = ""
        var inputBluetooth = false
        var inputUID = ""
        /// A meeting already has the microphone open; nothing will switch.
        var micAlreadyOpen = false
    }

    enum StartTiming: String {
        /// With the key: nothing is about to switch.
        case now
        /// Once the microphone is live and the headset has switched.
        case afterSwitch = "after switch"
    }

    /// Below this a Bluetooth output is in its call mode (16 or 24 kHz);
    /// its music mode runs at 44.1 or 48 kHz.
    static let callModeMaxRate = 32_000.0

    static func startTiming(_ s: Situation) -> StartTiming {
        if s.micAlreadyOpen { return .now }
        guard s.outputBluetooth, s.inputBluetooth else { return .now }
        // Another Bluetooth device's microphone doesn't change this one.
        if !s.outputUID.isEmpty, !s.inputUID.isEmpty, !sameDevice(s.outputUID, s.inputUID) { return .now }
        // Already in call mode (a call, or a meeting in another app): the
        // microphone opening won't switch it again.
        if s.outputRate > 0, s.outputRate < callModeMaxRate { return .now }
        return .afterSwitch
    }

    /// Whether two device ids are the halves of one Bluetooth device:
    /// "CC-4B-04-22-CB-C1:input" and "CC-4B-04-22-CB-C1:output".
    static func sameDevice(_ a: String, _ b: String) -> Bool {
        func base(_ uid: String) -> Substring {
            guard let colon = uid.lastIndex(of: ":") else { return Substring(uid) }
            let suffix = uid[uid.index(after: colon)...].lowercased()
            return suffix == "input" || suffix == "output" ? uid[..<colon] : Substring(uid)
        }
        return !a.isEmpty && base(a) == base(b)
    }

    /// How long after the microphone goes live the switch is waited for,
    /// and how long a switched output is given to settle before the sound.
    /// Estimates: not measured on a headset here.
    static let switchWaitMs = 600
    static let settleMs = 150

    enum SwitchStep: Equatable {
        case wait
        case play(afterMs: Int)
    }

    /// The microphone has been live for `waitedMs`: play the start sound, or
    /// keep waiting for the headset's output to reach its call mode.
    static func afterMicrophone(rateAtKey: Double, rateNow: Double, waitedMs: Int) -> SwitchStep {
        let switched = rateNow > 0 && rateNow < callModeMaxRate && rateNow != rateAtKey
        if switched { return .play(afterMs: settleMs) }
        return waitedMs >= switchWaitMs ? .play(afterMs: 0) : .wait
    }

    // MARK: - One dictation

    /// What happened to one dictation's sounds, for the log. Numbers and
    /// the system sounds' own names only.
    struct Record {
        var start = ""
        var timing = StartTiming.now
        var situation = Situation()
        var outputTransport = "?"
        var inputTransport = "?"
        /// From the key, in ms.
        var startPlayedMs: Int?
        var startDropped: String?
        var startResult = ""
        var waitedForSwitchMs: Int?
        var rateAtStartSound: Double = 0
        var stop = ""
        var stopMs: Int?
        var stopResult = ""
    }

    /// Main thread: which dictation is current.
    private static var dictation = 0
    private static var micLiveSeen = false

    // Only touched on `queue`.
    private static var record = Record()
    private static var current = 0
    private static var keyAt = Date()
    private static var pendingStart: (name: String, volume: Float)?
    private static var watch: OutputWatch?

    /// Dictation is starting. Decides when the start sound goes from where
    /// sound is going; never holds up the main thread.
    static func start(micAlreadyOpen: Bool = false) {
        let prefs = Preferences.shared
        dictation += 1
        latestLock.withLock { latest = dictation }
        micLiveSeen = false
        let id = dictation, at = Date()
        let enabled = prefs.soundsEnabled
        let name = prefs.startSound, volume = Float(prefs.soundVolume)
        queue.async {
            current = id
            keyAt = at
            pendingStart = nil
            watch?.stop()
            watch = nil
            record = Record(start: enabled ? name : "off")
            let output = AudioDevices.systemOutput()
            let input = AudioDevices.chosenInput()
            var s = Situation(micAlreadyOpen: micAlreadyOpen)
            if let output {
                s.outputBluetooth = AudioDevices.isBluetooth(output)
                s.outputRate = AudioDevices.nominalRate(of: output)
                s.outputUID = AudioDevices.uid(of: output)
                record.outputTransport = AudioDevices.transportCode(of: output)
                watch = OutputWatch(device: output, since: at, queue: queue)
            }
            if let input {
                s.inputBluetooth = AudioDevices.isBluetooth(input)
                s.inputUID = AudioDevices.uid(of: input)
                record.inputTransport = AudioDevices.transportCode(of: input)
            }
            record.situation = s
            record.timing = startTiming(s)
            guard enabled, name != none else { return }
            switch record.timing {
            case .now:
                playStart(name, volume)
            case .afterSwitch:
                pendingStart = (name, volume)
            }
        }
    }

    /// From `AudioRecorder`, on the main thread, when a recording's first
    /// real audio arrives.
    static func microphoneLive() {
        guard !micLiveSeen else { return }
        micLiveSeen = true
        let id = dictation, live = Date()
        queue.async {
            guard id == current, pendingStart != nil else { return }
            awaitSwitch(id, live: live)
        }
    }

    /// On `queue`: check the headset's output until it has switched, then play.
    private static func awaitSwitch(_ id: Int, live: Date) {
        guard id == current, let pending = pendingStart else { return }
        let output = AudioDevices.systemOutput()
        let rateNow = output.map(AudioDevices.nominalRate(of:)) ?? 0
        let waited = Int(Date().timeIntervalSince(live) * 1000)
        switch afterMicrophone(rateAtKey: record.situation.outputRate, rateNow: rateNow, waitedMs: waited) {
        case .wait:
            queue.asyncAfter(deadline: .now() + .milliseconds(30)) { awaitSwitch(id, live: live) }
        case .play(let afterMs):
            record.waitedForSwitchMs = waited
            queue.asyncAfter(deadline: .now() + .milliseconds(afterMs)) {
                guard id == current, pendingStart != nil else { return }
                pendingStart = nil
                playStart(pending.name, pending.volume)
            }
        }
    }

    /// On `queue`.
    private static func playStart(_ name: String, _ volume: Float) {
        record.startPlayedMs = Int(Date().timeIntervalSince(keyAt) * 1000)
        record.rateAtStartSound = AudioDevices.systemOutput().map(AudioDevices.nominalRate(of:)) ?? 0
        record.startResult = playNow(name, volume)
    }

    /// Dictation thrown away (Escape, or the microphone never came up): no
    /// stop sound, and no start sound left waiting.
    static func cancel(mic: AudioRecorder.MicTimings? = nil) {
        let id = dictation, at = Date()
        queue.async {
            guard id == current else { return }
            if pendingStart != nil {
                pendingStart = nil
                record.startDropped = "cancelled first"
            }
            record.stop = "cancelled"
            record.stopMs = Int(at.timeIntervalSince(keyAt) * 1000)
            finish(mic: mic)
        }
    }

    /// On `queue`: stop watching the output and log the dictation's line.
    private static func finish(mic: AudioRecorder.MicTimings?) {
        let changes = watch?.finish() ?? "none"
        watch = nil
        write(line(record, mic: mic, outputChanges: changes), for: current)
    }

    /// Logs the line, and keeps it for the report unless a later
    /// dictation's line is already there (a stop sound held up behind it).
    private static func write(_ text: String, for id: Int) {
        lastLineLock.withLock {
            guard id >= lastLineId else { return }
            lastLineId = id
            lastLineValue = text
        }
        Log.info(text)
    }

    /// The newest dictation started, readable off the main thread.
    private static let latestLock = NSLock()
    private static var latest = 0

    /// Dictation stopped. `mic` is how the microphone came up, for the log.
    static func stop(mic: AudioRecorder.MicTimings? = nil) {
        let prefs = Preferences.shared
        let id = dictation, at = Date()
        let enabled = prefs.soundsEnabled
        let name = prefs.stopSound, volume = Float(prefs.soundVolume)
        queue.async {
            guard id == current else { return }
            if pendingStart != nil {
                // Released before the microphone came up: no start sound after the stop.
                pendingStart = nil
                record.startDropped = "released first"
            }
            record.stop = enabled ? name : "off"
            record.stopMs = Int(at.timeIntervalSince(keyAt) * 1000)
            guard enabled else { return finish(mic: mic) }
            // Its own queue: starting it can wait seconds for a headset
            // coming out of call mode, and on `queue` that held up the next
            // dictation's start sound (a tester's played 2 s late, or never).
            let changes = watch?.finish() ?? "none"
            watch = nil
            var done = record
            stopQueue.async {
                // Held up so long that another dictation has started: a stop
                // sound now would land in the middle of it.
                if latestLock.withLock({ latest }) != id {
                    done.stopResult = "skipped, a newer dictation had started"
                } else {
                    done.stopResult = playNow(name, volume)
                }
                write(line(done, mic: mic, outputChanges: changes), for: id)
            }
        }
    }

    private static let lastLineLock = NSLock()
    private static var lastLineValue: String?
    private static var lastLineId = 0
    /// The last dictation's sound line, for the problem report.
    static var lastLine: String? { lastLineLock.withLock { lastLineValue } }

    /// When the start sound would go if a dictation started now, and why,
    /// for the problem report. Reads Core Audio: not for the main thread
    /// mid-dictation.
    static func timingNow() -> String {
        var s = Situation(micAlreadyOpen: AudioRecorder.lender != nil)
        var parts: [String] = []
        if let output = AudioDevices.systemOutput() {
            s.outputBluetooth = AudioDevices.isBluetooth(output)
            s.outputRate = AudioDevices.nominalRate(of: output)
            s.outputUID = AudioDevices.uid(of: output)
            parts.append("output \(AudioDevices.transportCode(of: output)) \(Int(s.outputRate)) Hz")
        }
        if let input = AudioDevices.chosenInput() {
            s.inputBluetooth = AudioDevices.isBluetooth(input)
            s.inputUID = AudioDevices.uid(of: input)
            parts.append("input \(AudioDevices.transportCode(of: input))\(s.outputBluetooth && s.inputBluetooth ? (sameDevice(s.outputUID, s.inputUID) ? ", same device" : ", other device") : "")")
        }
        let when = startTiming(s) == .now ? "with the key" : "once the microphone is live and the headset has switched"
        return "\(when) (\(parts.joined(separator: ", ")))"
    }

    /// The log line for one dictation. Numbers, transports and the system
    /// sounds' own names only: never a device's name.
    static func line(_ r: Record, mic: AudioRecorder.MicTimings?, outputChanges: String) -> String {
        func ms(_ v: Int?) -> String { v.map { "\($0) ms" } ?? "never" }
        let s = r.situation
        var start = "start \(r.start)"
        if r.start != "off", r.start != none {
            if let played = r.startPlayedMs {
                start += " at \(played) ms (\(r.timing.rawValue)"
                if let waited = r.waitedForSwitchMs { start += ", waited \(waited) ms after the mic" }
                start += ", output \(Int(r.rateAtStartSound)) Hz, \(r.startResult))"
            } else {
                start += " not played (\(r.startDropped ?? (r.timing == .afterSwitch ? "mic never live" : "?")))"
            }
        }
        let stop: String
        switch r.stop {
        case "off", none: stop = "stop \(r.stop)"
        case "cancelled": stop = "cancelled at \(ms(r.stopMs))"
        default: stop = "stop \(r.stop) at \(ms(r.stopMs)) (\(r.stopResult))"
        }
        let output = "output \(r.outputTransport) \(Int(s.outputRate)) Hz"
        let same = s.outputBluetooth && s.inputBluetooth ? (sameDevice(s.outputUID, s.inputUID) ? ", same device" : ", other device") : ""
        var input = "input \(r.inputTransport)\(same)"
        if let mic {
            if mic.borrowed { input += " from the meeting" }
            if let rate = mic.rate { input += " \(rate) Hz" }
            input += ", first buffer \(ms(mic.firstBufferMs)), live \(ms(mic.liveMs))"
        }
        return "Dictation sounds: \(start); \(stop); \(output), changes \(outputChanges); \(input)"
    }

    // MARK: - Playing

    /// Plays a sound by name whether or not sounds are on, so a picker can
    /// let you hear a choice.
    static func play(_ name: String) {
        guard name != none else { return }
        let volume = Float(Preferences.shared.soundVolume)
        queue.async { _ = playNow(name, volume) }
    }

    /// Sounds still playing, kept so they aren't released mid-sound. Played
    /// from two queues, so behind a lock.
    private static var playing: [NSSound] = []
    private static let playingLock = NSLock()

    /// On `queue`, never the main thread: starting a sound waits for the
    /// output device, and AirPods take a second or two to come back from
    /// their call mode when the microphone closes; played inline, the stop
    /// sound held up the text by that long. Returns what happened, for the log.
    @discardableResult
    private static func playNow(_ name: String, _ volume: Float) -> String {
        guard name != none else { return "none" }
        // `NSSound(named:)` hands out one shared object per name: a copy, so
        // a preview or the other end's sound can't stop this one.
        guard let sound = NSSound(named: name)?.copy() as? NSSound else { return "not found" }
        sound.volume = volume
        playingLock.withLock { playing.removeAll { !$0.isPlaying } }
        let began = Date()
        let ok = sound.play()
        if ok { playingLock.withLock { playing.append(sound) } }
        let took = Int(Date().timeIntervalSince(began) * 1000)
        return "\(ok ? "playing" : "refused"), \(Int(sound.duration * 1000)) ms long, play took \(took) ms"
    }

    private static let queue = DispatchQueue(label: "com.fnspeak.sounds", qos: .userInitiated)
    private static let stopQueue = DispatchQueue(label: "com.fnspeak.sounds.stop", qos: .userInitiated)

    /// Whether each sound in the pickers can be found, for the problem
    /// report: name, then its length in ms or "missing".
    static func availability() -> [(name: String, ms: Int?)] {
        choices.map { name in (name, NSSound(named: name).map { Int($0.duration * 1000) }) }
    }
}

/// Watches the output device during one dictation: the system picking
/// another output, or this one changing rate (a headset switching mode).
/// Only for the log. Lives on the sounds queue.
final class OutputWatch {
    private let device: AudioDeviceID
    private let since: Date
    /// Listeners come off with the queue they went on with.
    private let queue: DispatchQueue
    private var events: [String] = []
    private var rateListener: AudioObjectPropertyListenerBlock?
    private var defaultListener: AudioObjectPropertyListenerBlock?
    private var lastRate: Double

    init(device: AudioDeviceID, since: Date, queue: DispatchQueue) {
        self.device = device
        self.since = since
        self.queue = queue
        lastRate = AudioDevices.nominalRate(of: device)
        let rate: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.rateChanged() }
        var rateAddr = Self.address(kAudioDevicePropertyNominalSampleRate)
        if AudioObjectAddPropertyListenerBlock(device, &rateAddr, queue, rate) == noErr { rateListener = rate }
        let output: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.note("output device changed") }
        var outAddr = Self.address(kAudioHardwarePropertyDefaultOutputDevice)
        if AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &outAddr, queue, output) == noErr { defaultListener = output }
    }

    private static func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }

    private func rateChanged() {
        let rate = AudioDevices.nominalRate(of: device)
        note("rate \(Int(lastRate)) to \(Int(rate)) Hz")
        lastRate = rate
    }

    private func note(_ what: String) {
        guard events.count < 6 else { return }
        events.append("\(what) at \(Int(Date().timeIntervalSince(since) * 1000)) ms")
    }

    /// Stop listening and say what changed.
    func finish() -> String {
        stop()
        return events.isEmpty ? "none" : events.joined(separator: ", ")
    }

    func stop() {
        if let rateListener {
            var addr = Self.address(kAudioDevicePropertyNominalSampleRate)
            AudioObjectRemovePropertyListenerBlock(device, &addr, queue, rateListener)
        }
        if let defaultListener {
            var addr = Self.address(kAudioHardwarePropertyDefaultOutputDevice)
            AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &addr, queue, defaultListener)
        }
        rateListener = nil
        defaultListener = nil
    }
}
