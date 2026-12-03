// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// When the start sound plays, from where sound is going and which
/// microphone opens. A Bluetooth headset that is also the microphone drops
/// sound while it switches to its call mode, so there it waits.
final class SoundTimingTests: XCTestCase {
    private let headsetOut = "CC-4B-04-22-CB-C1:output"
    private let headsetIn = "CC-4B-04-22-CB-C1:input"

    private func situation(outBT: Bool = false, rate: Double = 48_000, outUID: String = "BuiltInSpeakerDevice",
                           inBT: Bool = false, inUID: String = "AppleUSBAudioEngine:x:3", open: Bool = false) -> Sounds.Situation {
        Sounds.Situation(outputBluetooth: outBT, outputRate: rate, outputUID: outUID, inputBluetooth: inBT, inputUID: inUID, micAlreadyOpen: open)
    }

    func testSpeakersPlayWithTheKey() {
        XCTAssertEqual(Sounds.startTiming(situation()), .now)
    }

    func testHeadsetThatIsAlsoTheMicrophoneWaitsForTheSwitch() {
        let s = situation(outBT: true, rate: 48_000, outUID: headsetOut, inBT: true, inUID: headsetIn)
        XCTAssertEqual(Sounds.startTiming(s), .afterSwitch)
    }

    func testHeadsetWithAnotherMicrophonePlaysAtOnce() {
        // AirPods for sound, a USB webcam for the mic: AirPods never switch.
        XCTAssertEqual(Sounds.startTiming(situation(outBT: true, outUID: headsetOut)), .now)
        // Another Bluetooth device's microphone doesn't switch this one either.
        let other = situation(outBT: true, outUID: headsetOut, inBT: true, inUID: "11-22-33-44-55-66:input")
        XCTAssertEqual(Sounds.startTiming(other), .now)
    }

    func testBluetoothMicrophoneWithSpeakersPlaysAtOnce() {
        XCTAssertEqual(Sounds.startTiming(situation(inBT: true, inUID: headsetIn)), .now)
    }

    func testHeadsetAlreadyInCallModePlaysAtOnce() {
        let s = situation(outBT: true, rate: 24_000, outUID: headsetOut, inBT: true, inUID: headsetIn)
        XCTAssertEqual(Sounds.startTiming(s), .now)
    }

    func testMeetingMicrophoneAlreadyOpenPlaysAtOnce() {
        let s = situation(outBT: true, outUID: headsetOut, inBT: true, inUID: headsetIn, open: true)
        XCTAssertEqual(Sounds.startTiming(s), .now)
    }

    func testUnknownIdsOnTwoBluetoothDevicesWait() {
        // Can't tell them apart: the safe choice is to wait.
        let s = situation(outBT: true, outUID: "", inBT: true, inUID: "")
        XCTAssertEqual(Sounds.startTiming(s), .afterSwitch)
    }

    func testSameDevice() {
        XCTAssertTrue(Sounds.sameDevice(headsetOut, headsetIn))
        XCTAssertFalse(Sounds.sameDevice(headsetOut, "11-22-33-44-55-66:input"))
        XCTAssertFalse(Sounds.sameDevice("", ""))
        XCTAssertTrue(Sounds.sameDevice("Plain", "Plain"))
    }

    func testAfterTheMicrophoneWaitsForTheRateToDrop() {
        XCTAssertEqual(Sounds.afterMicrophone(rateAtKey: 48_000, rateNow: 48_000, waitedMs: 0), .wait)
        XCTAssertEqual(Sounds.afterMicrophone(rateAtKey: 48_000, rateNow: 24_000, waitedMs: 90), .play(afterMs: Sounds.settleMs))
        XCTAssertEqual(Sounds.afterMicrophone(rateAtKey: 44_100, rateNow: 16_000, waitedMs: 0), .play(afterMs: Sounds.settleMs))
    }

    func testAfterTheMicrophoneGivesUpWaiting() {
        // A headset that keeps its rate (or a mode macOS doesn't show as a
        // rate change) still gets its start sound, a little late.
        XCTAssertEqual(Sounds.afterMicrophone(rateAtKey: 48_000, rateNow: 48_000, waitedMs: Sounds.switchWaitMs), .play(afterMs: 0))
        XCTAssertEqual(Sounds.afterMicrophone(rateAtKey: 48_000, rateNow: 0, waitedMs: Sounds.switchWaitMs + 10), .play(afterMs: 0))
    }

