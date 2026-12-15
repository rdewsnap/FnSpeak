// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import CoreAudio
import ObjCGuard
import CoreMedia
import ScreenCaptureKit

/// Has the microphone open and can lend its input to dictation, so a
/// dictation during a meeting doesn't open a second capture of the mic.
protocol MicLender: AnyObject {
    /// `handler` gets 16 kHz mono Float32 buffers on an audio thread, each
    /// with when it ends (see `AudioRecorder.end(of:at:)`).
    func lend(_ handler: @escaping (AVAudioPCMBuffer, TimeInterval?) -> Void)
    func endLoan()
}

/// Captures both sides of a call for a meeting: the microphone (with echo
/// cancellation, so the far side doesn't land under "Me") and what the Mac
/// plays (a Core Audio process tap on macOS 14.2 and later, ScreenCaptureKit
/// audio before that). Both come out as 16 kHz mono
/// Float32 and are delivered continuously, silence included, because the
/// core times segments by counting samples per stream.
final class MeetingAudio: NSObject, MicLender {
    enum SystemAudioError: LocalizedError {
        case permissionDenied
        case noDisplay
        case failed(String)

        var errorDescription: String? {
            switch self {
            case .permissionDenied: return "Screen Recording permission is off, so only your microphone is recorded."
            case .noDisplay: return "No display to capture system audio from."
            case .failed(let message): return "System audio unavailable: \(message)"
            }
        }
    }

