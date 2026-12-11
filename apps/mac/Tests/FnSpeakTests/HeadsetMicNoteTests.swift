// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Settings → Dictation → Microphone says plainly when the microphone
/// dictation would record from is a Bluetooth headset's: worse words and a
/// late start sound. It goes by what the recorder would pick, not the setting.
final class HeadsetMicNoteTests: XCTestCase {
    private typealias N = HeadsetMicNote

    func testPickingAHeadsetWarnsAndPointsAtSystemDefault() {
        let note = N.text(recordsFromBluetooth: true, picked: .connected, spareHeadsetMic: true)
        XCTAssertTrue(note?.contains("System default") == true)
    }

    func testNotRecordingFromAHeadsetSaysNothing() {
        // A wired pick, or System default with the switch handing over to the Mac's microphone.
        for picked: N.Picked in [.system, .connected, .disconnected] {
            for spare in [true, false] {
                XCTAssertNil(N.text(recordsFromBluetooth: false, picked: picked, spareHeadsetMic: spare))
            }
        }
    }

    func testAirPodsAsTheOnlyMicrophoneWarnEvenWithTheSwitchOn() {
        // The switch has nothing to hand over to, so the AirPods record.
        let note = N.text(recordsFromBluetooth: true, picked: .system, spareHeadsetMic: true)
        XCTAssertNotNil(note)
        XCTAssertFalse(note!.contains("switch above"))
    }

    func testSwitchOffPointsAtTheSwitch() {
        XCTAssertTrue(N.text(recordsFromBluetooth: true, picked: .system, spareHeadsetMic: false)?.contains("switch above") == true)
    }

    func testADisconnectedPickFallingBackToAHeadsetWarns() {
        XCTAssertTrue(N.text(recordsFromBluetooth: true, picked: .disconnected, spareHeadsetMic: true)?.contains("isn't connected") == true)
    }

    func testNotesAreShort() {
        for picked: N.Picked in [.system, .connected, .disconnected] {
            for spare in [true, false] {
                XCTAssertLessThan(N.text(recordsFromBluetooth: true, picked: picked, spareHeadsetMic: spare)!.count, 260)
            }
        }
    }
}
