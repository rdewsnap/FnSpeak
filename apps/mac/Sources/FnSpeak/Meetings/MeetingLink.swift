// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// What identifies one call room, whichever way its link is written: the
/// Google Meet code ("abc-defg-hij"), the Zoom meeting number, or the Teams
/// meeting. A calendar event and the call on screen are the same meeting
/// when they share one. Kept in memory only; never logged or stored.
struct MeetingLink: Hashable {
    enum Service: Hashable { case meet, zoom, teams }

    let service: Service
    let id: String

    /// Every call link in some text: an event's URL, location or notes.
    /// Query strings and passwords don't count, so two links to the same
    /// room with different extras match.
    static func links(in text: String) -> Set<MeetingLink> {
        var found = Set<MeetingLink>()
        for (pattern, service) in patterns {
            for match in pattern.matches(in: text, range: NSRange(text.startIndex..., in: text)) {
                guard let range = Range(match.range(at: 1), in: text) else { continue }
                if let link = MeetingLink(service: service, raw: String(text[range])) { found.insert(link) }
            }
        }
        return found
    }

    /// The call a window title shows, for a call whose address can't be
    /// read: a Google Meet tab is titled "Meet - abc-defg-hij", and Zoom's
    /// meeting window can show "Meeting ID: 123 456 7890".
    static func link(inWindowTitle title: String) -> MeetingLink? {
        if let link = links(in: title).first { return link }
        let whole = NSRange(title.startIndex..., in: title)
        if MeetingDetector.browserCallService(title: title) == "Google Meet",
           let match = meetCode.firstMatch(in: title, range: whole), let range = Range(match.range(at: 1), in: title) {
            return MeetingLink(service: .meet, raw: String(title[range]))
        }
        if title.localizedCaseInsensitiveContains("zoom"),
           let match = zoomMeetingId.firstMatch(in: title, range: whole), let range = Range(match.range(at: 1), in: title) {
            return MeetingLink(service: .zoom, raw: String(title[range]))
        }
        return nil
    }

    private init?(service: Service, raw: String) {
        let id: String
        switch service {
        case .meet:
            id = raw.lowercased()
        case .zoom:
            id = raw.filter(\.isNumber)
            guard (9...11).contains(id.count) else { return nil }
        case .teams:
            id = raw.removingPercentEncoding ?? raw
        }
        guard !id.isEmpty else { return nil }
        self.service = service
        self.id = id
    }

    /// Letters only, three-four-three, between word breaks.
    private static let meetCode = regex(#"(?<![a-z0-9-])([a-z]{3}-[a-z]{4}-[a-z]{3})(?![a-z0-9-])"#)
    private static let zoomMeetingId = regex(#"meeting id:?\s*((?:\d[\s-]?){9,11})"#)

    private static let patterns: [(NSRegularExpression, Service)] = [
        (regex(#"meet\.google\.com/([a-z]{3}-[a-z]{4}-[a-z]{3})(?![a-z0-9-])"#), .meet),
        // zoom.us/j/123, us02web.zoom.us/w/123, zoom.us/wc/join/123, zoom.us/s/123, zoomgov.com too.
        (regex(#"zoom(?:gov)?\.(?:us|com)/(?:j|w|s|wc/join|wc)/(\d{9,11})(?!\d)"#), .zoom),
        (regex(#"zoommtg://[^\s]*[?&]confno=(\d{9,11})(?!\d)"#), .zoom),
        // The Teams meeting thread, e.g. 19%3ameeting_abc%40thread.v2.
        (regex(#"teams\.microsoft\.com/l/meetup-join/([^/?#\s"<>]+)"#), .teams),
        // The newer short links: teams.microsoft.com/meet/123456789?p=...
        (regex(#"teams\.(?:microsoft|live)\.com/meet/(\d+)"#), .teams),
    ]

    private static func regex(_ pattern: String) -> NSRegularExpression {
        // The patterns are fixed, so a bad one is a programming error.
        try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
    }
}