    static let sampleRate = 16_000.0
    static let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate, channels: 1, interleaved: false)!

    /// Called on audio threads with 16 kHz mono samples.
    var onSamples: ((AudioSource, [Float]) -> Void)?
    /// Rough level (0…1) per stream, on the main queue.
    var onLevel: ((AudioSource, Float) -> Void)?

    private let mic = AVAudioEngine()
    #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
    /// The WAV playing in place of the microphone.
    private var testPlayer: TestAudioInput.Player?
    #endif
    private var micResampler: Resampler?
    private var stream: SCStream?
    private let systemQueue = DispatchQueue(label: "com.fnspeak.meeting.system-audio", qos: .userInitiated)
    private var systemResampler: Resampler?
    /// The running `SystemAudioTap` (typed loosely since it needs macOS 14.2).
    private var tap: AnyObject?
    /// When the tap started, and whether it has delivered anything but zeros.
    private var tapStartedAt: Date?
    private var tapHeardSound = false
    private var tapSilentPosted = false

    private let lock = NSLock()
    private var loan: ((AVAudioPCMBuffer, TimeInterval?) -> Void)?
    private var clocks: [AudioSource: StreamClock] = [:]
    /// Which opening of the mic engine is current, and which one the mic
    /// clock was last lined up for. Guarded by `lock`.
    private var micGeneration = 0
    private var micClockGeneration = 0
    /// Streams that have started; only these are topped up with silence.
    private var active: Set<AudioSource> = []
    private var lastLevel: [AudioSource: Date] = [:]
    /// What each stream has delivered this meeting (not counting padding).
    private var tallies: [AudioSource: LevelTally] = [:]
    private var padTimer: DispatchSourceTimer?
    /// Written on the main thread under `lock`, so system audio that finishes
    /// starting on another thread can tell whether its meeting is still on.
    private(set) var isRunning = false
    /// Which meeting this is, so a late start can't attach to the next one.
    private var run = 0
    private(set) var capturesSystemAudio = false

    /// Whether the far side can really be heard: system audio is on and, for
    /// the tap, it has delivered something that isn't zeros. A denied System
    /// Audio Recording permission gives zeros without an error, which would
    /// read as a far side that has gone quiet while it talks.
    var farSideCanBeHeard: Bool {
        lock.withLock { Self.farSideCanBeHeard(capturing: capturesSystemAudio, usesTap: tap != nil, tapHeardSound: tapHeardSound) }
    }

    static func farSideCanBeHeard(capturing: Bool, usesTap: Bool, tapHeardSound: Bool) -> Bool {
        capturing && (!usesTap || tapHeardSound)
    }

    // MARK: - Start and stop

    /// Starts the microphone. Call `startSystemAudio` afterwards; a meeting
    /// can go on without it.
    func startMic() throws {
        guard !isRunning else { return }
        let start = Date()
        lock.withLock {
            clocks = [.mic: StreamClock(start: start), .system: StreamClock(start: start)]
            active = [.mic]
            lastLevel = [:]
            tallies = [:]
        }

        // Watching before the start, so a change while it starts isn't lost.
        watchConfiguration()
        do {
            try startMicEngine()
        } catch {
            unwatchConfiguration()
            throw error
        }
        lock.withLock {
            isRunning = true
            run += 1
        }
        startPadding()
        watchOutput()
        AudioRecorder.lender = self
        // AirPods can switch to call mode between the start and here, and the
        // news of it was dropped while the meeting wasn't running yet.
        if !mic.isRunning, !AudioRecorder.usesTestAudio { configurationChanged() }
    }

    /// Starts the mic engine as a plain microphone. The system's echo
    /// cancellation stays off: it turns every other app's sound down, the
    /// call included, and puts the Mac's microphone in a voice mode the call
    /// app hears too. The far side the mic picks up from the speakers is
    /// taken out of the transcript afterwards, by comparing each mic line
    /// with what the Mac played.
    private func startMicEngine() throws {
        micRoute = Self.outputKey()
        do {
            try startEngine()
        } catch {
            Log.error("Meeting: microphone didn't start (\(error.localizedDescription))")
            throw error
        }
    }

    private func stopMicEngine() {
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        if let player = testPlayer {
            player.stop()
            testPlayer = nil
            return
        }
        #endif
        mic.inputNode.removeTap(onBus: 0)
        mic.stop()
        try? mic.inputNode.setVoiceProcessingEnabled(false)
        mic.reset()
    }

    // MARK: - Output changes

    private var outputListener: AudioObjectPropertyListenerBlock?
    /// The output whose headphones/speakers switch is being watched.
    private var watchedOutput: AudioDeviceID = 0
    private var sourceListener: AudioObjectPropertyListenerBlock?
    /// The output the mic engine was last started for.
    private var micRoute = ""
    private var configObserver: NSObjectProtocol?
    /// Tries left for the restart in progress, and which restart that is, so
    /// a retry still waiting gives way to a newer change. Main queue only.
    private var configRetries = 0
    private var restartToken = 0

    private static func outputKey() -> String {
        var device = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = address(kAudioHardwarePropertyDefaultOutputDevice)
        _ = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &device)
        let route = OutputRoute.current()
        return "\(device) \(route.transport ?? 0) \(route.dataSource ?? 0)"
    }

    private static func address(_ selector: AudioObjectPropertySelector,
                                _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    /// Plugging in or pulling out headphones stops the engine, so restart
    /// the mic for the new output.
    private func watchOutput() {
        guard outputListener == nil else { return }
        let listener: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.outputChanged() }
        var addr = Self.address(kAudioHardwarePropertyDefaultOutputDevice)
        if AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &addr, .main, listener) == noErr {
            outputListener = listener
        }
        watchDataSource()
    }

    /// Some Macs switch headphones and speakers on the same device.
    private func watchDataSource() {
        unwatchDataSource()
        var device = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = Self.address(kAudioHardwarePropertyDefaultOutputDevice)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &device) == noErr,
              device != 0 else { return }
        let listener: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.outputChanged() }
        var source = Self.address(kAudioDevicePropertyDataSource, kAudioDevicePropertyScopeOutput)
        if AudioObjectAddPropertyListenerBlock(device, &source, .main, listener) == noErr {
            watchedOutput = device
            sourceListener = listener
        }
    }

    private func unwatchDataSource() {
        if let listener = sourceListener {
            var source = Self.address(kAudioDevicePropertyDataSource, kAudioDevicePropertyScopeOutput)
            AudioObjectRemovePropertyListenerBlock(watchedOutput, &source, .main, listener)
        }
        sourceListener = nil
        watchedOutput = 0
    }

    private func unwatchOutput() {
        if let listener = outputListener {
            var addr = Self.address(kAudioHardwarePropertyDefaultOutputDevice)
            AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &addr, .main, listener)
        }
        outputListener = nil
        unwatchDataSource()
    }

    /// The engine stops itself when its input changes format: AirPods
    /// switching to or from call mode, a microphone connected or removed.
    /// Start it again on the new format so the meeting keeps its "Me" side.
    ///
    /// This arrives on the engine's own queue and must not be made to wait
    /// (see AudioRecorder), so the work is handed to the main queue.
    private func watchConfiguration() {
        guard configObserver == nil else { return }
        configRetries = 0
        configObserver = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: mic, queue: nil
        ) { [weak self] _ in
            DispatchQueue.main.async { self?.configurationChanged() }
        }
    }

    private func unwatchConfiguration() {
        if let configObserver { NotificationCenter.default.removeObserver(configObserver) }
        configObserver = nil
    }

    /// On the main queue.
    private func configurationChanged() {
        guard lock.withLock({ isRunning }) else { return }
        // A real change stops the engine. Pointing the engine at the chosen
        // microphone is announced the same way while it keeps running;
        // answering that would reopen it for ever.
        if mic.isRunning || AudioRecorder.usesTestAudio { return }
        Log.info("Meeting: microphone format changed, restarting the microphone")
        restartMic()
    }

    /// On the main queue. A Bluetooth microphone can take a moment to settle
    /// after it switches mode, so a failed restart is tried a few more times.
    private func restartMic(retry: Bool = false) {
        if !retry {
            restartToken += 1
            configRetries = 0
        }
        stopMicEngine()
        do {
            try startMicEngine()
            configRetries = 0
            // Back after giving up: dictation can borrow it again.
            if AudioRecorder.lender == nil { AudioRecorder.lender = self }
        } catch {
            guard configRetries < Self.restartAttempts else {
                Log.error("Meeting: microphone didn't restart (\(error.localizedDescription))")
                configRetries = 0
                // A dictation now opens its own microphone instead of
                // borrowing one that hears nothing.
                if AudioRecorder.lender === self { AudioRecorder.lender = nil }
                return
            }
            configRetries += 1
            let started = lock.withLock { run }
            let token = restartToken
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak self] in
                guard let self, self.restartToken == token,
                      self.lock.withLock({ self.isRunning && self.run == started }) else { return }
                self.restartMic(retry: true)
            }
        }
    }

    static let restartAttempts = 4

    /// On the main queue.
    private func outputChanged() {
        guard lock.withLock({ isRunning }) else { return }
        watchDataSource()
        guard Self.outputKey() != micRoute else { return }
        Log.info("Meeting: sound output changed, restarting the microphone")
        restartMic()
    }

    private func startEngine() throws {
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        if AudioRecorder.usesTestAudio {
            micResampler = Resampler(from: TestAudioInput.format)
            let generation = lock.withLock { () -> Int in
                micGeneration += 1
                return micGeneration
            }
            testPlayer = TestAudioInput.play(on: systemQueue) { [weak self] buffer, end in
                self?.handleMic(buffer, end: end, generation: generation)
            }
            if testPlayer != nil { return }
            throw MicFault(reason: "the test audio couldn't be read")
        }
        #endif
        AudioDevices.apply(selected: Preferences.shared.microphoneId, to: mic)
        let input = mic.inputNode
        // Off is the default, but an engine keeps the mode it was last in.
        try? input.setVoiceProcessingEnabled(false)

        // Each opening of the mic is lined up with the clock on its first
        // chunk; a buffer still in flight from the last one is dropped.
        let generation = lock.withLock { () -> Int in
            micGeneration += 1
            return micGeneration
        }
        // Tapping can raise an Objective-C exception while a microphone is
        // connecting or changing mode; that must fail the start, not the app.
        // The format is what the hardware gives right now, read after the
        // device was picked: AirPods in call mode run at 16 or 24 kHz while
        // the node still reports the format it was made with.
        var switching = false
        let raised = FNSCatch {
            input.removeTap(onBus: 0)
            guard let format = AudioRecorder.tapFormat(for: input) else {
                switching = true
                return
            }
            self.micResampler = Resampler(from: format)
            input.installTap(onBus: 0, bufferSize: 2048, format: format) { [weak self] buffer, when in
                self?.handleMic(buffer, end: AudioRecorder.end(of: buffer, at: when), generation: generation)
            }
            self.mic.prepare()
        }
        do {
            if let raised { throw MicFault(reason: raised.reason ?? raised.name.rawValue) }
            if switching { throw MicFault(reason: "the microphone is still connecting") }
            try mic.start()
        } catch {
            input.removeTap(onBus: 0)
            mic.stop()
            mic.reset()
            try? input.setVoiceProcessingEnabled(false)
            throw error
        }
    }

    private struct MicFault: LocalizedError {
        let reason: String
        var errorDescription: String? { "The audio system refused: \(reason)" }
    }

    /// Starts capturing what the Mac plays: a process tap where available,
    /// which needs System Audio Recording permission, else ScreenCaptureKit,
    /// which needs Screen Recording.
    func startSystemAudio() async throws {
        // A test run plays its clip as the microphone; what this Mac is
        // playing has no place in it.
        if AudioRecorder.usesTestAudio { throw SystemAudioError.failed("not recorded on a test-audio run") }
        if #available(macOS 14.2, *) {
            try startTap()
        } else {
            try await startScreenCaptureAudio()
        }
    }

    @available(macOS 14.2, *)
    private func startTap() throws {
        let started = lock.withLock { run }
        let tap = SystemAudioTap(queue: systemQueue)
        tap.onBuffer = { [weak self] buffer in self?.handleTap(buffer) }
        tap.onFailure = { [weak self] message in self?.systemAudioDied(message) }
        lock.withLock {
            tapHeardSound = false
            tapSilentPosted = false
        }
        do {
            try tap.start()
        } catch {
            throw SystemAudioError.failed(error.localizedDescription)
        }
        // The meeting may have ended while capture was starting. Checked and
        // kept under the lock, so `stop()` either sees this tap or this sees
        // that the meeting is over.
        let kept = lock.withLock { () -> Bool in
            guard isRunning, run == started else { return false }
            self.tap = tap
            capturesSystemAudio = true
            tapStartedAt = Date()
            active.insert(.system)
            return true
        }
        if !kept { tap.stop() }
    }

    private func startScreenCaptureAudio() async throws {
        let started = lock.withLock { run }
        guard CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() else {
            throw SystemAudioError.permissionDenied
        }
        let content: SCShareableContent
        do {
            content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        } catch {
            // Thrown when the permission was revoked or never granted to this build.
            throw SystemAudioError.permissionDenied
        }
        guard let display = content.displays.first else { throw SystemAudioError.noDisplay }

        let filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.excludesCurrentProcessAudio = true
        config.sampleRate = 48_000
        config.channelCount = 2
        // Video can't be switched off; keep it as small and slow as allowed.
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.queueDepth = 3

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        do {
            try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: systemQueue)
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: systemQueue)
            try await stream.startCapture()
        } catch {
            throw SystemAudioError.failed(error.localizedDescription)
        }
        // The meeting may have ended while capture was starting.
        let kept = lock.withLock { () -> Bool in
            guard isRunning, run == started else { return false }
            self.stream = stream
            capturesSystemAudio = true
            active.insert(.system)
            return true
        }
        if !kept { try? await stream.stopCapture() }
    }

    func stop() {
        AudioRecorder.lender = nil
        lock.withLock { loan = nil }
        padTimer?.cancel()
        padTimer = nil
        // Taken under the lock, so system audio still starting either lands
        // here to be stopped or sees the meeting is over and stops itself.
        let (wasRunning, stream, tap) = lock.withLock { () -> (Bool, SCStream?, AnyObject?) in
            let taken = (isRunning, self.stream, self.tap)
            isRunning = false
            self.stream = nil
            self.tap = nil
            tapStartedAt = nil
            return taken
        }
        unwatchOutput()
        unwatchConfiguration()
        if wasRunning { stopMicEngine() }
        stream?.stopCapture { _ in }
        if #available(macOS 14.2, *), let tap = tap as? SystemAudioTap {
            tap.stop()
        }
        // Pad each stream up to now so trailing silence is accounted for.
        flushPadding(force: true)
        if wasRunning {
            let tallies = lock.withLock { self.tallies }
            Log.info("Meeting audio: mic \(tallies[.mic, default: LevelTally()].summary); system \(tallies[.system, default: LevelTally()].summary)")
        }
        lock.withLock {
            active = []
            capturesSystemAudio = false
        }
    }

    // MARK: - MicLender

    func lend(_ handler: @escaping (AVAudioPCMBuffer, TimeInterval?) -> Void) {
        lock.withLock { loan = handler }
    }

    func endLoan() {
        lock.withLock { loan = nil }
    }

    // MARK: - Samples

    private func handleMic(_ buffer: AVAudioPCMBuffer, end: TimeInterval?, generation: Int) {
        let stale = lock.withLock { () -> Bool in
            guard generation == micGeneration else { return true }
            if generation != micClockGeneration {
                micClockGeneration = generation
                clocks[.mic]?.started = false
            }
            return false
        }
        guard !stale, let out = micResampler?.convert(buffer) else { return }
        let borrower = lock.withLock { loan }
        borrower?(out, end)
        // Words dictated mid-meeting are for the app in front, not the call:
        // the meeting hears silence, same length so its timing holds.
        deliver(.mic, Self.meetingSamples(from: out, lentToDictation: borrower != nil))
    }

    /// What the meeting records from a mic buffer: the samples, or zeros of
    /// the same length while dictation has the mic.
    static func meetingSamples(from buffer: AVAudioPCMBuffer, lentToDictation: Bool) -> [Float] {
        // Plain zeros, not a new buffer: there's nothing to fail to allocate,
        // so dictated words can never fall through into the meeting.
        if lentToDictation { return [Float](repeating: 0, count: Int(buffer.frameLength)) }
        guard let data = buffer.floatChannelData?[0] else { return [] }
        return Array(UnsafeBufferPointer(start: data, count: Int(buffer.frameLength)))
    }

    private func handleSystem(_ sampleBuffer: CMSampleBuffer) {
        guard sampleBuffer.isValid, let pcm = Self.pcmBuffer(from: sampleBuffer) else { return }
        if systemResampler == nil || systemResampler?.input != pcm.format {
            systemResampler = Resampler(from: pcm.format)
        }
        guard let out = systemResampler?.convert(pcm) else { return }
        deliver(.system, out)
    }

    private func handleTap(_ buffer: AVAudioPCMBuffer) {
        noteTapSound(buffer)
        if systemResampler == nil || systemResampler?.input != buffer.format {
            systemResampler = Resampler(from: buffer.format)
        }
        guard let out = systemResampler?.convert(buffer) else { return }
        deliver(.system, out)
    }

    /// Clears the silence hint once the tap hears anything that isn't zero.
    private func noteTapSound(_ buffer: AVAudioPCMBuffer) {
        guard !lock.withLock({ tapHeardSound }), Self.hasSound(buffer) else { return }
        let wasSilent = lock.withLock { () -> Bool in
            tapHeardSound = true
            return tapSilentPosted
        }
        Log.info("Meeting: system audio tap is hearing sound")
        if wasSilent {
            DispatchQueue.main.async { NotificationCenter.default.post(name: MeetingAudio.systemAudioHeard, object: self) }
        }
    }

    /// A denied System Audio Recording permission gives all-zero buffers and
    /// no error, so after about 10 seconds of pure zeros say so once. Nothing
    /// playing looks the same, so this is a hint and capture keeps going.
    private func checkTapSilence() {
        let due = lock.withLock { () -> Bool in
            guard let start = tapStartedAt, !tapHeardSound, !tapSilentPosted,
                  Date().timeIntervalSince(start) >= 10 else { return false }
            tapSilentPosted = true
            return true
        }
        guard due else { return }
        Log.info("Meeting: system audio tap has heard only silence so far")
        DispatchQueue.main.async { NotificationCenter.default.post(name: MeetingAudio.systemAudioSilent, object: self) }
    }

    private static func hasSound(_ buffer: AVAudioPCMBuffer) -> Bool {
        let list = UnsafeMutableAudioBufferListPointer(buffer.mutableAudioBufferList)
        let isFloat = buffer.format.commonFormat == .pcmFormatFloat32
        for audio in list {
            guard let data = audio.mData else { continue }
            if isFloat {
                let samples = UnsafeBufferPointer(
                    start: data.assumingMemoryBound(to: Float.self), count: Int(audio.mDataByteSize) / MemoryLayout<Float>.size)
                if samples.contains(where: { $0 != 0 }) { return true }
            } else {
                let bytes = UnsafeRawBufferPointer(start: data, count: Int(audio.mDataByteSize))
                if bytes.contains(where: { $0 != 0 }) { return true }
            }
        }
        return false
    }

    private func deliver(_ source: AudioSource, _ buffer: AVAudioPCMBuffer) {
        guard let data = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return }
        deliver(source, Array(UnsafeBufferPointer(start: data, count: Int(buffer.frameLength))))
    }

    private func deliver(_ source: AudioSource, _ chunk: [Float]) {
        guard !chunk.isEmpty else { return }
        // A gap (the stream paused, or nothing was playing) becomes silence first.
        let (gap, first) = lock.withLock { () -> (Int, Bool) in
            guard var clock = clocks[source] else { return (0, false) }
            let first = !clock.started
            let gap = clock.feed(chunk.count)
            clocks[source] = clock
            return (gap, first)
        }
        if first {
            // Numbers only. Lining the streams up is what the echo check relies on.
            Log.info("Meeting: \(source == .mic ? "microphone" : "system audio") audio began; \(gap * 1000 / Int(Self.sampleRate)) ms of silence put before it to keep it in time")
        }
        if gap > 0 { onSamples?(source, [Float](repeating: 0, count: gap)) }
        onSamples?(source, chunk)
        lock.withLock { tallies[source, default: LevelTally()].add(chunk) }
        reportLevel(source, chunk)
    }

    private func reportLevel(_ source: AudioSource, _ chunk: [Float]) {
        let now = Date()
        let due = lock.withLock { () -> Bool in
            if let last = lastLevel[source], now.timeIntervalSince(last) < 0.05 { return false }
            lastLevel[source] = now
            return true
        }
        guard due else { return }
        let rms = sqrt(chunk.reduce(0) { $0 + $1 * $1 } / Float(max(chunk.count, 1)))
        let level = min(1, rms * 12)
        DispatchQueue.main.async { self.onLevel?(source, level) }
    }

    /// Streams that go quiet (ScreenCaptureKit sends nothing while nothing
    /// plays) are topped up with silence so their clocks keep up.
    private func startPadding() {
        let timer = DispatchSource.makeTimerSource(queue: systemQueue)
        timer.schedule(deadline: .now() + 1, repeating: 0.5)
        timer.setEventHandler { [weak self] in
            self?.flushPadding(force: false)
            self?.checkTapSilence()
        }
        timer.resume()
        padTimer = timer
    }

    private func flushPadding(force: Bool) {
        for source in [AudioSource.mic, .system] {
            let gap = lock.withLock { () -> Int in
                guard active.contains(source), var clock = clocks[source] else { return 0 }
                let gap = force ? clock.behind : clock.stalledGap
                clock.fed += gap
                clocks[source] = clock
                return gap
            }
            if gap > 0 { onSamples?(source, [Float](repeating: 0, count: gap)) }
            if gap > 0, !force { DispatchQueue.main.async { self.onLevel?(source, 0) } }
        }
    }

    private static func pcmBuffer(from sampleBuffer: CMSampleBuffer) -> AVAudioPCMBuffer? {
        guard let description = sampleBuffer.formatDescription else { return nil }
        let format = AVAudioFormat(cmAudioFormatDescription: description)
        let frames = AVAudioFrameCount(sampleBuffer.numSamples)
        guard frames > 0, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return nil }
        buffer.frameLength = frames
        let status = CMSampleBufferCopyPCMDataIntoAudioBufferList(
            sampleBuffer, at: 0, frameCount: Int32(frames), into: buffer.mutableAudioBufferList)
        return status == noErr ? buffer : nil
    }

    /// The bundle ids of the processes with audio running, in or out (or only
    /// in, from a microphone), for telling whether an app is in a call. Reads Core Audio's
    /// process list; nil where it can't (before macOS 14.2) or fails.
    static func bundleIdsUsingAudio(inputOnly: Bool = false) -> Set<String>? {
        guard #available(macOS 14.2, *) else { return nil }
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyProcessObjectList,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        var size = UInt32(0)
        let system = AudioObjectID(kAudioObjectSystemObject)
        guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &size) == noErr else { return nil }
        var processes = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(system, &address, 0, nil, &size, &processes) == noErr else { return nil }

        func flag(_ process: AudioObjectID, _ selector: AudioObjectPropertySelector) -> Bool {
            var address = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                                     mElement: kAudioObjectPropertyElementMain)
            var value = UInt32(0)
            var size = UInt32(MemoryLayout<UInt32>.size)
            return AudioObjectGetPropertyData(process, &address, 0, nil, &size, &value) == noErr && value != 0
        }
        var ids = Set<String>()
        for process in processes where flag(process, kAudioProcessPropertyIsRunningInput)
            || (!inputOnly && flag(process, kAudioProcessPropertyIsRunningOutput)) {
            var address = AudioObjectPropertyAddress(mSelector: kAudioProcessPropertyBundleID, mScope: kAudioObjectPropertyScopeGlobal,
                                                     mElement: kAudioObjectPropertyElementMain)
            var name: Unmanaged<CFString>?
            var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
            guard AudioObjectGetPropertyData(process, &address, 0, nil, &size, &name) == noErr, let name else { continue }
            ids.insert(name.takeRetainedValue() as String)
        }
        return ids
    }

    /// Whether some app is capturing from the default input device.
    static var micInUseSomewhere: Bool {
        var device = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultInputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &device) == noErr,
              device != 0 else { return false }
        var running = UInt32(0)
        size = UInt32(MemoryLayout<UInt32>.size)
        address.mSelector = kAudioDevicePropertyDeviceIsRunningSomewhere
        guard AudioObjectGetPropertyData(device, &address, 0, nil, &size, &running) == noErr else { return false }
        return running != 0
    }
}

