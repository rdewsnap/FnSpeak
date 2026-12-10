// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import CoreAudio
import XCTest
@testable import FnSpeak

/// With AirPods as both the system's microphone and its output, dictation
/// records from another microphone if one is connected, so the AirPods
/// never drop to call quality.
final class HeadsetMicTests: XCTestCase {
    private typealias C = AudioDevices.Candidate
    private let podsIn = C(id: 1, uid: "CC-4B-04-22-CB-C1:input", transport: kAudioDeviceTransportTypeBluetooth)
    private let podsOut = C(id: 2, uid: "CC-4B-04-22-CB-C1:output", transport: kAudioDeviceTransportTypeBluetooth)
    private let webcam = C(id: 3, uid: "AppleUSBAudioEngine:Brio:3", transport: kAudioDeviceTransportTypeUSB)
    private let builtIn = C(id: 4, uid: "BuiltInMicrophoneDevice", transport: kAudioDeviceTransportTypeBuiltIn)
    private let iPhone = C(id: 5, uid: "927DF8AD:3", transport: 0x63637764) // 'ccwd', Continuity
    private let speakers = C(id: 6, uid: "BuiltInSpeakerDevice", transport: kAudioDeviceTransportTypeBuiltIn)

    func testAirPodsWithAWebcamRecordFromTheWebcam() {
        // The tester's Mac mini: AirPods in, a Brio webcam and his iPhone also there.
        XCTAssertEqual(AudioDevices.headsetStandIn(system: podsIn, output: podsOut, others: [iPhone, webcam]), webcam)
    }

    func testTheMacsOwnMicrophoneComesFirst() {
        XCTAssertEqual(AudioDevices.headsetStandIn(system: podsIn, output: podsOut, others: [webcam, builtIn]), builtIn)
    }

    func testNoOtherRealMicrophoneKeepsTheAirPods() {
        XCTAssertNil(AudioDevices.headsetStandIn(system: podsIn, output: podsOut, others: [iPhone]))
        XCTAssertNil(AudioDevices.headsetStandIn(system: podsIn, output: podsOut, others: []))
    }

    func testAirPodsMicWithSoundOnTheSpeakersIsLeftAlone() {
        // Nothing is playing on them, so nothing breaks up.
        XCTAssertNil(AudioDevices.headsetStandIn(system: podsIn, output: speakers, others: [builtIn]))
        XCTAssertNil(AudioDevices.headsetStandIn(system: podsIn, output: nil, others: [builtIn]))
    }

    func testAnotherHeadsetsOutputIsLeftAlone() {
        let otherOut = C(id: 7, uid: "AA-BB-CC-DD-EE-FF:output", transport: kAudioDeviceTransportTypeBluetooth)
        XCTAssertNil(AudioDevices.headsetStandIn(system: podsIn, output: otherOut, others: [builtIn]))
    }

    func testAWiredMicrophoneIsNeverReplaced() {
        XCTAssertNil(AudioDevices.headsetStandIn(system: webcam, output: podsOut, others: [builtIn]))
    }
}
