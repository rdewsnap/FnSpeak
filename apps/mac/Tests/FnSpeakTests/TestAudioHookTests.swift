// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The WAV that stands in for the microphone, and the driver a test script
/// works the app through, are developer tools: the
/// customer and tester builds must not have it at all, and the developer
/// build only plays it on a stand-in run.
final class TestAudioHookTests: XCTestCase {
    func testOnlyTheDeveloperBuildHasTheHook() throws {
        let image = try XCTUnwrap(Self.imageContaining(TestAudioHookTests.self))
        let symbols = try Self.run("/usr/bin/nm", ["-U", image])
        XCTAssertTrue(symbols.contains("7FnSpeak11BuildFlavor"), "nm didn't see the app's symbols in \(image)")
        let strings = try Self.run("/usr/bin/strings", ["-a", image])
        let hasType = symbols.contains(["7FnSpeak14", "TestAudioInput"].joined()) || symbols.contains(["7FnSpeak10", "TestDriver"].joined())
        // Put together here, so this test's own text isn't what it finds.
        // FNSPEAK_DRIVER is short enough that Swift keeps it inside the code,
        // out of strings' sight, so the driver is found by its log line.
        let names = [["FNSPEAK", "TEST", "AUDIO"], ["FNSPEAK", "SELFTEST"]].map { $0.joined(separator: "_") }
            + [["Test driver", "reading commands"].joined(separator: ": ")]
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        XCTAssertTrue(symbols.contains(["7FnSpeak14", "TestAudioInput"].joined()), "developer build without TestAudioInput")
        XCTAssertTrue(symbols.contains(["7FnSpeak10", "TestDriver"].joined()), "developer build without TestDriver")
        for name in names {
            XCTAssertTrue(strings.contains(name), "developer build without \(name)")
        }
        #else
        XCTAssertFalse(hasType, "TestAudioInput or TestDriver in a \(BuildFlavor.name) build")
        for name in names {
            XCTAssertFalse(strings.contains(name), "\(name) in a \(BuildFlavor.name) build")
        }
        XCTAssertFalse(AudioRecorder.usesTestAudio)
        #endif
    }

    #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
    func testTheDriverRunsOnlyOnAStandIn() {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("driver-\(UUID().uuidString)")
        let env = [TestDriver.variable: dir.path]
        XCTAssertNotNil(TestDriver.folder(environment: env, mode: .standIn(URL(fileURLWithPath: "/tmp/standin"))))
        XCTAssertNil(TestDriver.folder(environment: env, mode: .real))
        XCTAssertNil(TestDriver.folder(environment: [:], mode: .standIn(URL(fileURLWithPath: "/tmp/standin"))))
    }

    func testTheClipPlaysOnlyOnAStandIn() {
        let env = [TestAudioInput.variable: "/tmp/clip.wav"]
        XCTAssertEqual(TestAudioInput.clip(environment: env, mode: .standIn(URL(fileURLWithPath: "/tmp/standin")))?.path, "/tmp/clip.wav")
        XCTAssertNil(TestAudioInput.clip(environment: env, mode: .real))
        XCTAssertNil(TestAudioInput.clip(environment: env, mode: .refused("no")))
        XCTAssertNil(TestAudioInput.clip(environment: [TestAudioInput.variable: ""], mode: .standIn(URL(fileURLWithPath: "/tmp/standin"))))
    }

    func testReadsSixteenBitMonoWAV() {
        var data = Data("RIFF".utf8) + Self.le32(36 + 4) + Data("WAVE".utf8)
        data += Data("fmt ".utf8) + Self.le32(16) + Data([1, 0, 1, 0]) + Self.le32(16_000) + Self.le32(32_000) + Data([2, 0, 16, 0])
        data += Data("data".utf8) + Self.le32(4) + Data([0x00, 0x40, 0x00, 0xC0])
        XCTAssertEqual(TestAudioInput.samples(data), [0.5, -0.5])
        XCTAssertNil(TestAudioInput.samples(Data(repeating: 0, count: 10)))
    }

    private static func le32(_ v: UInt32) -> Data { withUnsafeBytes(of: v.littleEndian) { Data($0) } }
    #endif

    private static func run(_ tool: String, _ args: [String]) throws -> String {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: tool)
        p.arguments = args
        let pipe = Pipe()
        p.standardOutput = pipe
        try p.run()
        let out = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        p.waitUntilExit()
        return out
    }

    private static func imageContaining(_ type: AnyClass) -> String? {
        var info = Dl_info()
        guard dladdr(unsafeBitCast(type, to: UnsafeRawPointer.self), &info) != 0, let name = info.dli_fname else { return nil }
        return String(cString: name)
    }
}