extension MeetingAudio: SCStreamOutput, SCStreamDelegate {
    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio else { return }
        handleSystem(sampleBuffer)
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        systemAudioDied(error.localizedDescription)
    }

    fileprivate func systemAudioDied(_ reason: String) {
        Log.error("Meeting: system audio stopped (\(reason))")
        lock.withLock { tapStartedAt = nil }
        DispatchQueue.main.async {
            self.capturesSystemAudio = false
            NotificationCenter.default.post(name: MeetingAudio.systemAudioStopped, object: self)
        }
    }

    static let systemAudioStopped = Notification.Name("MeetingAudioSystemAudioStopped")
    /// The tap has run for about 10 seconds and heard only zeros: either
    /// nothing is playing or System Audio Recording permission is off.
    static let systemAudioSilent = Notification.Name("MeetingAudioSystemAudioSilent")
    /// The tap heard sound after `systemAudioSilent` was posted.
    static let systemAudioHeard = Notification.Name("MeetingAudioSystemAudioHeard")
}

/// How much a stream delivered and how loud it was, at 16 kHz. Speech
/// quieter than the core's speech floor (RMS 0.006) is never transcribed.
struct LevelTally: Equatable {
    static let speechFloor: Float = 0.006
    private(set) var samples = 0
    private(set) var loudSamples = 0
    private(set) var loudest: Float = 0

