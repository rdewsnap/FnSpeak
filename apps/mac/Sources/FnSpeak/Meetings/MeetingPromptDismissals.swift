// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// The meeting prompts on the pill that were closed or used, so one stays
/// closed for that meeting however often the detector looks again, and a
/// different meeting still gets its prompt.
///
/// A calendar meeting is known by its occurrence: the event and its start,
/// so closing today's standup leaves tomorrow's alone, and closing it from
/// the "starts in 5 min" prompt also covers the call prompt once it starts.
/// A call off the calendar has no id that lasts (the detector names a new
/// one each time it notices the call), so it's known by its name, and stays
/// closed while it keeps being seen, with short gaps allowed.
struct MeetingPromptDismissals {
    enum Subject: Hashable {
        /// One occurrence of a calendar event, as `occurrenceKey` writes it.
        case occurrence(String)
        /// A call noticed with nothing on the calendar, by its name ("zoom.us call").
        case call(String)

        /// What a call the detector noticed is about.
        static func of(_ event: MeetingCalendar.Event) -> Subject {
            event.id.hasPrefix("call-") ? .call(event.title)
                : .occurrence(MeetingPromptDismissals.occurrenceKey(eventId: event.id, start: event.start))
        }

        /// What a meeting on the calendar is about. Its id is already the occurrence.
        static func of(_ meeting: UpcomingMeeting) -> Subject { .occurrence(meeting.id) }
    }

    /// The event and when this occurrence starts, the way `UpcomingMeeting.id` is written.
    static func occurrenceKey(eventId: String, start: Date) -> String {
        "\(eventId)@\(Int(start.timeIntervalSince1970))"
    }

    /// How long a call off the calendar can go unseen (the mic quiet for a
    /// check, a window title missed) and still be the same call.
    static let callGap: TimeInterval = 10 * 60

    private var occurrences: Set<String> = []
    /// Closed calls by name, and when each was last seen.
    private var calls: [String: Date] = [:]

    /// Whether the prompt for `subject` may show at `now`.
    func shouldShow(_ subject: Subject, at now: Date) -> Bool {
        switch subject {
        case .occurrence(let key):
            return !occurrences.contains(key)
        case .call(let name):
            guard let seen = calls[name] else { return true }
            return now.timeIntervalSince(seen) > Self.callGap
        }
    }

    /// The prompt was closed, or its button used.
    mutating func dismiss(_ subject: Subject, at now: Date) {
        switch subject {
        case .occurrence(let key): occurrences.insert(key)
        case .call(let name): calls[name] = now
        }
    }

    /// The call is still there. A closed call that's still going stays
    /// closed; one seen again after the gap is a new call and isn't touched.
    mutating func seen(_ subject: Subject, at now: Date) {
        guard case .call(let name) = subject, !shouldShow(subject, at: now) else { return }
        calls[name] = max(calls[name] ?? now, now)
    }
}
