// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ObjCGuard
import AVFoundation
import CoreAudio

struct AudioInput: Identifiable, Hashable {
    /// The device's unique id, stable across reconnects.
    let id: String
    let name: String
}

enum AudioDevices {
    static func inputs() -> [AudioInput] {
        AVCaptureDevice.DiscoverySession(deviceTypes: [.microphone, .external], mediaType: .audio, position: .unspecified)
            .devices
            .map { AudioInput(id: $0.uniqueID, name: $0.localizedName) }
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    /// Points the engine's input at the chosen microphone. An empty id, or a
    /// microphone that is no longer connected, leaves the system default.
    static func apply(selected uid: String, to engine: AVAudioEngine) {
        guard !uid.isEmpty, var device = deviceID(forUID: uid), let unit = engine.inputNode.audioUnit else { return }
        AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                             &device, UInt32(MemoryLayout<AudioDeviceID>.size))
    }

    // MARK: - Devices by id

    private static func address(_ selector: AudioObjectPropertySelector,
                                scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    private static func number(_ device: AudioObjectID, _ selector: AudioObjectPropertySelector) -> UInt32? {
        var value: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        var addr = address(selector)
        return AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &value) == noErr ? value : nil
    }

    /// The microphone the system is using.
    static func systemInput() -> AudioDeviceID? {
        number(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDefaultInputDevice).flatMap { $0 == 0 ? nil : $0 }
    }

    /// The microphone to record from: the one picked in settings if it's
    /// connected, else whatever the system is using, unless that is the
    /// Bluetooth headset sound is playing on and another microphone is here
    /// (see `headsetStandIn`).
    static func chosenInput() -> AudioDeviceID? {
        let uid = Preferences.shared.microphoneId
        if !uid.isEmpty, let device = deviceID(forUID: uid) { return device }
        guard let system = systemInput() else { return nil }
        guard Preferences.shared.spareHeadsetMic else { return system }
        let candidates = allDevices().filter { $0 != system && hasInput($0) && isAlive($0) }.map(candidate)
        let output = systemOutput().map(candidate)
        guard let stand = headsetStandIn(system: candidate(system), output: output, others: candidates) else { return system }
        noteStandIn(stand.id)
        return stand.id
    }

    /// What `headsetStandIn` needs to know about a device.
    struct Candidate: Equatable {
        let id: AudioDeviceID
        let uid: String
        let transport: UInt32
    }

    /// A Bluetooth headset that is both the system's microphone and where
    /// sound is going drops to call quality while its microphone is open:
    /// music and our own start and stop sounds break up, and the stop sound
    /// waited up to 6 seconds for AirPods to switch back (a tester's report).
    /// With another real microphone here (this Mac's, or one on USB,
    /// Thunderbolt or a display) record from that instead, the Mac's own
    /// first. Nil keeps the system's: nothing else, or not that case.
    static func headsetStandIn(system: Candidate, output: Candidate?, others: [Candidate]) -> Candidate? {
        let bluetooth: Set<UInt32> = [kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE]
        guard bluetooth.contains(system.transport), let output, bluetooth.contains(output.transport),
              Sounds.sameDevice(system.uid, output.uid) else { return nil }
        // Wired and built-in only: not an aggregate, a virtual device, an
        // iPhone over Continuity, AirPlay, or another Bluetooth one.
        let wired: [UInt32] = [kAudioDeviceTransportTypeBuiltIn, kAudioDeviceTransportTypeUSB,
                               kAudioDeviceTransportTypeThunderbolt, kAudioDeviceTransportTypePCI,
                               kAudioDeviceTransportTypeFireWire, kAudioDeviceTransportTypeDisplayPort,
                               kAudioDeviceTransportTypeHDMI]
        for transport in wired {
            if let found = others.first(where: { $0.transport == transport }) { return found }
        }
        return nil
    }

    private static func candidate(_ device: AudioDeviceID) -> Candidate {
        Candidate(id: device, uid: uid(of: device), transport: number(device, kAudioDevicePropertyTransportType) ?? 0)
    }

    private static func allDevices() -> [AudioDeviceID] {
        var addr = address(kAudioHardwarePropertyDevices)
        var size: UInt32 = 0
        let system = AudioObjectID(kAudioObjectSystemObject)
        guard AudioObjectGetPropertyDataSize(system, &addr, 0, nil, &size) == noErr, size > 0 else { return [] }
        var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(system, &addr, 0, nil, &size, &devices) == noErr else { return [] }
        return devices
    }

    private static let standInLock = NSLock()
    private static var lastStandIn: AudioDeviceID?

    /// Logs once each time the stand-in changes. Transport only, no names.
    private static func noteStandIn(_ device: AudioDeviceID) {
        let changed = standInLock.withLock { () -> Bool in
            defer { lastStandIn = device }
            return lastStandIn != device
        }
        if changed {
            Log.info("Microphone: the system's is the Bluetooth headset sound is playing on, so recording from the \(transportCode(of: device)) one to keep the headset out of call mode")
        }
    }

    /// The Mac's own microphone, if it has one.
    static func builtInInput() -> AudioDeviceID? {
        var addr = address(kAudioHardwarePropertyDevices)
        var size: UInt32 = 0
        let system = AudioObjectID(kAudioObjectSystemObject)
        guard AudioObjectGetPropertyDataSize(system, &addr, 0, nil, &size) == noErr, size > 0 else { return nil }
        var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(system, &addr, 0, nil, &size, &devices) == noErr else { return nil }
        return devices.first { number($0, kAudioDevicePropertyTransportType) == kAudioDeviceTransportTypeBuiltIn && hasInput($0) }
    }

