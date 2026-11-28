// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import Combine
import EventKit
import Foundation

/// A meeting on the calendar that's on now or coming up, with the link to
/// join it when the event has one.
struct UpcomingMeeting: Equatable, Identifiable {
    let id: String
    let title: String
    let start: Date
    let end: Date
    let joinURL: URL?

    /// "Zoom", "Google Meet"… for the button, or nil without a link.
    var service: String? { joinURL.flatMap(JoinLink.service) }

    /// The icon of the app the call opens in, or nil without a link.
    var serviceIcon: NSImage? { joinURL.flatMap(JoinLink.icon) }

    func isNow(at now: Date = Date()) -> Bool { start <= now.addingTimeInterval(60) && end > now }

    /// "now", "in 12 min" within the hour, or "2:30 PM" today; on a later day it says which:
    /// "Tomorrow 9:00 AM", "Tue 2:30 PM" or "Dec 9 11:00 AM".
    func when(at now: Date = Date(), calendar: Calendar = .current, locale: Locale = .current) -> String {
        if isNow(at: now) { return "now" }
        // Within the hour it counts down, past midnight too: "in 7 min" at 11:58 PM.
        let minutes = Int((start.timeIntervalSince(now) / 60).rounded(.up))
        if start > now, minutes <= 60 { return "in \(minutes) min" }
        let days = Self.daysAway(start, now: now, calendar: calendar)
        if days <= 0 { return time(calendar: calendar, locale: locale) }
        let day: String
        if days == 1 { day = "Tomorrow" }
        else if days < 7 { day = Self.format(start, template: "EEE", calendar: calendar, locale: locale) }
        else { day = Self.format(start, template: "MMMd", calendar: calendar, locale: locale) }
        return "\(day) \(time(calendar: calendar, locale: locale))"
    }

    /// Just the start time: "2:30 PM".
    func time(calendar: Calendar = .current, locale: Locale = .current) -> String {
        let formatter = DateFormatter()
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.locale = locale
        formatter.dateStyle = .none
        formatter.timeStyle = .short
        return formatter.string(from: start)
    }

    /// The heading for a meeting on a later day: nil for today, then
    /// "Tomorrow", the weekday for the rest of this week, and the date from
    /// a week out (when the weekday alone would read as this week's).
    static func dayLabel(for date: Date, now: Date = Date(), calendar: Calendar = .current, locale: Locale = .current) -> String? {
        let days = daysAway(date, now: now, calendar: calendar)
        if days <= 0 { return nil }
        if days == 1 { return "Tomorrow" }
        if days < 7 { return format(date, template: "EEEE", calendar: calendar, locale: locale) }
        return format(date, template: "EEEMMMd", calendar: calendar, locale: locale)
    }

    /// Calendar days from today to `date`: 0 today, 1 tomorrow.
    private static func daysAway(_ date: Date, now: Date, calendar: Calendar) -> Int {
        calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: date)).day ?? 0
    }

    private static func format(_ date: Date, template: String, calendar: Calendar, locale: Locale) -> String {
        let formatter = DateFormatter()
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.locale = locale
        formatter.setLocalizedDateFormatFromTemplate(template)
        return formatter.string(from: date)
    }
}

/// Finding the video call link in a calendar event. Calendars put it in the
/// URL field, the location or the notes, depending on who made the invite.
enum JoinLink {
    private static let hosts: [(match: String, name: String)] = [
        ("zoom.us/", "Zoom"), ("zoomgov.com/", "Zoom"),
        ("meet.google.com/", "Google Meet"),
        ("teams.microsoft.com/", "Teams"), ("teams.live.com/", "Teams"),
        ("webex.com/", "Webex"),
        ("facetime.apple.com/", "FaceTime"),
        ("whereby.com/", "Whereby"),
        ("chime.aws/", "Chime"),
        ("gotomeeting.com/", "GoTo"), ("meet.goto.com/", "GoTo"),
        ("around.co/", "Around"),
        ("slack.com/huddle", "Slack"),
    ]

