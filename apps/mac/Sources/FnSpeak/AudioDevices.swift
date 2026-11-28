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
    /// connected, else whatever the system is using.
    static func chosenInput() -> AudioDeviceID? {
        let uid = Preferences.shared.microphoneId
        if !uid.isEmpty, let device = deviceID(forUID: uid) { return device }
        return systemInput()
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

    static func name(of device: AudioDeviceID) -> String {
        var name: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var addr = address(kAudioObjectPropertyName)
        guard AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &name) == noErr, let name else { return "microphone" }
        return name.takeRetainedValue() as String
    }

    /// Points the engine's input at one device and keeps it there, whatever
    /// the system default does afterwards.
    static func apply(device: AudioDeviceID, to engine: AVAudioEngine) {
        guard let unit = engine.inputNode.audioUnit else { return }
        var device = device
        AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                             &device, UInt32(MemoryLayout<AudioDeviceID>.size))
    }

    private static func deviceID(forUID uid: String) -> AudioDeviceID? {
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

/// Where the Mac's sound is going, as far as echo is concerned.
struct OutputRoute: Equatable {
    let transport: UInt32?
    /// The built-in output's current source: headphones or speakers.
    let dataSource: UInt32?

    private static let headphones = UInt32(0x6864_706E) // 'hdpn'

    /// Whether the microphone can hear what's playing. Headphones in the
    /// jack and Bluetooth (almost always earbuds or a headset) can't; the
    /// Mac's speakers, a display's speakers, USB and anything unknown might.
    var mayEcho: Bool {
        switch transport {
        case kAudioDeviceTransportTypeBuiltIn: return dataSource != Self.headphones
        case kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE: return false
        default: return true
        }
    }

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
        AudioDevices.apply(selected: Preferences.shared.microphoneId, to: engine)
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0 else { return }
        // An Objective-C exception here (a device mid-switch) would abort the app.
        let raised = FNSCatch {
            input.removeTap(onBus: 0)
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
        guard raised == nil else { return }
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