    private static func hasInput(_ device: AudioDeviceID) -> Bool {
        var addr = address(kAudioDevicePropertyStreams, scope: kAudioObjectPropertyScopeInput)
        var size: UInt32 = 0
        return AudioObjectGetPropertyDataSize(device, &addr, 0, nil, &size) == noErr && size > 0
    }

    static func isBluetooth(_ device: AudioDeviceID) -> Bool {
        let transport = number(device, kAudioDevicePropertyTransportType)
        return transport == kAudioDeviceTransportTypeBluetooth || transport == kAudioDeviceTransportTypeBluetoothLE
    }

    /// Still connected.
    static func isAlive(_ device: AudioDeviceID) -> Bool {
        number(device, kAudioDevicePropertyDeviceIsAlive) == 1
    }

    /// Where the system is sending sound, our start and stop sounds included.
    static func systemOutput() -> AudioDeviceID? {
        number(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDefaultOutputDevice).flatMap { $0 == 0 ? nil : $0 }
    }

    /// The device's rate as Core Audio has it set now, 0 if it won't say.
    /// A Bluetooth headset's output drops to 16 or 24 kHz in its call mode.
    static func nominalRate(of device: AudioDeviceID) -> Double {
        var rate = Float64(0)
        var size = UInt32(MemoryLayout<Float64>.size)
        var addr = address(kAudioDevicePropertyNominalSampleRate)
        return AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &rate) == noErr ? rate : 0
    }

    /// The device's persistent id. Both halves of a Bluetooth headset share
    /// its address, with ":input" or ":output" after it.
    static func uid(of device: AudioDeviceID) -> String {
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var addr = address(kAudioDevicePropertyDeviceUID)
        guard AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &value) == noErr, let value else { return "" }
        return value.takeRetainedValue() as String
    }

    /// The transport as Core Audio's four letters (blue, bltn, usb, hdmi…),
    /// for the log: says what kind of device without naming it.
    static func transportCode(of device: AudioDeviceID) -> String {
        guard let value = number(device, kAudioDevicePropertyTransportType) else { return "?" }
        return fourCC(value)
    }

    static func fourCC(_ value: UInt32) -> String {
        let bytes = [24, 16, 8, 0].map { UInt8((value >> $0) & 0xFF) }
        let text = String(bytes: bytes, encoding: .ascii)?.trimmingCharacters(in: .whitespaces) ?? ""
        return text.isEmpty ? "?" : text
    }

    static func name(of device: AudioDeviceID) -> String {
        var name: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var addr = address(kAudioObjectPropertyName)
        guard AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &name) == noErr, let name else { return "microphone" }
        return name.takeRetainedValue() as String
    }

    /// Points the engine's input at one device and keeps it there, whatever
    /// the system default does afterwards.
    /// Whether Core Audio took it.
    @discardableResult
    static func apply(device: AudioDeviceID, to engine: AVAudioEngine) -> Bool {
        guard let unit = engine.inputNode.audioUnit else { return false }
        var device = device
        return AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                                    &device, UInt32(MemoryLayout<AudioDeviceID>.size)) == noErr
    }

    static func deviceID(forUID uid: String) -> AudioDeviceID? {
        var cfUID = uid as CFString
        var device = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let status = withUnsafeMutablePointer(to: &cfUID) { uidPointer in
            AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address,
                                       UInt32(MemoryLayout<CFString>.size), uidPointer, &size, &device)
        }
        return status == noErr && device != 0 ? device : nil
    }
}

/// Where the Mac's sound is going: which kind of output, and on the
/// built-in one, headphones or speakers.
struct OutputRoute: Equatable {
    let transport: UInt32?
    /// The built-in output's current source: headphones or speakers.
    let dataSource: UInt32?

    /// The system's current output.
    static func current() -> OutputRoute {
        var device = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &device) == noErr,
              device != 0 else { return OutputRoute(transport: nil, dataSource: nil) }
        func number(_ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope) -> UInt32? {
            var value: UInt32 = 0
            var size = UInt32(MemoryLayout<UInt32>.size)
            var addr = AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
            return AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &value) == noErr ? value : nil
        }
        return OutputRoute(
            transport: number(kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal),
            dataSource: number(kAudioDevicePropertyDataSource, kAudioDevicePropertyScopeOutput))
    }
}

/// Live input level for the settings preview. Audio is measured and dropped.
final class MicLevelMeter: ObservableObject {
    @Published private(set) var level: Float = 0
    @Published private(set) var running = false

    private let engine = AVAudioEngine()

    func start() {
        guard !running, AudioRecorder.hasPermission else { return }
        // The microphone dictation would use, so the meter doesn't put
        // AirPods into call mode when a stand-in is recording instead.
        if let device = AudioDevices.chosenInput(), device != AudioDevices.systemInput() {
            AudioDevices.apply(device: device, to: engine)
        }
        let input = engine.inputNode
        // An Objective-C exception here (a device mid-switch) would abort the app.
        var noFormat = false
        let raised = FNSCatch {
            input.removeTap(onBus: 0)
            // What the hardware gives now, not the node's stale format: the
            // device may have just been switched above.
            guard let format = AudioRecorder.tapFormat(for: input) else {
                noFormat = true
                return
            }
            input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
                guard let data = buffer.floatChannelData?[0] else { return }
                let count = Int(buffer.frameLength)
                var sum: Float = 0
                for i in 0..<count { sum += data[i] * data[i] }
                let level = min(1, sqrt(sum / Float(max(count, 1))) * 12)
                DispatchQueue.main.async { self?.level = level }
            }
            self.engine.prepare()
        }
        guard raised == nil, !noFormat else { return }
        do {
            try engine.start()
            running = true
        } catch {
            input.removeTap(onBus: 0)
        }
    }

    func stop() {
        guard running else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        running = false
        level = 0
    }

    func restart() {
        stop()
        engine.reset()
        start()
    }
}