    private static let urlPattern = try! NSRegularExpression(pattern: #"https?://[^\s<>"')\]]+"#)

    /// The first call link in any of the given fields, checked in order.
    static func find(in fields: [String?]) -> URL? {
        for field in fields {
            guard let text = field, !text.isEmpty else { continue }
            let range = NSRange(text.startIndex..., in: text)
            for match in urlPattern.matches(in: text, range: range) {
                guard let r = Range(match.range, in: text) else { continue }
                // Invites wrap links in punctuation; a trailing dot or comma isn't part of one.
                let candidate = String(text[r]).trimmingCharacters(in: CharacterSet(charactersIn: ".,;>"))
                if isCall(candidate), let url = URL(string: candidate) { return url }
            }
        }
        return nil
    }

    private static func isCall(_ link: String) -> Bool {
        let lower = link.lowercased()
        // zoom.us is also Zoom's website; only meeting paths count.
        if lower.contains("zoom.us/") || lower.contains("zoomgov.com/") {
            return ["/j/", "/my/", "/w/", "/s/"].contains { lower.contains($0) }
        }
        return hosts.contains { lower.contains($0.match) }
    }

    /// The service in a call noticed off the calendar, which is named
    /// "<service> call" ("Google Meet call"); nil for any other title.
    static func service(fromCallTitle title: String) -> String? {
        guard title.hasSuffix(" call") else { return nil }
        let name = String(title.dropLast(" call".count)).trimmingCharacters(in: .whitespaces)
        return name.isEmpty ? nil : name
    }

    /// A web address for a service that runs in the browser, so the icon of
    /// whatever opens it (the browser) can be found.
    static func webAddress(forService service: String) -> URL? {
        guard let host = hosts.first(where: { $0.name == service && !$0.match.contains("zoom") })?.match else { return nil }
        return URL(string: "https://" + host)
    }

    /// The service a detected call is named after, for its icon. Only a call
    /// off the calendar (id "call-…") is named "<service> call" by FnSpeak; a
    /// calendar event's title is whatever someone typed.
    static func serviceNamedInCall(id: String, title: String) -> String? {
        id.hasPrefix("call-") ? service(fromCallTitle: title) : nil
    }

    /// The icon for a service by name: its own app when installed, the
    /// browser for a web service, else a running call app with that name
    /// ("zoom.us"). Never just any app that happens to share the name.
    static func icon(forService service: String) -> NSImage? {
        if let hit = icons[service] { return hit }
        let workspace = NSWorkspace.shared
        var image: NSImage?
        if let app = apps[service]?.lazy.compactMap({ workspace.urlForApplication(withBundleIdentifier: $0) }).first {
            image = workspace.icon(forFile: app.path)
        } else if let url = webAddress(forService: service), let app = workspace.urlForApplication(toOpen: url) {
            image = workspace.icon(forFile: app.path)
        } else {
            image = workspace.runningApplications.first {
                $0.localizedName == service && MeetingDetector.callApps.contains($0.bundleIdentifier ?? "")
            }?.icon
        }
        if let image { icons[service] = image }
        return image
    }

    static func service(_ url: URL) -> String? {
        let lower = url.absoluteString.lowercased()
        return hosts.first { lower.contains($0.match) }?.name
    }

    /// Desktop apps that open each service's calls, newest bundle id first.
    private static let apps: [String: [String]] = [
        "Zoom": ["us.zoom.xos"],
        "Teams": ["com.microsoft.teams2", "com.microsoft.teams"],
        "Webex": ["Cisco-Systems.Spark"],
        "FaceTime": ["com.apple.FaceTime"],
        "Chime": ["com.amazon.Amazon-Chime"],
        "Slack": ["com.tinyspeck.slackmacgap"],
    ]
    private static var icons: [String: NSImage] = [:]

    /// The icon of whatever opens this call on this Mac: the service's own
    /// app when it's installed, otherwise the app the link opens in (the
    /// browser, for Google Meet). Taken from the apps already on the Mac, so
    /// FnSpeak ships no one else's logo.
    static func icon(for url: URL) -> NSImage? {
        let service = service(url) ?? ""
        if let hit = icons[service] { return hit }
        let workspace = NSWorkspace.shared
        let app = apps[service]?.lazy.compactMap { workspace.urlForApplication(withBundleIdentifier: $0) }.first
            ?? workspace.urlForApplication(toOpen: url)
        guard let app else { return nil }
        let image = workspace.icon(forFile: app.path)
        icons[service] = image
        return image
    }
}

extension MeetingCalendar {
    private static let upcomingStore = EKEventStore()

    /// Timed events that are on now or start within `hours`, soonest first.
    /// Cancelled and declined ones are left out, and so are events marked free.
    static func upcoming(within hours: Double = 8, limit: Int = 3, at now: Date = Date()) -> [UpcomingMeeting] {
        events(from: now.addingTimeInterval(-12 * 3600), to: now.addingTimeInterval(hours * 3600), limit: limit, at: now)
    }

