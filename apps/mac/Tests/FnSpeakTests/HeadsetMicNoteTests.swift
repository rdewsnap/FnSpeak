// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Settings → Dictation → Microphone says plainly when the microphone in use
/// is a Bluetooth headset's: worse words and a late start sound.
final class HeadsetMicNoteTests: XCTestCase {
    func testPickingAHeadsetWarnsAndPointsAtSystemDefault() {
        let note = HeadsetMicNote.text(picked: true, pickedIsBluetooth: true, systemIsBluetooth: false, spareHeadsetMic: true)
        XCTAssertNotNil(note)
        XCTAssertTrue(note!.contains("System default"))
    }

    func testPickingAWiredMicSaysNothing() {
        XCTAssertNil(HeadsetMicNote.text(picked: true, pickedIsBluetooth: false, systemIsBluetooth: true, spareHeadsetMic: false))
    }

    func testSystemHeadsetWarnsOnlyWhenFnSpeakWillUseIt() {
        XCTAssertNotNil(HeadsetMicNote.text(picked: false, pickedIsBluetooth: false, systemIsBluetooth: true, spareHeadsetMic: false))
        // With the switch on, FnSpeak records from another microphone already.
        XCTAssertNil(HeadsetMicNote.text(picked: false, pickedIsBluetooth: false, systemIsBluetooth: true, spareHeadsetMic: true))
        XCTAssertNil(HeadsetMicNote.text(picked: false, pickedIsBluetooth: false, systemIsBluetooth: false, spareHeadsetMic: false))
    }

    func testNoteIsShort() {
        for note in [HeadsetMicNote.text(picked: true, pickedIsBluetooth: true, systemIsBluetooth: false, spareHeadsetMic: true),
                     HeadsetMicNote.text(picked: false, pickedIsBluetooth: false, systemIsBluetooth: true, spareHeadsetMic: false)] {
            XCTAssertLessThan(note!.count, 260)
        }
    }
}
