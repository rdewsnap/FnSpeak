// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Contacts
import EventKit
import Foundation

/// The calendar event a meeting is, for its title and participants. Reads
/// only; never asks for access by itself unless told to.
enum MeetingCalendar {
    struct Event: Equatable {
        let id: String
        let title: String
        let attendees: [String]
        let start: Date
        let end: Date
    }

    private static let store = EKEventStore()

    /// Posted when the calendar database changes.
    static let changed = Notification.Name.EKEventStoreChanged

    /// How far ahead a meeting started early still finds its event.
    static let lookAhead: TimeInterval = 15 * 60
    /// How far back and ahead an event is looked for by the call's link: an
    /// invite for tomorrow whose link is being used today still counts.
    static let linkSearchBack: TimeInterval = 24 * 3600
    static let linkSearchAhead: TimeInterval = 14 * 24 * 3600

    static var hasAccess: Bool {
        EKEventStore.authorizationStatus(for: .event) == .fullAccess
    }

    /// Asks for calendar access if it hasn't been asked yet.
    static func requestAccessIfNeeded(_ completion: @escaping () -> Void) {
        guard EKEventStore.authorizationStatus(for: .event) == .notDetermined else { return completion() }
        store.requestFullAccessToEvents { _, _ in DispatchQueue.main.async(execute: completion) }
    }

    // MARK: - Choosing, over plain values

    /// What choosing an event needs to know about one, without EventKit.
    struct Candidate: Equatable {
        var start: Date
        var end: Date
        var isAllDay = false
        var isFree = false
        var isCancelled = false
        /// Its account isn't switched off on the Connectors page.
        var accountInUse = true
        /// The call links in its URL, location and notes.
        var links: Set<MeetingLink> = []
    }

    /// Events in the time window that weren't taken, by why. Each is
    /// counted once, under the first reason that applies.
    struct Skipped: Equatable {
        var cancelled = 0
        var allDay = 0
        var free = 0
        var accountOff = 0

        var total: Int { cancelled + allDay + free + accountOff }
    }

    enum Choice: Equatable {
        /// Its link is the call's: the strongest evidence there is.
        case byLink(Int)
        /// Under way now; the one that started most recently.
        case inProgress(Int)
        /// Starting within the look-ahead; the soonest.
        case upcoming(Int)
        case none(Skipped)

        var index: Int? {
            switch self {
            case .byLink(let i), .inProgress(let i), .upcoming(let i): return i
            case .none: return nil
            }
        }
    }

    /// The event a meeting starting `now` is, by time: one under way wins
    /// (the most recently started), else the soonest starting within
    /// `lookAhead`. All-day, free, cancelled events and accounts switched
    /// off don't count.
    static func chooseByTime(_ events: [Candidate], now: Date, lookAhead: TimeInterval = lookAhead) -> Choice {
        var skipped = Skipped()
        var running: (index: Int, start: Date)?
        var soonest: (index: Int, start: Date)?
        for (index, event) in events.enumerated() where event.start <= now.addingTimeInterval(lookAhead) && event.end > now {
            if event.isCancelled { skipped.cancelled += 1; continue }
            if event.isAllDay { skipped.allDay += 1; continue }
            if event.isFree { skipped.free += 1; continue }
            if !event.accountInUse { skipped.accountOff += 1; continue }
            if event.start <= now {
                if running == nil || event.start > running!.start { running = (index, event.start) }
            } else if soonest == nil || event.start < soonest!.start {
                soonest = (index, event.start)
            }
        }
        if let running { return .inProgress(running.index) }
        if let soonest { return .upcoming(soonest.index) }
        return .none(skipped)
    }

    /// The event whose call link is one of `open`, the calls on screen. A
    /// recurring meeting shares its link across occurrences, so the one
    /// nearest `now` is taken. Cancelled events and accounts switched off
    /// don't count; all-day and free ones do, since the link says enough.
    static func chooseByLink(_ events: [Candidate], open: Set<MeetingLink>, now: Date) -> Int? {
        guard !open.isEmpty else { return nil }
        func distance(_ event: Candidate) -> TimeInterval {
            if event.start <= now && now < event.end { return 0 }
            return min(abs(event.start.timeIntervalSince(now)), abs(event.end.timeIntervalSince(now)))
        }
        return events.indices
            .filter { !events[$0].isCancelled && events[$0].accountInUse && !events[$0].links.isDisjoint(with: open) }
            .min { (distance(events[$0]), events[$0].start) < (distance(events[$1]), events[$1].start) }
    }