    /// The same, for meetings that start inside `window` (the days after
    /// today). One already running when the window opens isn't counted.
    static func upcoming(starting window: (start: Date, end: Date), limit: Int, at now: Date = Date()) -> [UpcomingMeeting] {
        events(from: window.start, to: window.end, limit: limit, at: now, startingFrom: window.start)
    }

    private static func events(from start: Date, to end: Date, limit: Int, at now: Date, startingFrom earliest: Date? = nil) -> [UpcomingMeeting] {
        guard hasAccess else { return [] }
        let predicate = upcomingStore.predicateForEvents(withStart: start, end: end, calendars: nil)
        return upcomingStore.events(matching: predicate)
            .filter { event in
                !event.isAllDay && event.endDate > now && event.status != .canceled && event.availability != .free
                    && earliest.map { event.startDate >= $0 } ?? true
                    && CalendarAccounts.isUsed(event.calendar)
                    && !(event.attendees ?? []).contains { $0.isCurrentUser && $0.participantStatus == .declined }
            }
            .sorted { $0.startDate < $1.startDate }
            .prefix(limit)
            .map { event in
                UpcomingMeeting(
                    id: event.calendarItemIdentifier + "@\(Int(event.startDate.timeIntervalSince1970))",
                    title: (event.title ?? "").trimmingCharacters(in: .whitespaces).isEmpty ? "Meeting" : event.title.trimmingCharacters(in: .whitespaces),
                    start: event.startDate,
                    end: event.endDate,
                    joinURL: JoinLink.find(in: [event.url?.absoluteString, event.location, event.notes])
                )
            }
    }
}

/// Keeps the next few meetings current for the window and the menu.
final class UpcomingMeetings: ObservableObject {
    static let shared = UpcomingMeetings()

    @Published private(set) var meetings: [UpcomingMeeting] = []
    /// What's left of today: on now or still to come before midnight.
    @Published private(set) var today: [UpcomingMeeting] = []
    /// The first meeting after today, up to two weeks out, shown under
    /// today's so there's always something to look ahead to.
    @Published private(set) var later: UpcomingMeeting?
    @Published private(set) var hasCalendarAccess = MeetingCalendar.hasAccess

    private var timer: Timer?
    private var observer: NSObjectProtocol?
    /// A calendar read is under way, and another was asked for meanwhile.
    /// Calendar sync sends store changes in bursts; one read at a time, plus
    /// one more at the end, covers them all.
    private var reading = false
    private var readAgain = false
    /// When the days after today were last read. That read spans two weeks,
    /// so the minute timer skips it until it's due (see `shouldReadLater`).
    private var laterReadAt: Date?
    private var laterFreshness = LaterFreshness()

    /// How far ahead to look for the next meeting after today.
    static let laterDays = 14