    mutating func add(_ chunk: [Float]) {
        guard !chunk.isEmpty else { return }
        let rms = sqrt(chunk.reduce(0) { $0 + $1 * $1 } / Float(chunk.count))
        samples += chunk.count
        if rms > Self.speechFloor { loudSamples += chunk.count }
        loudest = max(loudest, rms)
    }

    var summary: String {
        guard samples > 0 else { return "nothing" }
        let seconds = samples / Int(MeetingAudio.sampleRate)
        let share = loudSamples * 100 / samples
        return "\(seconds) s, loudest \(String(format: "%.3f", loudest)), \(share)% above the speech floor"
    }
}

/// Samples fed so far against what the wall clock says should have been.
struct StreamClock {
    let start: Date
    var fed = 0
    /// Whether this opening of the stream has delivered yet. Its first
    /// chunk is put where the clock says, however small the gap: a
    /// microphone that took 150 ms to start otherwise ran 150 ms early for
    /// the whole meeting against the far side, outside what the echo check
    /// lines up, and the far side heard by the mic stayed in under "Me".
    var started = false
    /// The gap the first chunk was given, in samples, for the log.
    private(set) var firstGap: Int?

    private func expected(_ now: Date) -> Int { Int(now.timeIntervalSince(start) * MeetingAudio.sampleRate) }

