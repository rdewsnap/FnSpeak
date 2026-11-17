// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import CoreAudio

/// Captures everything the Mac plays, except FnSpeak itself, with a Core
/// Audio process tap. Unlike ScreenCaptureKit this also hears audio played
/// by system daemons, which is how FaceTime plays a call.
///
/// The tap sits inside a private aggregate device built around the current
/// output device, and the aggregate is rebuilt when the output changes
/// (headphones in or out). Buffers come out in the tap's own format.
@available(macOS 14.2, *)
final class SystemAudioTap {
    struct TapError: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    /// Prefix of our aggregate device's UID, so leftovers can be found.
    static let uidPrefix = "com.fnspeak.system-audio-tap."
    static let deviceName = "FnSpeak System Audio"

    /// Called on `queue` with each buffer. The buffer is a copy and can be kept.
    var onBuffer: ((AVAudioPCMBuffer) -> Void)?
    /// Called once, on an internal queue, if the tap dies and can't be rebuilt.
    var onFailure: ((String) -> Void)?

    private let queue: DispatchQueue
    private let controlQueue = DispatchQueue(label: "com.fnspeak.meeting.system-tap-control", qos: .userInitiated)
    private let lock = NSLock()
    private var tapID = AudioObjectID(kAudioObjectUnknown)
    private var tapUID = ""
    private var deviceID = AudioObjectID(kAudioObjectUnknown)
    private var procID: AudioDeviceIOProcID?
    private var outputUID = ""
    private var listener: AudioObjectPropertyListenerBlock?
    private var running = false

    /// `queue` is where buffers are delivered.
    init(queue: DispatchQueue) {
        self.queue = queue
    }

    deinit { stop() }

    /// Creates the tap and starts reading it. Doesn't prompt by itself: macOS
    /// asks for System Audio Recording the first time audio is read, and a
    /// denial shows up only as silence.
    func start() throws {
        lock.lock()
        defer { lock.unlock() }
        guard !running else { return }
        Self.destroyLeftovers()
        do {
            try makeTap()
            try makeDevice()
        } catch {
            teardownLocked()
            throw error
        }
        running = true
        listenForOutputChanges()
        Log.info("Meeting: system audio tap started on \(outputUID)")
    }

