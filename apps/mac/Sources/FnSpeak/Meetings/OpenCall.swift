// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Whether the user is already in a calendar meeting's call, so recording it
/// doesn't open the call a second time.
enum OpenCall {
    /// The apps a service's link can end up in, besides a browser.
    private static let nativeApps: [String: Set<String>] = [
        "Zoom": ["us.zoom.xos"],
        "Teams": ["com.microsoft.teams2", "com.microsoft.teams"],
        "Webex": ["com.cisco.webexmeetingsapp", "Cisco-Systems.Spark"],
        "Slack": ["com.tinyspeck.slackmacgap"],
    ]

    /// What's running on this Mac that could be a call.
    struct Signs {
        /// The calls window titles show.
        var links: Set<MeetingLink> = []
        /// Bundle ids capturing from a microphone.
        var micUsers: Set<String> = []
        /// Bundle ids with any audio running; nil where that can't be read.
        var audioUsers: Set<String>? = []
    }

    /// Already in `meeting`'s call when a window shows its link and the
    /// browser or app has audio running (an old tab has none), or when one
    /// of them has the microphone while the meeting is on. A browser only
    /// titles its window after the tab in front, so the microphone is what
    /// finds a call in a tab behind. Where it could be another call, the
    /// answer is no: a second tab is better than a call never joined.
    ///
    /// `others` is the rest of the calendar, with meetings that ended in the
    /// last `overrun`.
    static func isIn(_ meeting: UpcomingMeeting, signs: Signs, others: [UpcomingMeeting], now: Date) -> Bool {
        guard let url = meeting.joinURL, isNear(meeting, now: now) else { return false }
        let apps = MeetingDetector.browserBundleIds.union(meeting.service.flatMap { nativeApps[$0] } ?? [])
        func canHoldTheCall(_ user: String) -> Bool {
            // Calls run in helper processes: "com.google.Chrome.helper", and WebKit's own for Safari.
            user.hasPrefix("com.apple.WebKit.") || apps.contains { user == $0 || user.hasPrefix($0 + ".") }
        }
        let links = MeetingLink.links(in: url.absoluteString)
        if !links.isDisjoint(with: signs.links) { return signs.audioUsers?.contains(where: canHoldTheCall) ?? true }
        // A call is on screen and it's a different one.
        if !links.isEmpty, !signs.links.isEmpty { return false }
        guard meeting.isNow(at: now) else { return false }
        // Another call is on, or may be running over: the microphone could be in that one.
        let another = others.contains {
            $0.id != meeting.id && $0.joinURL != nil && $0.start <= now && $0.end > now.addingTimeInterval(-overrun)
        }
        return !another && signs.micUsers.contains(where: canHoldTheCall)
    }

    /// How long after its end a meeting may still be going.
    static let overrun: TimeInterval = 15 * 60

    /// On now, or close enough to its start to have joined early.
    private static func isNear(_ meeting: UpcomingMeeting, now: Date) -> Bool {
        meeting.end > now && meeting.start <= now.addingTimeInterval(MeetingCalendar.lookAhead)
    }

    /// Finds the ids of `meetings` the user is in the call of right now, and
    /// hands them over on the main thread. Looks off it, since a busy browser
    /// can take seconds to give its window titles, and only when one of the
    /// meetings is near enough to matter. Call on the main thread.
    static func find(among meetings: [UpcomingMeeting], now: Date = Date(), completion: @escaping (Set<String>) -> Void) {
        let near = meetings.filter { $0.joinURL != nil && isNear($0, now: now) }
        guard !near.isEmpty else { return completion([]) }
        let apps = MeetingDetector.appsThatCanShowACall()
        DispatchQueue.global(qos: .userInitiated).async {
            let signs = Signs(links: MeetingDetector.callLinks(in: apps),
                              micUsers: MeetingAudio.bundleIdsUsingAudio(inputOnly: true) ?? [],
                              audioUsers: MeetingAudio.bundleIdsUsingAudio())
            let others = MeetingCalendar.upcoming(within: 0.25, limit: 20, at: now.addingTimeInterval(-overrun))
            let ids = Set(near.filter { isIn($0, signs: signs, others: others, now: now) }.map(\.id))
            DispatchQueue.main.async { completion(ids) }
        }
    }

    /// Open the meeting's call to record it, unless it's open already.
    /// Checked at the click: what a button said may be half a minute old.
    static func joinToRecord(_ meeting: UpcomingMeeting) {
        guard let url = meeting.joinURL else { return }
        find(among: [meeting]) { ids in
            if ids.contains(meeting.id) {
                Log.info("Meeting: already in its call, so the link wasn't opened")
            } else {
                NSWorkspace.shared.open(url)
            }
        }
    }
}
