// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import ObjCGuard

/// Captures the microphone as 16 kHz mono Float32, the format every speech
/// engine in the core expects. Audio is kept in memory only here; what
/// becomes of it after `stop()` is up to `DictationSafetyNet`.
///
/// `start()` and `stop()` are called on the main thread and return at once.
/// Everything that touches the audio engine happens on a queue of its own:
/// opening a microphone can take seconds while a device connects or changes
/// mode (AirPods), and none of that may hold up the app.
final class AudioRecorder {
    /// How much new audio to collect before handing it to `onChunk` (250 ms).
    static let chunkSamples = 4_000

    /// Rough input level (0…1) for the overlay, called on the main queue.
    var onLevel: ((Float) -> Void)?
    /// The microphone never came up after `start()`, or went away and didn't
    /// come back. Called on the main queue. The recording has been dropped,
    /// unless `isRecording` says some was made: `stop()` returns that.
    var onFailure: (() -> Void)?

    /// Set while a meeting has the mic open; dictation then reads from its tap.
    static var lender: MicLender?

    /// Main thread only.
    private(set) var isRecording = false
    /// The recording is near a password: `stop` logs nothing about it.
    /// Set by the app each recording. Main thread.
    var quiet = false
    private var borrowing = false
    private var lastSession = 0

    private let target = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!

    // Guarded by `lock`.
    private let lock = NSLock()
    private var samples: [Float] = []
    /// What's been handed to `onChunk` so far, and the handler itself.
    private var emitted = 0
    private var onChunk: (([Float]) -> Void)?
    /// The recording whose first real audio has been announced (see
    /// `Sounds.microphoneLive`).
    private var announcedSession: Int?
    /// The recording in progress, if any. Audio from any other is dropped.
    private var liveSession: Int?
    /// While `stop` waits for the last words: when the key came up, in host
    /// seconds, and what to signal once audio from then has arrived.
    private var tail: (released: TimeInterval, arrived: DispatchSemaphore)?
    /// Where in `samples` each buffer that said when it was recorded ends.
    private var marks: [(end: TimeInterval, count: Int)] = []
    /// When the key that ends this recording came up, once that's known.
    private var heldFrom: TimeInterval?
    /// When this recording's microphone came up, for the log.
    private var timings = MicTimings()

    /// How the microphone came up for one recording: numbers only.
    struct MicTimings: Equatable {
        /// From the key to the first buffer of any kind, and to the first
        /// that wasn't silence (a headset in call mode sends zeros first).
        var firstBufferMs: Int?
        var liveMs: Int?
        /// The input's rate and transport (blue, bltn, usb…) as opened.
        var rate: Int?
        var transport: String?
        /// Read from a meeting's microphone, which was already open.
        var borrowed = false
    }

    /// The last recording's, set by `stop()`. Main thread.
    private(set) var lastTimings = MicTimings()
    /// The live session was given words from after the key came up in the
    /// last recording, so its text isn't to be used. Set by `stop()`. Main thread.
    private(set) var heardPastRelease = false

    // Written as audio arrives, read for the log and the silence check.
    private var startedAt = Date()
    private var heardAudio = false
    /// Loudest level since the recording began. Guarded by `lock`.
    private var peak: Float = 0

    // Only touched on `work`.
    private let work = DispatchQueue(label: "com.fnspeak.audio", qos: .userInitiated)
    /// Made new every time the microphone is opened. An engine keeps the
    /// device and format it first saw, so one left over from before AirPods
    /// connected goes on recording the built-in mic, or fails outright.
    private var engine: AVAudioEngine?
    private var configObserver: NSObjectProtocol?

    /// An engine built ahead of the next recording, with its input node
    /// already made, for the microphone the system was using at the time.
    /// Building one takes about a tenth of a second, and that tenth used to
    /// come off the front of every dictation: the first word of a short
    /// phrase. It isn't started, so the microphone stays off until a key is
    /// pressed. That holds for Bluetooth too: with one waiting, AirPods stay
    /// in their music mode and the microphone doesn't show as in use.
    private var spare: (engine: AVAudioEngine, device: AudioDeviceID)?
    private var prefsWatch: NSObjectProtocol?