    /// A link match beats a time match; otherwise the time match stands.
    static func choose(byTime: [Candidate], byLink: [Candidate], open: Set<MeetingLink>, now: Date) -> Choice {
        if let index = chooseByLink(byLink, open: open, now: now) { return .byLink(index) }
        return chooseByTime(byTime, now: now)
    }

    // MARK: - Saying why

    /// What a look for the meeting's event found, for the log.
    enum Outcome: Equatable {
        case attached(Choice, attendees: Int)
        case noAccess(String)
        case none(Skipped, linkSearched: Bool)
    }

    /// One line for the log: no titles, names, links or addresses, only
    /// what happened and counts.
    static func describe(_ outcome: Outcome) -> String {
        switch outcome {
        case .attached(let choice, let attendees):
            let how: String
            switch choice {
            case .byLink: how = "by meeting link"
            case .inProgress: how = "in progress"
            case .upcoming: how = "starting within \(Int(lookAhead / 60)) minutes"
            case .none: how = "?"
            }
            return "calendar event attached \(how), \(attendees) attendee\(attendees == 1 ? "" : "s")"
        case .noAccess(let status):
            return "no calendar event: calendar access not granted (\(status))"
        case .none(let skipped, let linkSearched):
            var line = "no calendar event now or in the next \(Int(lookAhead / 60)) minutes"
            if skipped.total > 0 {
                let parts = [(skipped.cancelled, "cancelled"), (skipped.allDay, "all-day"), (skipped.free, "marked free"),
                             (skipped.accountOff, "account switched off")]
                    .filter { $0.0 > 0 }.map { "\($0.0) \($0.1)" }
                line += "; skipped \(skipped.total): \(parts.joined(separator: ", "))"
            }
            line += linkSearched ? "; no event with the open call's link" : "; no call link on screen to match"
            return line
        }
    }

    // MARK: - EventKit

    /// The event in progress now; when several overlap, the one that
    /// started most recently. Within a minute of starting counts as now.
    static func current(at now: Date = Date()) -> Event? {
        guard hasAccess else { return nil }
        let events = store.events(matching: store.predicateForEvents(
            withStart: now.addingTimeInterval(-12 * 3600), end: now.addingTimeInterval(60), calendars: nil))
        guard let index = chooseByTime(events.map(candidate), now: now, lookAhead: 60).index else { return nil }
        return event(events[index])
    }

    /// Look for the event a meeting starting (or recording) at `now` is:
    /// by the links of the calls on screen first, then by time.
    static func lookup(at now: Date = Date(), open: Set<MeetingLink>) -> (event: Event?, outcome: Outcome) {
        let status = EKEventStore.authorizationStatus(for: .event)
        guard status == .fullAccess else { return (nil, .noAccess(describe(status))) }
        let near = store.events(matching: store.predicateForEvents(
            withStart: now.addingTimeInterval(-12 * 3600), end: now.addingTimeInterval(lookAhead), calendars: nil))
        let wide = open.isEmpty ? [] : store.events(matching: store.predicateForEvents(
            withStart: now.addingTimeInterval(-linkSearchBack), end: now.addingTimeInterval(linkSearchAhead), calendars: nil))
        let choice = choose(byTime: near.map(candidate), byLink: wide.map { candidate($0, withLinks: true) }, open: open, now: now)
        let found: EKEvent
        switch choice {
        case .byLink(let i): found = wide[i]
        case .inProgress(let i), .upcoming(let i): found = near[i]
        case .none(let skipped): return (nil, .none(skipped, linkSearched: !open.isEmpty))
        }
        let event = event(found, named: true)
        return (event, .attached(choice, attendees: event.attendees.count))
    }