    /// How far behind the clock the stream is.
    var behind: Int { max(0, expected(Date()) - fed) }

    /// Silence to insert before a chunk of `count` samples: whatever lines
    /// up the stream's first chunk, then only when it fell more than half
    /// a second behind (a pause, not jitter).
    func gapBefore(_ count: Int, now: Date = Date()) -> Int {
        let gap = expected(now) - fed - count
        if !started { return max(0, gap) }
        return gap > Int(MeetingAudio.sampleRate / 2) ? gap : 0
    }

    /// Feed a chunk of `count` samples arriving `now`; returns the silence
    /// to put before it.
    mutating func feed(_ count: Int, now: Date = Date()) -> Int {
        let gap = gapBefore(count, now: now)
        if !started { firstGap = gap }
        started = true
        fed += gap + count
        return gap
    }

    /// Silence to add when nothing has arrived for over a second.
    var stalledGap: Int {
        let lag = expected(Date()) - fed
        // Keep a little slack so late-arriving real audio isn't pushed far back.
        return lag > Int(MeetingAudio.sampleRate) ? lag - Int(MeetingAudio.sampleRate / 4) : 0
    }
}

/// Converts any PCM format to 16 kHz mono Float32. Only the first channel is
/// kept: with voice processing on, that's the cleaned-up one, and for system
/// audio the channels are near-identical anyway.
private final class Resampler {
    let input: AVAudioFormat
    private let mono: AVAudioFormat?
    private let converter: AVAudioConverter?

