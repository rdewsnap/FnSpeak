// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// What a call is shown with wherever the app names one: the pill's call
/// prompt and agenda, the Join buttons, the Meetings page.
///
/// In order: the service's own logo when it's bundled (Support/Logos, which
/// a fork may leave out), else the icon of the native call app the call is
/// in or opens in, else nil, which the views draw as a plain camera beside
/// the service's name. A web call is never shown with its browser's icon.
enum ServiceLogo {
    enum Choice: Equatable {
        /// A logo bundled with the app, by resource name.
        case logo(String)
        /// A native call app's own icon, by bundle id.
        case app(String)
        /// The plain camera.
        case glyph
    }

    /// The services a logo can be bundled for, by the name FnSpeak gives them,
    /// and the file it would be (see Support/Logos/README.md).
    static let logoFiles: [String: String] = [
        "Zoom": "service-zoom",
        "Google Meet": "service-google-meet",
        "Teams": "service-teams",
        "Webex": "service-webex",
        "FaceTime": "service-facetime",
    ]

    /// Other names the same services go by: their Mac apps' names, which a
    /// call off the calendar is named after ("zoom.us call").
    private static let aliases: [String: String] = [
        "zoom.us": "Zoom", "zoom workplace": "Zoom",
        "microsoft teams": "Teams", "microsoft teams classic": "Teams", "microsoft teams (work or school)": "Teams",
        "cisco webex meetings": "Webex", "webex meetings": "Webex",
    ]

    /// Desktop apps that open each service's calls, newest bundle id first.
    static let nativeApps: [String: [String]] = [
        "Zoom": ["us.zoom.xos"],
        "Teams": ["com.microsoft.teams2", "com.microsoft.teams"],
        "Webex": ["Cisco-Systems.Spark", "com.cisco.webexmeetingsapp"],
        "FaceTime": ["com.apple.FaceTime"],
        "Chime": ["com.amazon.Amazon-Chime"],
        "Slack": ["com.tinyspeck.slackmacgap"],
    ]

    /// The only apps whose icon can stand for a call: native call apps.
    /// A browser is never one of them.
    static let nativeCallApps: Set<String> = MeetingDetector.callApps.union(nativeApps.values.joined())

    /// The service by any name it goes by, or nil for one FnSpeak has no
    /// logo slot for.
    static func service(named name: String) -> String? {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        if logoFiles[trimmed] != nil { return trimmed }
        return aliases[trimmed.lowercased()]
    }

    /// Which of the three to show. `bundled` is the logo files present in this
    /// build; `app` is the call app found on this Mac for the call, if any.
    static func choose(service: String?, bundled: Set<String>, app: String?) -> Choice {
        if let name = service.flatMap(Self.service(named:)), let file = logoFiles[name], bundled.contains(file) {
            return .logo(file)
        }
        if let app, nativeCallApps.contains(app) { return .app(app) }
        return .glyph
    }

    // MARK: - On this Mac

    /// The logo files this build has: none when Support/Logos was left out,
    /// or under `swift test`, which has no app bundle.
    static let bundled: Set<String> = Set(logoFiles.values.filter { url(for: $0) != nil })

    private static func url(for file: String) -> URL? {
        Bundle.main.url(forResource: file, withExtension: "png")
    }

    /// The image to show for a call on `service`, or nil for the camera.
    /// The same NSImage comes back each time, so rows that compare icons by
    /// identity aren't redrawn for nothing.
    static func image(forService service: String?) -> NSImage? {
        switch choice(forService: service) {
        case .logo(let file):
            return cached(file) { url(for: file).flatMap(NSImage.init(contentsOf:)) }
        case .app(let bundleId):
            return cached(bundleId) { appIcon(bundleId) }
        case .glyph:
            return nil
        }
    }

    /// `choose` with what's on this Mac, remembered per name until an app
    /// launches or quits, since views ask on every redraw.
    private static func choice(forService service: String?) -> Choice {
        guard let service else { return .glyph }
        watchApps()
        if let hit = choices[service] { return hit }
        let choice = choose(service: service, bundled: bundled, app: callApp(for: service))
        choices[service] = choice
        return choice
    }

    private static var choices: [String: Choice] = [:]
    private static var watching = false

    private static func watchApps() {
        guard !watching else { return }
        watching = true
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didLaunchApplicationNotification, NSWorkspace.didTerminateApplicationNotification] {
            center.addObserver(forName: name, object: nil, queue: .main) { _ in choices.removeAll() }
        }
    }

    /// The native app for the service: installed, or failing that running
    /// under that name ("zoom.us"). Never just any app sharing the name.
    private static func callApp(for raw: String) -> String? {
        let name = service(named: raw) ?? raw
        let workspace = NSWorkspace.shared
        if let installed = nativeApps[name]?.first(where: { workspace.urlForApplication(withBundleIdentifier: $0) != nil }) {
            return installed
        }
        return workspace.runningApplications.first { app in
            guard let id = app.bundleIdentifier, nativeCallApps.contains(id), let shown = app.localizedName else { return false }
            return shown == raw || service(named: shown) == name
        }?.bundleIdentifier
    }

    private static func appIcon(_ bundleId: String) -> NSImage? {
        let workspace = NSWorkspace.shared
        if let url = workspace.urlForApplication(withBundleIdentifier: bundleId) { return workspace.icon(forFile: url.path) }
        return workspace.runningApplications.first { $0.bundleIdentifier == bundleId }?.icon
    }

    private static var images: [String: NSImage] = [:]

    private static func cached(_ key: String, _ make: () -> NSImage?) -> NSImage? {
        if let hit = images[key] { return hit }
        let image = make()
        if let image { images[key] = image }
        return image
    }

    // MARK: - Drawing

    /// The SF Symbol for a call with nothing better to show.
    static let glyphSymbol = "video.fill"

    /// A call's logo or app icon at `size`, else the camera, with the
    /// service's name under the pointer.
    struct Icon: View {
        let image: NSImage?
        var service: String?
        var size: CGFloat

        var body: some View {
            Group {
                if let image {
                    Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                } else {
                    Image(systemName: ServiceLogo.glyphSymbol).font(.system(size: size * 0.75)).foregroundStyle(.secondary)
                }
            }
            .frame(width: size, height: size)
            .help(service ?? "")
            // The button it sits in says what it does: "Join", "Join on Zoom".
            .accessibilityHidden(true)
        }
    }

    // MARK: - Notice

    /// The trademark notice, in Settings, About, and in THIRD-PARTY-MARKS.md.
    static let notice = "Zoom, Google Meet, Microsoft Teams, Webex, FaceTime, Google Calendar, Outlook and the other "
        + "service names and logos shown in FnSpeak are trademarks of their owners. They are used only to identify those "
        + "services. FnSpeak is not affiliated with, sponsored by or endorsed by any of them."

    /// The notice as a section of the About tab.
    struct NoticeSection: View {
        var body: some View {
            KitSection(title: "Trademarks") {
                Text(ServiceLogo.notice).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