    private static func describe(_ status: EKAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: return "not asked yet"
        case .denied: return "denied"
        case .restricted: return "restricted"
        case .writeOnly: return "add-only"
        case .fullAccess: return "granted"
        @unknown default: return "unknown"
        }
    }

    private static func candidate(_ event: EKEvent) -> Candidate {
        candidate(event, withLinks: false)
    }

    private static func candidate(_ event: EKEvent, withLinks: Bool) -> Candidate {
        var links = Set<MeetingLink>()
        if withLinks {
            let text = [event.url?.absoluteString, event.location, event.notes].compactMap { $0 }.joined(separator: "\n")
            links = MeetingLink.links(in: text)
        }
        return Candidate(start: event.startDate, end: event.endDate, isAllDay: event.isAllDay, isFree: event.availability == .free,
                         isCancelled: event.status == .canceled, accountInUse: CalendarAccounts.isUsed(event.calendar), links: links)
    }

    /// `named` looks invitees up in Contacts too, so keep it off the main thread.
    private static func event(_ event: EKEvent, named: Bool = false) -> Event {
        Event(
            id: event.calendarItemIdentifier,
            title: event.title?.trimmingCharacters(in: .whitespaces).nilIfEmpty ?? "Meeting",
            attendees: attendees(of: event, named: named),
            start: event.startDate,
            end: event.endDate
        )
    }

    private static func attendees(of event: EKEvent, named: Bool) -> [String] {
        let people = (event.attendees ?? []).filter { !$0.isCurrentUser }.map {
            (name: $0.name, email: $0.url.absoluteString.replacingOccurrences(of: "mailto:", with: ""))
        }
        let me = [NSFullUserName()] + (event.attendees ?? []).filter(\.isCurrentUser).compactMap(\.name)
        return attendeeNames(people, me: me, title: event.title ?? "", contact: named ? contactName : { _ in nil })
    }

    /// What to call each invitee: the name on the invite, else the one in
    /// Contacts for their address, else the one the title gives them, else
    /// the address. Google often has only the address, or repeats it as the name.
    static func attendeeNames(_ people: [(name: String?, email: String)], me: [String], title: String,
                              contact: (String) -> String?) -> [String] {
        // A name in the title that's the user's own, or an invitee's whose name is known, isn't anyone else's.
        let known = Set((me + people.compactMap(\.name)).filter { !$0.contains("@") }
            .compactMap { $0.split(separator: " ").first?.lowercased() })
        let inTitle = namesPaired(in: title).filter { !known.contains($0.lowercased()) }
        func startsWith(_ name: String, _ email: String) -> Bool { email.lowercased().hasPrefix(name.lowercased()) }
        var seen = Set<String>()
        var names: [String] = []
        for person in people {
            let given = person.name?.trimmingCharacters(in: .whitespaces).nilIfEmpty
            let name: String
            if let given, !given.contains("@") {
                name = given
            } else {
                let email = person.email.contains("@") ? person.email : given ?? person.email
                name = contact(email)
                    ?? inTitle.first { word in startsWith(word, email) && people.filter { startsWith(word, $0.email) }.count == 1 }
                    ?? email
            }
            if !name.isEmpty, seen.insert(name.lowercased()).inserted { names.append(name) }
        }
        return names
    }

    /// The names a title pairs up: "Sam x Ana", "Ana <> Sam", "1:1 with Sam".
    /// Only a capitalised word of three letters or more right beside the
    /// joining word or sign counts.
    private static func namesPaired(in title: String) -> [String] {
        var spaced = title
        for sign in ["<>", "/", "&", "+", "|", "×"] { spaced = spaced.replacingOccurrences(of: sign, with: " \(sign) ") }
        let words = spaced.split(separator: " ").map(String.init)
        let joins: Set<String> = ["x", "<>", "/", "&", "+", "|", "×", "and", "with"]
        return words.indices.filter { i in
            let word = words[i]
            return word.count >= 3 && word.allSatisfy(\.isLetter) && word.first!.isUppercase
                && ((i > 0 && joins.contains(words[i - 1].lowercased())) || (i + 1 < words.count && joins.contains(words[i + 1].lowercased())))
        }.map { words[$0] }
    }

    private static let contacts = CNContactStore()

    /// The name in Contacts for an address, if Contacts is connected.
    /// Never asks for access.
    private static func contactName(_ email: String) -> String? {
        guard Preferences.shared.indexContacts, CNContactStore.authorizationStatus(for: .contacts) == .authorized else { return nil }
        let keys = [CNContactGivenNameKey, CNContactFamilyNameKey] as [CNKeyDescriptor]
        let found = try? contacts.unifiedContacts(matching: CNContact.predicateForContacts(matchingEmailAddress: email), keysToFetch: keys)
        return found?.lazy
            .map { [$0.givenName, $0.familyName].filter { !$0.isEmpty }.joined(separator: " ") }
            .first { !$0.isEmpty }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