    func testLogLineHasNumbersAndNoDeviceNames() {
        var r = Sounds.Record()
        r.start = "Submarine"
        r.timing = .afterSwitch
        r.situation = situation(outBT: true, rate: 48_000, outUID: headsetOut, inBT: true, inUID: headsetIn)
        r.outputTransport = "blue"
        r.inputTransport = "blue"
        r.startPlayedMs = 1_240
        r.waitedForSwitchMs = 180
        r.rateAtStartSound = 24_000
        r.startResult = "playing, 1492 ms long, play took 3 ms"
        r.stop = "Glass"
        r.stopMs = 2_900
        r.stopResult = "playing, 1650 ms long, play took 2 ms"
        let mic = AudioRecorder.MicTimings(firstBufferMs: 420, liveMs: 1_050, rate: 24_000, transport: "blue")
        let line = Sounds.line(r, mic: mic, outputChanges: "rate 48000 to 24000 Hz at 990 ms")
        XCTAssertEqual(line, "Dictation sounds: start Submarine at 1240 ms (after switch, waited 180 ms after the mic, output 24000 Hz, playing, 1492 ms long, play took 3 ms); stop Glass at 2900 ms (playing, 1650 ms long, play took 2 ms); output blue 48000 Hz, changes rate 48000 to 24000 Hz at 990 ms; input blue, same device 24000 Hz, first buffer 420 ms, live 1050 ms")
        XCTAssertFalse(line.contains("CC-4B"))
    }

    func testLogLineWhenReleasedBeforeTheMicrophone() {
        var r = Sounds.Record()
        r.start = "Tink"
        r.timing = .afterSwitch
        r.startDropped = "released first"
        r.stop = "off"
        let line = Sounds.line(r, mic: nil, outputChanges: "none")
        XCTAssertTrue(line.hasPrefix("Dictation sounds: start Tink not played (released first); stop off;"), line)
    }

    func testSoundsOffSaysSo() {
        var r = Sounds.Record()
        r.start = "off"
        r.stop = "off"
        XCTAssertTrue(Sounds.line(r, mic: nil, outputChanges: "none").hasPrefix("Dictation sounds: start off; stop off;"))
    }

    /// The pickers and the slider read and write the same settings the
    /// dictation reads at the key.
    func testPickerChoiceIsWhatTheDictationReads() {
        let prefs = Preferences.shared
        let (start, stop) = (prefs.startSound, prefs.stopSound)
        defer { prefs.startSound = start; prefs.stopSound = stop }
        prefs.startSound = "Submarine"
        prefs.stopSound = "Glass"
        XCTAssertEqual(UserDefaults.standard.string(forKey: "startSound"), "Submarine")
        XCTAssertEqual(UserDefaults.standard.string(forKey: "stopSound"), "Glass")
        prefs.startSound = "Tink"
        XCTAssertEqual(UserDefaults.standard.string(forKey: "startSound"), "Tink")
    }

    func testEveryChoiceIsASystemSoundThisMacHas() {
        // On this Mac (macOS 15). The problem report lists the same on the tester's.
        for (name, ms) in Sounds.availability() {
            XCTAssertNotNil(ms, "\(name) missing")
        }
    }
}

extension SoundTimingTests {
    func testACancelledDictationSaysSo() {
        var r = Sounds.Record()
        r.start = "Tink"
        r.timing = .afterSwitch
        r.startDropped = "cancelled first"
        r.stop = "cancelled"
        r.stopMs = 2_100
        let mic = AudioRecorder.MicTimings(firstBufferMs: 300, liveMs: nil, rate: 24_000, transport: "blue")
        let line = Sounds.line(r, mic: mic, outputChanges: "none")
        XCTAssertTrue(line.hasPrefix("Dictation sounds: start Tink not played (cancelled first); cancelled at 2100 ms;"), line)
        XCTAssertTrue(line.hasSuffix("first buffer 300 ms, live never"), line)
    }
}
