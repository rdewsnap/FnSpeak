// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import ObjCGuard
import XCTest
@testable import FnSpeak

/// A microphone tap has to ask for what the hardware gives. AirPods drop to
/// 16 or 24 kHz in call mode while the engine's node still reports the old
/// format, and a tap in that old format is refused ("format mismatch").
final class MicTapFormatTests: XCTestCase {
    private func format(_ rate: Double, _ channels: AVAudioChannelCount) -> AVAudioFormat {
        AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: channels, interleaved: false)!
    }

    func testTheTapFollowsTheHardwareNotTheOldFormat() throws {
        for (rate, channels) in [(16_000.0, 1), (24_000.0, 1), (44_100.0, 1), (48_000.0, 2)] as [(Double, AVAudioChannelCount)] {
            let tap = try XCTUnwrap(AudioRecorder.tapFormat(hardware: format(rate, channels)))
            XCTAssertEqual(tap.sampleRate, rate)
            XCTAssertEqual(tap.channelCount, channels)
            XCTAssertEqual(tap.commonFormat, .pcmFormatFloat32)
        }
    }

    func testADeviceStillSwitchingGivesNoFormat() {
        let empty = AVAudioFormat(streamDescription: &Self.emptyDescription)
        XCTAssertNil(AudioRecorder.tapFormat(hardware: empty))
        XCTAssertNil(AudioRecorder.tapFormat(hardware: nil))
    }

    private static var emptyDescription = AudioStreamBasicDescription()

    /// On a Mac with two inputs at different formats: point an engine at the
    /// other one, as picking a microphone or AirPods waking up does, and tap
    /// it. The node's own format is stale by then; the tap must still take.
    func testATapAfterTheDeviceChangesIsAccepted() throws {
        guard AVCaptureDevice.authorizationStatus(for: .audio) == .authorized else {
            throw XCTSkip("no microphone permission")
        }
        let engine = AVAudioEngine()
        let input = engine.inputNode
        let first = input.inputFormat(forBus: 0)
        guard first.sampleRate > 0 else { throw XCTSkip("no microphone") }
        let other = AudioDevices.inputs().compactMap { AudioDevices.deviceID(forUID: $0.id) }.first { device in
            device != AudioDevices.systemInput() && AudioDevices.nominalRate(of: device) > 0
                && AudioDevices.nominalRate(of: device) != first.sampleRate
        }
        guard let other, AudioDevices.apply(device: other, to: engine) else {
            throw XCTSkip("needs a second microphone at another sample rate")
        }
        let tap = try XCTUnwrap(AudioRecorder.tapFormat(for: input))
        XCTAssertNotEqual(tap.sampleRate, first.sampleRate)
        let raised = FNSCatch {
            input.installTap(onBus: 0, bufferSize: 2048, format: tap) { _, _ in }
            input.removeTap(onBus: 0)
        }
        XCTAssertNil(raised, raised?.reason ?? "")
    }
}
