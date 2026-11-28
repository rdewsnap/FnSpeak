// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import CoreAudio
import XCTest
@testable import FnSpeak

/// Echo cancellation ducks every other app's sound and switches the Mac's
/// microphone into a voice mode the call app hears too, so meetings only
/// turn it on when the call is coming out of speakers the mic can hear.
final class EchoCancellationTests: XCTestCase {
    private let headphones = UInt32(0x6864_706E) // 'hdpn'
    private let internalSpeaker = UInt32(0x6973_706B) // 'ispk'

    func testHeadphonesInTheJackNeedNoEchoCancellation() {
        XCTAssertFalse(OutputRoute(transport: kAudioDeviceTransportTypeBuiltIn, dataSource: headphones).mayEcho)
    }

    func testBluetoothNeedsNoEchoCancellation() {
        XCTAssertFalse(OutputRoute(transport: kAudioDeviceTransportTypeBluetooth, dataSource: nil).mayEcho)
        XCTAssertFalse(OutputRoute(transport: kAudioDeviceTransportTypeBluetoothLE, dataSource: nil).mayEcho)
    }

    func testTheMacsOwnSpeakersNeedIt() {
        XCTAssertTrue(OutputRoute(transport: kAudioDeviceTransportTypeBuiltIn, dataSource: internalSpeaker).mayEcho)
        XCTAssertTrue(OutputRoute(transport: kAudioDeviceTransportTypeBuiltIn, dataSource: nil).mayEcho)
    }

    func testDisplaysAndUnknownOutputsNeedIt() {
        XCTAssertTrue(OutputRoute(transport: kAudioDeviceTransportTypeHDMI, dataSource: nil).mayEcho)
        XCTAssertTrue(OutputRoute(transport: kAudioDeviceTransportTypeDisplayPort, dataSource: nil).mayEcho)
        XCTAssertTrue(OutputRoute(transport: kAudioDeviceTransportTypeUSB, dataSource: nil).mayEcho)
        XCTAssertTrue(OutputRoute(transport: kAudioDeviceTransportTypeAggregate, dataSource: nil).mayEcho)
        XCTAssertTrue(OutputRoute(transport: nil, dataSource: nil).mayEcho)
    }
}