    /// Stops reading and removes the aggregate device and the tap.
    func stop() {
        lock.lock()
        let wasRunning = running
        teardownLocked()
        let listener = self.listener
        self.listener = nil
        lock.unlock()
        // Removed outside the lock: Core Audio may wait for a listener call
        // in flight, and that call takes the lock.
        if let listener {
            var address = Self.defaultOutputAddress
            AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &address, controlQueue, listener)
        }
        if wasRunning { Log.info("Meeting: system audio tap stopped") }
    }

    // MARK: - Building

    private func makeTap() throws {
        let description = CATapDescription(stereoGlobalTapButExcludeProcesses: Self.ownProcessObject().map { [$0] } ?? [])
        description.name = Self.deviceName
        description.uuid = UUID()
        description.isPrivate = true
        description.muteBehavior = .unmuted
        var tap = AudioObjectID(kAudioObjectUnknown)
        let status = AudioHardwareCreateProcessTap(description, &tap)
        guard status == noErr, tap != AudioObjectID(kAudioObjectUnknown) else {
            throw TapError(message: "Couldn't create the audio tap (\(Self.code(status))).")
        }
        tapID = tap
        tapUID = description.uuid.uuidString
    }

    /// Wraps the tap in a private aggregate device on the current output and
    /// starts an IO proc on it.
    private func makeDevice() throws {
        guard let output = Self.defaultOutputUID() else {
            throw TapError(message: "No output device to follow.")
        }
        guard var asbd = Self.tapFormat(tapID), let format = AVAudioFormat(streamDescription: &asbd) else {
            throw TapError(message: "Couldn't read the audio tap's format.")
        }
        let description: [String: Any] = [
            kAudioAggregateDeviceNameKey: Self.deviceName,
            kAudioAggregateDeviceUIDKey: Self.uidPrefix + UUID().uuidString,
            kAudioAggregateDeviceMainSubDeviceKey: output,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceIsStackedKey: false,
            kAudioAggregateDeviceTapAutoStartKey: true,
            kAudioAggregateDeviceSubDeviceListKey: [[kAudioSubDeviceUIDKey: output]],
            kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: tapUID, kAudioSubTapDriftCompensationKey: true]],
        ]
        var device = AudioObjectID(kAudioObjectUnknown)
        var status = AudioHardwareCreateAggregateDevice(description as CFDictionary, &device)
        guard status == noErr, device != AudioObjectID(kAudioObjectUnknown) else {
            throw TapError(message: "Couldn't set up system audio capture (\(Self.code(status))).")
        }
        deviceID = device
        outputUID = output

        // The tap's channels are the last buffers in the input list; any
        // input streams of the output device (a headset mic) come first.
        let tapBuffers = format.isInterleaved ? 1 : Int(format.channelCount)
        let bytesPerFrame = asbd.mBytesPerFrame
        var proc: AudioDeviceIOProcID?
        status = AudioDeviceCreateIOProcIDWithBlock(&proc, device, queue) { [weak self] _, input, _, _, _ in
            guard let self, let handler = self.onBuffer, bytesPerFrame > 0 else { return }
            let list = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input))
            guard list.count >= tapBuffers else { return }
            let first = list.count - tapBuffers
            let frames = list[first].mDataByteSize / bytesPerFrame
            guard frames > 0, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return }
            buffer.frameLength = frames
            let out = UnsafeMutableAudioBufferListPointer(buffer.mutableAudioBufferList)
            for i in 0..<min(tapBuffers, out.count) {
                let src = list[first + i]
                guard let from = src.mData, let to = out[i].mData else { continue }
                memcpy(to, from, Int(min(src.mDataByteSize, out[i].mDataByteSize)))
            }
            handler(buffer)
        }
        guard status == noErr, let proc else {
            throw TapError(message: "Couldn't read system audio (\(Self.code(status))).")
        }
        procID = proc
        status = AudioDeviceStart(device, proc)
        guard status == noErr else {
            throw TapError(message: "Couldn't start system audio capture (\(Self.code(status))).")
        }
    }

    /// Stops the IO proc and destroys the aggregate device, keeping the tap.
    private func teardownDeviceLocked() {
        if let procID, deviceID != AudioObjectID(kAudioObjectUnknown) {
            AudioDeviceStop(deviceID, procID)
            AudioDeviceDestroyIOProcID(deviceID, procID)
        }
        procID = nil
        if deviceID != AudioObjectID(kAudioObjectUnknown) {
            AudioHardwareDestroyAggregateDevice(deviceID)
        }
        deviceID = AudioObjectID(kAudioObjectUnknown)
        outputUID = ""
    }

    /// Removes the device and the tap. The output listener stays until
    /// `stop`, and does nothing once `running` is false.
    private func teardownLocked() {
        teardownDeviceLocked()
        if tapID != AudioObjectID(kAudioObjectUnknown) {
            AudioHardwareDestroyProcessTap(tapID)
        }
        tapID = AudioObjectID(kAudioObjectUnknown)
        tapUID = ""
        running = false
    }

    // MARK: - Output changes

    private func listenForOutputChanges() {
        guard listener == nil else { return }
        let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.outputChanged() }
        var address = Self.defaultOutputAddress
        let status = AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &address, controlQueue, block)
        if status == noErr {
            listener = block
        } else {
            Log.error("Meeting: can't follow output device changes (\(Self.code(status)))")
        }
    }

    /// The default output moved: rebuild the aggregate on the new device so
    /// the meeting keeps its far side.
    private func outputChanged() {
        lock.lock()
        guard running, let output = Self.defaultOutputUID(), output != outputUID else {
            lock.unlock()
            return
        }
        Log.info("Meeting: output device changed to \(output); rebuilding the system audio tap")
        teardownDeviceLocked()
        var failure: String?
        do {
            try makeDevice()
        } catch {
            failure = error.localizedDescription
            teardownLocked()
        }
        lock.unlock()
        if let failure {
            Log.error("Meeting: system audio tap couldn't follow the output device (\(failure))")
            onFailure?(failure)
        }
    }

    // MARK: - Core Audio helpers

    private static var defaultOutputAddress: AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
    }

    /// This app's process object, so the tap leaves out our own sounds.
    private static func ownProcessObject() -> AudioObjectID? {
        var pid = getpid()
        var object = AudioObjectID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        let status = AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject), &address, UInt32(MemoryLayout<pid_t>.size), &pid, &size, &object)
        guard status == noErr, object != AudioObjectID(kAudioObjectUnknown) else { return nil }
        return object
    }

    private static func defaultOutputUID() -> String? {
        var device = AudioObjectID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        var address = defaultOutputAddress
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &device) == noErr,
              device != AudioObjectID(kAudioObjectUnknown) else { return nil }
        return deviceUID(device)
    }

    private static func deviceUID(_ device: AudioObjectID) -> String? {
        var uid: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyDeviceUID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectGetPropertyData(device, &address, 0, nil, &size, &uid) == noErr, let uid else { return nil }
        return uid.takeRetainedValue() as String
    }

    private static func tapFormat(_ tap: AudioObjectID) -> AudioStreamBasicDescription? {
        var asbd = AudioStreamBasicDescription()
        var size = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioTapPropertyFormat,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectGetPropertyData(tap, &address, 0, nil, &size, &asbd) == noErr, asbd.mSampleRate > 0 else { return nil }
        return asbd
    }

    /// Destroys aggregate devices of ours left behind by a crash.
    private static func destroyLeftovers() {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDevices,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        let system = AudioObjectID(kAudioObjectSystemObject)
        var size = UInt32(0)
        guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &size) == noErr, size > 0 else { return }
        var devices = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(system, &address, 0, nil, &size, &devices) == noErr else { return }
        for device in devices {
            guard let uid = deviceUID(device), uid.hasPrefix(uidPrefix) else { continue }
            let status = AudioHardwareDestroyAggregateDevice(device)
            Log.info("Meeting: removed a leftover system audio device (\(code(status)))")
        }
    }

    /// An OSStatus as its four letters when it is one, else the number.
    private static func code(_ status: OSStatus) -> String {
        let n = UInt32(bitPattern: status)
        let bytes = [UInt8(n >> 24 & 0xff), UInt8(n >> 16 & 0xff), UInt8(n >> 8 & 0xff), UInt8(n & 0xff)]
        if bytes.allSatisfy({ $0 >= 0x20 && $0 < 0x7f }), let text = String(bytes: bytes, encoding: .ascii) {
            return "error '\(text)'"
        }
        return "error \(status)"
    }
}
