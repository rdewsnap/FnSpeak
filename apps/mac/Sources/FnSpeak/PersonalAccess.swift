// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Contacts
import EventKit

/// The one place the app asks whether it may read Calendar and Contacts.
/// Every reader (meeting naming, upcoming meetings and their join links,
/// reminders, calendar accounts, notes added to events, the vocabulary
/// indexer) checks access here before touching EventKit or Contacts. On a
/// stand-in run the answer is "refused" unless FNSPEAK_STANDIN_PERSONAL_DATA=1,
/// so no real events or names reach a test run or its snapshots, and no
/// permission prompt appears. The projects folder scan (folder names from
/// ~/Projects or the chosen folder) goes through here too.
enum PersonalAccess {
    static func readsProjects(allowed: Bool = TestData.readsPersonalData()) -> Bool {
        allowed
    }

    static func calendarStatus(allowed: Bool = TestData.readsPersonalData()) -> EKAuthorizationStatus {
        allowed ? EKEventStore.authorizationStatus(for: .event) : .denied
    }

    static func contactsStatus(allowed: Bool = TestData.readsPersonalData()) -> CNAuthorizationStatus {
        allowed ? CNContactStore.authorizationStatus(for: .contacts) : .denied
    }
}