    /// From tonight's midnight to `laterDays` days on.
    static func laterWindow(now: Date = Date(), calendar: Calendar = .current) -> (start: Date, end: Date) {
        let midnight = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now))!
        return (midnight, calendar.date(byAdding: .day, value: laterDays, to: midnight)!)
    }

    /// The soonest meeting that starts after today.
    static func nextAfterToday(_ meetings: [UpcomingMeeting], now: Date = Date(), calendar: Calendar = .current) -> UpcomingMeeting? {
        let midnight = laterWindow(now: now, calendar: calendar).start
        return meetings.filter { $0.start >= midnight }.min { $0.start < $1.start }
    }

    /// Whether the days ahead must be read again because the calendar changed.
    /// Only a calendar change counts: the minute timer asking for a read
    /// while one is under way mustn't make the two-week read due early.
    struct LaterFreshness {
        private(set) var stale = true
        /// The calendar changed while a read was under way, so what it
        /// found may already be out of date.
        private var changedMidRead = false

        mutating func calendarChanged(whileReading: Bool) {
            stale = true
            if whileReading { changedMidRead = true }
        }

        mutating func farReadFinished() {
            stale = changedMidRead
            changedMidRead = false
        }

        /// A read without the days ahead finished; a change during it
        /// already left them stale.
        mutating func nearReadFinished() { changedMidRead = false }
    }

    /// The next meeting after today with the day to head it, or nil once
    /// it's no longer after today (just past midnight, before the next read
    /// moves it into today's list).
    static func laterRow(_ later: UpcomingMeeting?, now: Date = Date(), calendar: Calendar = .current,
                         locale: Locale = .current) -> (meeting: UpcomingMeeting, day: String)? {
        guard let later, let day = UpcomingMeeting.dayLabel(for: later.start, now: now, calendar: calendar, locale: locale) else { return nil }
        return (later, day)
    }

    /// The far read is due the first time, after the calendar changed, on a
    /// new day, and otherwise every fifteen minutes.
    static func shouldReadLater(lastRead: Date?, stale: Bool, now: Date = Date(), calendar: Calendar = .current) -> Bool {
        guard let lastRead, !stale else { return true }
        if !calendar.isDate(lastRead, inSameDayAs: now) { return true }
        return now.timeIntervalSince(lastRead) >= 15 * 60
    }

    /// The meeting worth putting in front of the user: one that's on now,
    /// or the next one if it starts within the hour.
    var next: UpcomingMeeting? {
        let now = Date()
        return meetings.first { $0.isNow(at: now) || $0.start.timeIntervalSince(now) <= 3600 }
    }

    func start() {
        guard timer == nil else { return }
        refresh()
        // The minute tick keeps "in 9 min" right; the two-week read rides along only when due.
        let timer = Timer(timeInterval: 60, repeats: true) { [weak self] _ in self?.read() }
        timer.tolerance = 10
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
        observer = NotificationCenter.default.addObserver(forName: .EKEventStoreChanged, object: nil, queue: .main) { [weak self] _ in
            self?.refresh()
        }
    }

    /// Read the calendar now, the days ahead included: something changed, or
    /// a page that shows meetings just opened.
    func refresh() {
        laterFreshness.calendarChanged(whileReading: reading)
        read()
    }

    private func read() {
        // For development: draw the app with a meeting about to start.
        if ProcessInfo.processInfo.environment["FNSPEAK_PREVIEW_MEETING"] != nil {
            hasCalendarAccess = true
            meetings = [UpcomingMeeting(id: "preview", title: "Weekly sync", start: Date().addingTimeInterval(8 * 60),
                                        end: Date().addingTimeInterval(38 * 60),
                                        joinURL: URL(string: "https://us02web.zoom.us/j/8123456789"))]
            today = meetings
            let tomorrow = Self.laterWindow().start.addingTimeInterval(9.5 * 3600)
            later = UpcomingMeeting(id: "preview-later", title: "Design review", start: tomorrow,
                                    end: tomorrow.addingTimeInterval(45 * 60),
                                    joinURL: URL(string: "https://meet.google.com/abc-defg-hij"))
            return
        }
        if reading {
            readAgain = true
            return
        }
        reading = true
        let access = MeetingCalendar.hasAccess
        let readLater = access && Self.shouldReadLater(lastRead: laterReadAt, stale: laterFreshness.stale)
        // Reading the calendar can take a moment with many accounts.
        DispatchQueue.global(qos: .utility).async {
            let found = access ? MeetingCalendar.upcoming() : []
            let now = Date()
            let midnight = Self.laterWindow(now: now).start
            let rest = access ? MeetingCalendar.upcoming(within: midnight.timeIntervalSince(now) / 3600, limit: 6, at: now) : []
            let ahead = readLater ? Self.nextAfterToday(
                MeetingCalendar.upcoming(starting: Self.laterWindow(now: now), limit: 1, at: now), now: now) : nil
            DispatchQueue.main.async {
                if self.hasCalendarAccess != access { self.hasCalendarAccess = access }
                if self.today != rest { self.today = rest }
                if self.meetings != found { self.meetings = found }
                if readLater {
                    self.laterReadAt = now
                    // A calendar change that came in mid-read is read again below.
                    self.laterFreshness.farReadFinished()
                    if self.later != ahead { self.later = ahead }
                } else {
                    self.laterFreshness.nearReadFinished()
                    if !access || self.later.map({ $0.start < midnight }) == true {
                        // No calendar any more, or midnight passed and it's one of today's now.
                        self.later = nil
                        self.laterFreshness.calendarChanged(whileReading: false)
                    }
                }
                self.reading = false
                if self.readAgain {
                    self.readAgain = false
                    self.read()
                }
            }
        }
    }

    /// Ask macOS for the calendar, or open its settings if that was refused.
    func connectCalendar() {
        if EKEventStore.authorizationStatus(for: .event) == .notDetermined {
            MeetingCalendar.requestAccessIfNeeded { [weak self] in self?.refresh() }
        } else if !MeetingCalendar.hasAccess,
                  let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars") {
            NSWorkspace.shared.open(url)
        }
    }

    /// Where Google, Microsoft and other calendar accounts are added to macOS.
    static func openInternetAccounts() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.Internet-Accounts-Settings.extension") {
            NSWorkspace.shared.open(url)
        }
    }
}