    /// One per opening of the microphone: which recording it feeds, its
    /// converter, and whether it has delivered anything but silence.
    private final class Tap {
        let session: Int
        var converter: AVAudioConverter?
        /// A live microphone always has a noise floor; all zeros means the
        /// device isn't really connected yet.
        var sawSignal = false
        init(session: Int) { self.session = session }
    }

    /// The tap on the engine now. A check scheduled for an earlier one finds
    /// it has been replaced and stands down, so two checks can never take
    /// turns reopening the microphone under each other.
    private var currentTap: Tap?
    #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
    /// The WAV playing in place of the microphone. Audio queue only.
    private var testPlayer: TestAudioInput.Player?
    #endif

    /// The microphone this recording is on. A dictation stays on one
    /// microphone from start to finish: following the system's choice as it
    /// changes (AirPods going in mid-sentence) means a gap while the new one
    /// wakes up, and the speech model fills gaps with nonsense.
    private var pinned: (session: Int, device: AudioDeviceID)?

    init() {
        // A Bluetooth microphone changes the input format as it wakes up
        // (AirPods drop to their call mode), and the engine stops itself when
        // that happens. Pick the recording back up instead of going deaf.
        //
        // This arrives on the engine's own queue and must not be made to
        // wait. Asking for it on the main queue makes the engine block until
        // the main thread is free, while the main thread may be waiting on
        // that very engine to shut down: the app froze that way.
        configObserver = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: nil, queue: nil
        ) { [weak self] note in
            let source = note.object as AnyObject?
            self?.work.async { self?.inputChanged(source) }
        }
        work.async { self.prepareSpare() }
        // A different microphone picked in settings: the waiting engine is
        // for the old one.
        prefsWatch = NotificationCenter.default.addObserver(forName: UserDefaults.didChangeNotification, object: nil, queue: nil) { [weak self] _ in
            self?.work.async {
                guard let self, let spare = self.spare, spare.device != AudioDevices.chosenInput() else { return }
                self.spare = nil
                self.prepareSpare()
            }
        }
    }

    /// Build the spare engine again, after something (the Mac sleeping) that
    /// may have left the one waiting unusable.
    func renewSpare() {
        work.async {
            guard self.engine == nil, self.lock.withLock({ self.liveSession == nil }) else { return }
            self.spare = nil
            self.prepareSpare()
        }
    }

    /// Build the engine for the next recording: on the microphone picked in
    /// settings, or the system's.
    private func prepareSpare() {
        guard spare == nil, Self.hasPermission, let device = AudioDevices.chosenInput() else { return }
        let engine = AVAudioEngine()
        var ready = false
        _ = FNSCatch {
            // A new engine is on the system's microphone; point it at the
            // chosen one if that's another.
            // If the switch is refused the engine stays on the system's
            // microphone: not a spare for this one.
            if device != AudioDevices.systemInput(), !AudioDevices.apply(device: device, to: engine) { return }
            ready = engine.inputNode.inputFormat(forBus: 0).sampleRate > 0
        }
        if ready { spare = (engine, device) }
    }

    /// The spare engine, if it was built for the microphone this recording
    /// is on and that one is still connected; otherwise it's out of date.
    private func takeSpare(for session: Int) -> AVAudioEngine? {
        guard let held = spare else { return nil }
        spare = nil
        let wanted = pinned?.session == session ? pinned?.device : AudioDevices.chosenInput()
        return held.device == wanted && AudioDevices.isAlive(held.device) ? held.engine : nil
    }

    deinit {
        if let configObserver { NotificationCenter.default.removeObserver(configObserver) }
        if let prefsWatch { NotificationCenter.default.removeObserver(prefsWatch) }
    }

    static func requestPermission(_ completion: @escaping (Bool) -> Void) {
        AVCaptureDevice.requestAccess(for: .audio) { granted in
            DispatchQueue.main.async { completion(granted) }
        }
    }

    static var hasPermission: Bool {
        AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
    }

    /// Developer builds on a stand-in run: a WAV file stands in for the
    /// microphone (`TestAudioInput`), which then needs no permission.
    /// Always false in the customer and tester builds.
    static var usesTestAudio: Bool {
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        return TestAudioInput.isActive
        #else
        return false
        #endif
    }

    // MARK: - Main thread

    /// Start recording. `onChunk` gets the audio as it arrives, about every
    /// 250 ms and once more with the rest on `stop()`, in order. It's called
    /// on the audio thread, so it should only hand the samples off.
    ///
    /// Returns before the microphone is open. If it never opens, `onFailure`
    /// says so.
    func start(onChunk: (([Float]) -> Void)? = nil) throws {
        guard !isRecording else { return }
        lastSession += 1
        let session = lastSession
        startedAt = Date()
        heardAudio = false
        lock.withLock {
            peak = 0
            samples.removeAll()
            marks.removeAll()
            heldFrom = nil
            emitted = 0
            self.onChunk = onChunk
            liveSession = session
            timings = MicTimings(borrowed: Self.lender != nil)
        }
        isRecording = true
        if let lender = Self.lender {
            let tap = Tap(session: session)
            lender.lend { [weak self] in self?.append($0, tap, end: $1) }
            borrowing = true
            return
        }
        work.async { self.open(session, attempt: 1) }
    }

    /// Send the running recording's audio to `handler`: all of it so far, in
    /// one piece, then the rest as `start(onChunk:)` would. For a handler
    /// that takes a while to make, so the microphone needn't wait for it.
    func feed(_ handler: @escaping ([Float]) -> Void) {
        lock.withLock {
            guard liveSession != nil else { return }
            onChunk = handler
            emitted = 0
            emitChunk(force: false)
        }
    }

    /// Keep what was recorded after `moment` (host seconds) from the live
    /// session: the key has come up, though `stop` is yet to be called. Nil
    /// when it turns out the recording goes on. Any thread.
    func hold(from moment: TimeInterval?) {
        lock.withLock { heldFrom = liveSession == nil ? nil : moment }
    }

    /// The key that ends this recording has come up already.
    var isHeld: Bool { lock.withLock { heldFrom != nil } }

    /// Longest `stop(releasedAt:)` waits for the last words, counted from
    /// the release. The system hands audio over about 100 ms at a time
    /// whatever the tap asks for.
    static let tailWait: TimeInterval = 0.12

    /// Stop and return what was recorded since `start()`. `releasedAt`: when
    /// the key that ended it went, in host seconds. The recording is then
    /// cut there, after waiting, up to `tailWait`, for what was said just
    /// before and is still inside the audio system. Without one it ends now.
    @discardableResult
    func stop(releasedAt: TimeInterval? = nil) -> [Float] {
        guard isRecording else { return [] }
        let released = releasedAt.map(Self.plausible)
        if let released { awaitTail(released) }
        isRecording = false
        let (audio, loudest): ([Float], Float) = lock.withLock {
            liveSession = nil
            lastTimings = timings
            if let released { heldFrom = released }
            samples.removeLast(samples.count - keptCount())
            // Buffers come 100 ms at a time, so a little over is ordinary.
            heardPastRelease = emitted > samples.count + 1_600
            emitChunk(force: true)
            onChunk = nil
            // Hand the recording over rather than keep a copy until the next one.
            let audio = samples
            samples = []
            return (audio, peak)
        }
        if !quiet { Log.debug("Recording ended after \(Int(Date().timeIntervalSince(startedAt) * 1000)) ms, loudest level \(String(format: "%.2f", loudest))") }
        if borrowing {
            // Info, not debug: dictating mid-meeting is new and worth seeing go wrong.
            if !quiet { Log.info("Dictation during a meeting: \(audio.count * 1000 / 16_000) ms of audio from the meeting's microphone over \(Int(Date().timeIntervalSince(startedAt) * 1000)) ms, loudest \(String(format: "%.2f", loudest))\(Self.lender == nil ? ", meeting had ended" : "")") }
            Self.lender?.endLoan()
            borrowing = false
        } else {
            work.async {
                self.closeInput()
                self.prepareSpare()
            }
        }
        return audio
    }

    /// `time`, unless it can't be when a key was let go: then now.
    private static func plausible(_ time: TimeInterval) -> TimeInterval {
        let now = AVAudioTime.seconds(forHostTime: mach_absolute_time())
        return time <= now && time > now - 60 ? time : now
    }

    /// Wait for the audio up to `released`. The recording carries on
    /// meanwhile, so what arrives is added the usual way. Nothing to wait
    /// for if it's here, if the microphone never came up, or if the meeting
    /// lending it has ended.
    private func awaitTail(_ released: TimeInterval) {
        let left = released + Self.tailWait - AVAudioTime.seconds(forHostTime: mach_absolute_time())
        let arrived = DispatchSemaphore(value: 0)
        let waiting: Bool = lock.withLock {
            heldFrom = released
            guard timings.firstBufferMs != nil, marks.last.map({ $0.end < released }) ?? true else { return false }
            tail = (released, arrived)
            return true
        }
        guard waiting, left > 0, !(borrowing && Self.lender == nil) else { return lock.withLock { tail = nil } }
        let from = Date()
        let inTime = arrived.wait(timeout: .now() + left) == .success
        lock.withLock { tail = nil }
        Log.debug("Waited \(Int(Date().timeIntervalSince(from) * 1000)) ms for the last words\(inTime ? "" : ", and they didn't come")")
    }

    /// How many samples are from before the key came up: all, if it hasn't.
    /// Called with `lock` held.
    private func keptCount() -> Int {
        guard let heldFrom, let at = marks.firstIndex(where: { $0.end > heldFrom }) else { return samples.count }
        let after = Int(((marks[at].end - heldFrom) * target.sampleRate).rounded())
        return max(marks[at].count - after, at > 0 ? marks[at - 1].count : 0)
    }

    /// When a tapped buffer's last frame was recorded, in host seconds;
    /// `when` is its first. Nil if the system didn't say.
    static func end(of buffer: AVAudioPCMBuffer, at when: AVAudioTime) -> TimeInterval? {
        guard when.isHostTimeValid else { return nil }
        return AVAudioTime.seconds(forHostTime: when.hostTime) + Double(buffer.frameLength) / buffer.format.sampleRate
    }

    /// Whether a buffer just delivered reaches the moment the key came up.
    /// One with no time on it counts: it was delivered after.
    static func reachesRelease(bufferEnd: TimeInterval?, released: TimeInterval) -> Bool {
        bufferEnd.map { $0 >= released } ?? true
    }

    private func isLive(_ session: Int) -> Bool {
        lock.withLock { liveSession == session }
    }

    // MARK: - Audio queue

    /// Open the microphone for `session`, trying again for about two seconds
    /// if it isn't ready: one that has just connected, or is switching mode,
    /// often isn't on the first ask.
    private func open(_ session: Int, attempt: Int) {
        guard isLive(session) else { return }
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        if Self.usesTestAudio {
            closeInput()
            let tap = Tap(session: session)
            currentTap = tap
            testPlayer = TestAudioInput.play(on: work) { [weak self] buffer, end in self?.append(buffer, tap, end: end) }
            if testPlayer != nil { return }
            DispatchQueue.main.async { self.fail(session) }
            return
        }
        #endif
        // Choose once per recording; after that only a microphone that has
        // gone away is replaced.
        if pinned?.session != session || !AudioDevices.isAlive(pinned!.device) {
            pinned = AudioDevices.chosenInput().map { (session, $0) }
        }
        do {
            let rate = try openInput(session)
            let ms = Int(Date().timeIntervalSince(startedAt) * 1000)
            let transport = pinned.map { AudioDevices.transportCode(of: $0.device) }
            lock.withLock {
                guard liveSession == session else { return }
                timings.rate = rate
                timings.transport = transport
            }
            let name = pinned.map { AudioDevices.name(of: $0.device) } ?? "default microphone"
            if attempt == 1 {
                Log.debug("Microphone opened in \(ms) ms at \(rate) Hz (\(name))")
            } else {
                Log.info("Microphone opened on try \(attempt), \(ms) ms after the key, at \(rate) Hz (\(name))")
            }
            scheduleSilenceCheck(session, attempt: 1)
        } catch {
            // A microphone that won't open after a few tries: use the Mac's
            // own for this dictation, if that isn't the one already failing.
            if attempt >= 3, let builtIn = fallback() {
                let failing = pinned.map { AudioDevices.name(of: $0.device) } ?? "The microphone"
                Log.info("\(failing) won't open (\(error.localizedDescription)); using \(AudioDevices.name(of: builtIn)) for this dictation")
                pinned = (session, builtIn)
                work.async { self.open(session, attempt: 2) }
                return
            }
            guard attempt < 9 else {
                Log.error("Couldn't open the microphone: \(error.localizedDescription)")
                DispatchQueue.main.async { self.fail(session) }
                return
            }
            if attempt == 1 { Log.info("Microphone not ready (\(error.localizedDescription)); trying again") }
            work.asyncAfter(deadline: .now() + 0.25) { self.open(session, attempt: attempt + 1) }
        }
    }

    /// Main thread: the microphone never opened, or never reopened.
    private func fail(_ session: Int) {
        guard isRecording, lastSession == session else { return }
        if lock.withLock({ samples.count > 4_800 && peak > 0 }) {
            onFailure?()
            return
        }
        isRecording = false
        lock.withLock {
            liveSession = nil
            onChunk = nil
            samples = []
        }
        onFailure?()
    }

    /// How long a freshly opened microphone gets before silence counts
    /// against it. With the Mac's own microphone to fall back on the wait is
    /// short; without one, AirPods get the time they take to change mode,
    /// since reopening sooner only restarts the change.
    private func silencePatience() -> TimeInterval {
        fallback() != nil ? 0.7 : 1.5
    }

    /// Where a failing or silent microphone hands over: the Mac's own, or
    /// else the system's, when this recording is on a different one. The
    /// second covers a stand-in for AirPods (a webcam held by another app)
    /// on a Mac with no microphone of its own: back to the AirPods.
    private func fallback() -> AudioDeviceID? {
        if let builtIn = AudioDevices.builtInInput(), builtIn != pinned?.device { return builtIn }
        if let system = AudioDevices.systemInput(), system != pinned?.device, AudioDevices.isAlive(system) { return system }
        return nil
    }

    private func scheduleSilenceCheck(_ session: Int, attempt: Int) {
        let tap = currentTap
        work.asyncAfter(deadline: .now() + silencePatience()) {
            self.checkForSilence(session, tap: tap, attempt: attempt)
        }
    }

    /// A microphone that opens but only sends zeros is one that's still
    /// connecting (AirPods between music mode and call mode). Finish this
    /// dictation on the Mac's own microphone; the next one gets the other
    /// once it's ready. With no microphone to fall back on, reopen it.
    private func checkForSilence(_ session: Int, tap: Tap?, attempt: Int) {
        // Only for the opening this check was made for.
        guard isLive(session), let tap, tap === currentTap, !tap.sawSignal else { return }
        if let builtIn = fallback() {
            let silent = pinned.map { AudioDevices.name(of: $0.device) } ?? "The microphone"
            Log.info("\(silent) is sending silence; finishing this dictation on \(AudioDevices.name(of: builtIn))")
            pinned = (session, builtIn)
        } else {
            guard attempt <= 4 else {
                Log.error("The microphone stayed silent; giving up on reopening it")
                return
            }
            Log.info("Microphone is sending silence; reopening it (try \(attempt))")
        }
        do {
            _ = try openInput(session)
            scheduleSilenceCheck(session, attempt: attempt + 1)
        } catch {
            work.asyncAfter(deadline: .now() + 0.25) { self.open(session, attempt: 2) }
        }
    }

    private func inputChanged(_ source: AnyObject?) {
        // Only the engine in use now; an old one's news is stale.
        // News from the waiting engine. Pointing it at a chosen microphone
        // is announced this way too, so it only goes if its microphone has.
        if let spare, source === spare.engine, !AudioDevices.isAlive(spare.device) { self.spare = nil }
        guard let engine, source === engine, let session = lock.withLock({ liveSession }) else { return }
        // A real change stops the engine. Pointing a new engine at a chosen
        // microphone is announced the same way, a moment after it has
        // started; answering that one would reopen it for ever.
        guard !engine.isRunning else { return }
        Log.info("Microphone changed format mid-recording, reopening it")
        open(session, attempt: 2)
    }

    private struct NoInput: LocalizedError {
        var errorDescription: String? { "The microphone isn't giving any audio" }
    }

    /// The audio system refused, in the way that used to take the app down.
    private struct AudioFault: LocalizedError {
        let reason: String
        var errorDescription: String? { "The audio system refused: \(reason)" }
    }

    /// Open the microphone as it is right now, tapped in the hardware's own
    /// format, and started. Returns the input's sample rate. Uses the engine
    /// built ahead of time when it still fits, and a new one if that fails.
    private func openInput(_ session: Int) throws -> Int {
        closeInput()
        if let ready = takeSpare(for: session) {
            if let rate = try? start(ready, session, onDevice: true) { return rate }
            closeInput()
        }
        return try start(AVAudioEngine(), session, onDevice: false)
    }

    /// `onDevice`: the engine has already been pointed at this recording's
    /// microphone.
    private func start(_ engine: AVAudioEngine, _ session: Int, onDevice: Bool) throws -> Int {
        self.engine = engine
        let tap = Tap(session: session)
        currentTap = tap
        var failure: Error?
        var rate = 0
        // Every call in here can raise an Objective-C exception while a
        // device is connecting or changing mode. Swift can't catch those, and
        // uncaught they abort the app.
        let raised = FNSCatch {
            // A new engine is already on the system's microphone. It is only
            // pointed elsewhere when this recording is on a different one.
            if !onDevice, let pinned = self.pinned, pinned.session == session, pinned.device != AudioDevices.systemInput() {
                AudioDevices.apply(device: pinned.device, to: engine)
            }
            let input = engine.inputNode
            guard let format = Self.tapFormat(for: input) else {
                failure = NoInput()
                return
            }
            rate = Int(format.sampleRate)
            input.installTap(onBus: 0, bufferSize: 2048, format: format) { [weak self] buffer, when in
                self?.append(buffer, tap, end: Self.end(of: buffer, at: when))
            }
            engine.prepare()
            do { try engine.start() } catch { failure = error }
        }
        if let raised { failure = AudioFault(reason: raised.reason ?? raised.name.rawValue) }
        if let failure {
            closeInput()
            throw failure
        }
        return rate
    }

    /// The format a tap on this input has to ask for: what the hardware is
    /// giving right now. The node's own output format is fixed when the node
    /// is made and goes stale the moment the device changes (AirPods drop to
    /// 16 or 24 kHz in call mode), and a tap in a stale format is refused.
    /// Nil while a device is still switching and reports no format. Read it
    /// right before installing the tap; it can raise like any engine call.
    static func tapFormat(for input: AVAudioInputNode) -> AVAudioFormat? {
        tapFormat(hardware: input.inputFormat(forBus: 0))
    }

    static func tapFormat(hardware: AVAudioFormat?) -> AVAudioFormat? {
        guard let hardware, hardware.sampleRate > 0, hardware.channelCount > 0 else { return nil }
        return AVAudioFormat(standardFormatWithSampleRate: hardware.sampleRate, channels: hardware.channelCount)
    }

    /// Take the tap off, stop the engine and let it go. Never throws, never
    /// raises. The engine is released here, off the main thread: tearing one
    /// down waits on its internal queue, which can be busy for seconds.
    private func closeInput() {
        currentTap = nil
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        testPlayer?.stop()
        testPlayer = nil
        #endif
        guard let old = engine else { return }
        engine = nil
        _ = FNSCatch {
            old.inputNode.removeTap(onBus: 0)
            old.stop()
        }
    }

    // MARK: - Audio thread

    /// Hand new audio to `onChunk`. Called with `lock` held, which keeps the
    /// chunks in order.
    private func emitChunk(force: Bool) {
        let upTo = keptCount()
        guard let onChunk, upTo > emitted, force || upTo - emitted >= Self.chunkSamples else { return }
        onChunk(Array(samples[emitted..<upTo]))
        emitted = upTo
    }

    /// `end`: when the buffer's last frame was recorded, in host seconds.
    private func append(_ buffer: AVAudioPCMBuffer, _ tap: Tap, end: TimeInterval? = nil) {
        guard isLive(tap.session) else { return }
        // Built from the audio that actually arrives, so a format that
        // changed under the tap still converts.
        if tap.converter == nil || tap.converter?.inputFormat != buffer.format {
            tap.converter = AVAudioConverter(from: buffer.format, to: target)
        }
        guard let converter = tap.converter else { return }
        if !heardAudio {
            heardAudio = true
            let ms = Int(Date().timeIntervalSince(startedAt) * 1000)
            lock.withLock { if liveSession == tap.session, timings.firstBufferMs == nil { timings.firstBufferMs = ms } }
            Log.debug("First audio \(ms) ms after the key")
        }
        let ratio = target.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 32
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }

        var consumed = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if consumed {
                status.pointee = .noDataNow
                return nil
            }
            consumed = true
            status.pointee = .haveData
            return buffer
        }
        guard error == nil, let data = out.floatChannelData?[0] else { return }
        let chunk = Array(UnsafeBufferPointer(start: data, count: Int(out.frameLength)))
        let rms = sqrt(chunk.reduce(0) { $0 + $1 * $1 } / Float(max(chunk.count, 1)))
        let level = min(1, rms * 12)
        let kept: Bool = lock.withLock {
            // The recording may have ended while this buffer was converting.
            guard liveSession == tap.session else { return false }
            samples.append(contentsOf: chunk)
            if let end { marks.append((end, samples.count)) }
            emitChunk(force: false)
            peak = max(peak, level)
            if let tail, Self.reachesRelease(bufferEnd: end, released: tail.released) {
                self.tail = nil
                tail.arrived.signal()
            }
            return true
        }
        guard kept else { return }

        if rms > 0.000_01 {
            tap.sawSignal = true
            // The first real audio of this recording: the microphone, and a
            // headset's switch to its call mode, are done. Now the start
            // sound can be heard.
            let ms = Int(Date().timeIntervalSince(startedAt) * 1000)
            let first: Bool = lock.withLock {
                guard announcedSession != tap.session, liveSession == tap.session else { return false }
                announcedSession = tap.session
                timings.liveMs = ms
                return true
            }
            if first {
                Log.debug("Microphone live \(ms) ms after the key")
                DispatchQueue.main.async { Sounds.microphoneLive() }
            }
        }
        DispatchQueue.main.async { self.onLevel?(level) }
    }
}
