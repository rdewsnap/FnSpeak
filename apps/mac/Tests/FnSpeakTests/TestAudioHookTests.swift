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
        let standIn = URL(fileURLWithPath: "/tmp/standin-\(UUID().uuidString)")
        let env = [TestDriver.variable: standIn.appendingPathComponent("driver").path]
        XCTAssertNotNil(TestDriver.folder(environment: env, mode: .standIn(standIn)))
        XCTAssertNil(TestDriver.folder(environment: env, mode: .real))
        XCTAssertNil(TestDriver.folder(environment: [:], mode: .standIn(standIn)))
    }

    func testTheDriverFolderIsInsideTheStandIn() {
        let standIn = URL(fileURLWithPath: "/tmp/standin-\(UUID().uuidString)")
        func folder(_ path: String) -> URL? { TestDriver.folder(environment: [TestDriver.variable: path], mode: .standIn(standIn)) }
        XCTAssertNil(folder("/tmp/shared-driver"))
        XCTAssertNil(folder(standIn.path))
        XCTAssertNil(folder(standIn.path + "-drv"))
        XCTAssertNil(folder(standIn.appendingPathComponent("driver/../../elsewhere").path))
    }

    private func scratch() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("driver-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return TestData.resolved(dir)
    }

    func testTheDriverMakesItsFolderPrivateAndOpensBothFiles() throws {
        let dir = try scratch().appendingPathComponent("driver")
        let channel = try XCTUnwrap(TestDriver.open(dir))
        defer { channel.close() }
        let mode = try XCTUnwrap(FileManager.default.attributesOfItem(atPath: dir.path)[.posixPermissions] as? Int)
        XCTAssertEqual(mode, 0o700)
        try Data("windows\n".utf8).write(to: dir.appendingPathComponent("inbox"))
        XCTAssertEqual(TestDriver.unread(channel.inbox, from: 0), Data("windows\n".utf8))
        XCTAssertEqual(TestDriver.unread(channel.inbox, from: 4), Data("ows\n".utf8))
    }

    func testTheDriverStaysOffInAFolderOthersCanWrite() throws {
        let dir = try scratch().appendingPathComponent("driver")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o777])
        XCTAssertNil(TestDriver.open(dir))
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: dir.path)
        XCTAssertNil(TestDriver.open(dir))
    }

    func testTheDriverStaysOffThroughALinkedFolder() throws {
        let root = try scratch()
        let real = root.appendingPathComponent("real")
        try FileManager.default.createDirectory(at: real, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let link = root.appendingPathComponent("driver")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: real)
        XCTAssertNil(TestDriver.open(link))
    }

    func testTheDriverStaysOffWhenTheInboxOrOutboxIsALink() throws {
        for name in ["inbox", "outbox"] {
            let root = try scratch()
            let dir = root.appendingPathComponent("driver")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            let target = root.appendingPathComponent("target")
            try Data("keep".utf8).write(to: target)
            try FileManager.default.createSymbolicLink(at: dir.appendingPathComponent(name), withDestinationURL: target)
            XCTAssertNil(TestDriver.open(dir), name)
            XCTAssertEqual(try Data(contentsOf: target), Data("keep".utf8), "\(name) wrote through its link")
        }
    }

    func testTheDriverStaysOffWhenTheOutboxIsAHardLink() throws {
        let root = try scratch()
        let dir = root.appendingPathComponent("driver")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let target = root.appendingPathComponent("target")
        try Data("keep".utf8).write(to: target)
        try FileManager.default.linkItem(at: target, to: dir.appendingPathComponent("outbox"))
        XCTAssertNil(TestDriver.open(dir))
        XCTAssertEqual(try Data(contentsOf: target), Data("keep".utf8))
    }

    func testPressCountsFromOne() {
        XCTAssertNil(TestDriver.pick(["a", "b"], nth: 0))
        XCTAssertNil(TestDriver.pick(["a", "b"], nth: -1))
        XCTAssertNil(TestDriver.pick(["a", "b"], nth: Int.min))
        XCTAssertNil(TestDriver.pick(["a", "b"], nth: 3))
        XCTAssertNil(TestDriver.pick([String](), nth: 1))
        XCTAssertEqual(TestDriver.pick(["a", "b"], nth: 1), "a")
        XCTAssertEqual(TestDriver.pick(["a", "b"], nth: 2), "b")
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
