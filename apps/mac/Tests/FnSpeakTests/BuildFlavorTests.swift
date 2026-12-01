// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// Each flavour's tests check they were compiled as that flavour. Whether the
/// capture code is in the binary at all is checked on the built binary by
/// scripts/check-build-flavor.sh, which build-mac.sh runs every time.
final class BuildFlavorTests: XCTestCase {
    func testTheFlavourMatchesTheCompileCondition() {
        #if FNSPEAK_TESTER
        XCTAssertFalse(BuildFlavor.isDeveloper)
        XCTAssertTrue(BuildFlavor.isTester)
        XCTAssertEqual(BuildFlavor.name, "tester")
        #elseif FNSPEAK_CAPTURE
        XCTAssertTrue(BuildFlavor.isDeveloper)
        XCTAssertFalse(BuildFlavor.isTester)
        XCTAssertEqual(BuildFlavor.name, "developer")
        #else
        XCTAssertFalse(BuildFlavor.isDeveloper)
        XCTAssertFalse(BuildFlavor.isTester)
        XCTAssertEqual(BuildFlavor.name, "customer")
        #endif
    }

    #if FNSPEAK_TESTER
    /// A tester build is only ever built with capture on.
    func testTheTesterBuildCaptures() {
        #if !FNSPEAK_CAPTURE
        XCTFail("FNSPEAK_TESTER without FNSPEAK_CAPTURE")
        #endif
    }
    #endif

    #if !FNSPEAK_CAPTURE
    /// The test bundle links the app's code: in a customer build none of the
    /// capture types may be in it.
    func testTheCustomerBuildHasNoCaptureSymbols() throws {
        let image = try XCTUnwrap(Self.imageContaining(BuildFlavorTests.self))
        let nm = Process()
        nm.executableURL = URL(fileURLWithPath: "/usr/bin/nm")
        nm.arguments = ["-U", image]
        let pipe = Pipe()
        nm.standardOutput = pipe
        try nm.run()
        let output = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        nm.waitUntilExit()
        // It did read the app's symbols...
        XCTAssertTrue(output.contains("7FnSpeak11BuildFlavor"), "nm didn't see the app's symbols in \(image)")
        // ...and none of capture's.
        let hits = output.split(separator: "\n").filter { $0.range(of: #"7FnSpeak[0-9]+[Cc]apture"#, options: .regularExpression) != nil }
        XCTAssertEqual(hits, [], "capture code in a customer build")
        // ...nor the tester build's problem report.
        let report = output.split(separator: "\n").filter { $0.range(of: #"7FnSpeak[0-9]+ProblemReport"#, options: .regularExpression) != nil }
        XCTAssertEqual(report, [], "problem report code in a customer build")
    }

    /// The file the code of `type` was loaded from.
    private static func imageContaining(_ type: AnyClass) -> String? {
        var info = Dl_info()
        let address = unsafeBitCast(type, to: UnsafeRawPointer.self)
        guard dladdr(address, &info) != 0, let name = info.dli_fname else { return nil }
        return String(cString: name)
    }
    #endif
}