    init(from input: AVAudioFormat) {
        self.input = input
        mono = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: input.sampleRate, channels: 1, interleaved: false)
        converter = mono.flatMap { AVAudioConverter(from: $0, to: MeetingAudio.format) }
    }

    func convert(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        guard let mono, let converter, let channel = firstChannel(of: buffer, as: mono) else { return nil }
        let ratio = MeetingAudio.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 32
        guard let out = AVAudioPCMBuffer(pcmFormat: MeetingAudio.format, frameCapacity: capacity) else { return nil }
        var consumed = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if consumed {
                status.pointee = .noDataNow
                return nil
            }
            consumed = true
            status.pointee = .haveData
            return channel
        }
        return error == nil ? out : nil
    }

    private func firstChannel(of buffer: AVAudioPCMBuffer, as mono: AVAudioFormat) -> AVAudioPCMBuffer? {
        let frames = Int(buffer.frameLength)
        guard frames > 0, let out = AVAudioPCMBuffer(pcmFormat: mono, frameCapacity: buffer.frameLength),
              let dst = out.floatChannelData?[0] else { return nil }
        out.frameLength = buffer.frameLength
        if let src = buffer.floatChannelData {
            let stride = buffer.format.isInterleaved ? Int(buffer.format.channelCount) : 1
            for i in 0..<frames { dst[i] = src[0][i * stride] }
        } else if let src = buffer.int16ChannelData {
            let stride = buffer.format.isInterleaved ? Int(buffer.format.channelCount) : 1
            for i in 0..<frames { dst[i] = Float(src[0][i * stride]) / Float(Int16.max) }
        } else {
            return nil
        }
        return out
    }
}
