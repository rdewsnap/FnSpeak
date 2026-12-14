// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

/// The website and FnSpeak Cloud addresses come from Cargo.toml, so moving
/// the site to another domain is one line there and a rebuild.
final class SiteSettingsTests: XCTestCase {
    private let root = URL(fileURLWithPath: #filePath).appendingPathComponent("../../../../..").standardized

    private func metadata(_ key: String) throws -> String {
        let text = try String(contentsOf: root.appendingPathComponent("Cargo.toml"), encoding: .utf8)
        let section = try XCTUnwrap(text.components(separatedBy: "[workspace.metadata.fnspeak]").dropFirst().first)
        let line = try XCTUnwrap(section.split(separator: "\n").first { $0.hasPrefix("\(key) = ") })
        return String(line.dropFirst("\(key) = ".count)).trimmingCharacters(in: CharacterSet(charactersIn: "\""))
    }

    func testTheSettingsAreTheOnesInCargoToml() throws {
        XCTAssertEqual(BuildSettings.siteBase, try metadata("site_base"))
        XCTAssertEqual(BuildSettings.cloudAPIBase, try metadata("cloud_api_base"))
    }

    func testLinksAreBuiltOnTheSettings() {
        let base = BuildSettings.siteBase
        XCTAssertEqual(AppInfo.downloadURL.absoluteString, base + "/dl/latest")
        XCTAssertEqual(AppInfo.helpURL.absoluteString, base + "/faq")
        XCTAssertEqual(AppInfo.repoURL.absoluteString, base + "/source")
        XCTAssertTrue(AppInfo.releasesURL.absoluteString.hasPrefix(base + "/changelog#v"))
        XCTAssertEqual(ServerClient.cloudURL, BuildSettings.cloudAPIBase)
    }

    func testReleaseNotesAnchor() {
        XCTAssertEqual(AppInfo.releaseAnchor("1.0.0-beta.1"), "v1.0.0-beta")
        XCTAssertEqual(AppInfo.releaseAnchor("1.0.0-beta.2"), "v1.0.0-beta")
        XCTAssertEqual(AppInfo.releaseAnchor("1.0.0"), "v1.0.0")
    }

    /// The app reaches GitHub only for the update check and the model
    /// download; every page it opens is on the website.
    func testNoPageOpensOnGitHub() {
        for url in [AppInfo.downloadURL, AppInfo.helpURL, AppInfo.repoURL, AppInfo.releasesURL] {
            XCTAssertEqual(url.host, URL(string: BuildSettings.siteBase)?.host, url.absoluteString)
        }
    }

    /// No website or Cloud address is written out anywhere else in the app
    /// or the build scripts.
    func testNoDomainIsWrittenOutElsewhere() throws {
        let domains = ["fnspeak.com", "fnspeak.tech", URL(string: BuildSettings.siteBase)?.host,
                       URL(string: BuildSettings.cloudAPIBase)?.host].compactMap { $0?.lowercased() }
        var offenders: [String] = []
        for folder in ["apps/mac/Sources", "apps/mac/Support", "scripts"] {
            let walk = try XCTUnwrap(FileManager.default.enumerator(at: root.appendingPathComponent(folder), includingPropertiesForKeys: nil))
            for case let file as URL in walk where ["swift", "plist", "sh", "py", "entitlements"].contains(file.pathExtension) {
                if file.path.contains("/Generated/") { continue }
                let text = (try? String(contentsOf: file, encoding: .utf8))?.lowercased() ?? ""
                for domain in domains where text.contains(domain) {
                    offenders.append("\(file.lastPathComponent): \(domain)")
                }
            }
        }
        XCTAssertEqual(offenders, [])
    }
}
