// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import XCTest
@testable import FnSpeak

final class MeetingsSettingsTests: XCTestCase {
    // MARK: The section's state

    func testOffWhateverIsInstalled() {
        XCTAssertEqual(MeetingsSectionState.of(enabled: false, missing: []), .off)
        XCTAssertEqual(MeetingsSectionState.of(enabled: false, missing: [.whisper]), .off)
        XCTAssertFalse(MeetingsSectionState.off.isActive)
    }

    func testOnOffersTheDownloadFirst() {
        XCTAssertEqual(MeetingsSectionState.of(enabled: true, missing: [.whisper, .speakers]), .needsDownload([.whisper, .speakers]))
        XCTAssertEqual(MeetingsSectionState.of(enabled: true, missing: []), .ready)
        XCTAssertTrue(MeetingsSectionState.ready.isActive)
        XCTAssertTrue(MeetingsSectionState.needsDownload([.speakers]).isActive)
    }

    func testTheDownloadIsWhatThePillOffersForAMeeting() {
        // The same set switching meetings on downloads: no cleanup model on
        // Cloud, which writes summaries itself; a summary model on Local
        // when the cleanup model there can't write them.
        XCTAssertEqual(MeetingsSectionState.missing(usesCloud: true, mode: "local", lacksSummaryModel: true) { _ in false },
                       [.whisper, .speakers])
        XCTAssertEqual(MeetingsSectionState.missing(usesCloud: false, mode: "local", lacksSummaryModel: true) { _ in false },
                       [.whisper, .speakers, .general])
        XCTAssertEqual(MeetingsSectionState.missing(usesCloud: false, mode: "local", lacksSummaryModel: false) { $0 != .speakers },
                       [.speakers])
        XCTAssertEqual(MeetingsSectionState.missing(usesCloud: false, mode: "local", lacksSummaryModel: true) { _ in true }, [])
    }

    // MARK: Reminder lead times

    func testLeadTimes() {
        XCTAssertEqual(MeetingReminderLead.choices, [0, 1, 5, 10])
        XCTAssertEqual(MeetingReminderLead.label(0), "When it starts")
        XCTAssertEqual(MeetingReminderLead.label(1), "1 min before")
        XCTAssertEqual(MeetingReminderLead.label(10), "10 min before")
        XCTAssertEqual(MeetingReminderLead.nearest(4), 5)
        XCTAssertEqual(MeetingReminderLead.nearest(30), 10)
        XCTAssertEqual(MeetingReminderLead.nearest(-3), 0)
    }

    // MARK: When reminders go out

    private let start = Date(timeIntervalSince1970: 1_800_000_000)

    private func meeting(_ id: String = "e1", at start: Date? = nil, link: Bool = false) -> UpcomingMeeting {
        let begins = start ?? self.start
        return UpcomingMeeting(id: id, title: "Weekly sync", start: begins, end: begins.addingTimeInterval(1800),
                               joinURL: link ? URL(string: "https://meet.example.com/abc") : nil)
    }

    func testDueFromTheLeadTimeUntilAMinuteIn() {
        let m = meeting()
        XCTAssertTrue(MeetingReminders.due([m], minutes: 5, now: start.addingTimeInterval(-6 * 60), sent: []).isEmpty)
        XCTAssertEqual(MeetingReminders.due([m], minutes: 5, now: start.addingTimeInterval(-5 * 60), sent: []), [m])
        XCTAssertEqual(MeetingReminders.due([m], minutes: 5, now: start.addingTimeInterval(-30), sent: []), [m])
        XCTAssertTrue(MeetingReminders.due([m], minutes: 5, now: start.addingTimeInterval(61), sent: []).isEmpty)
    }

    func testWhenItStartsStillLandsWithAHalfMinuteTimer() {
        let m = meeting()
        XCTAssertTrue(MeetingReminders.due([m], minutes: 0, now: start.addingTimeInterval(-10), sent: []).isEmpty)
        XCTAssertEqual(MeetingReminders.due([m], minutes: 0, now: start.addingTimeInterval(25), sent: []), [m])
    }

    func testEachOccurrenceOnce() {
        let today = meeting()
        let tomorrow = meeting(at: start.addingTimeInterval(86400))
        let sent: Set<String> = [MeetingReminders.key(today)]
        XCTAssertTrue(MeetingReminders.due([today], minutes: 1, now: start, sent: sent).isEmpty)
        // A repeating meeting keeps its id; the next one is still new.
        XCTAssertEqual(MeetingReminders.due([tomorrow], minutes: 1, now: start.addingTimeInterval(86400), sent: sent), [tomorrow])
    }

    func testReminderText() {
        XCTAssertEqual(MeetingReminders.body(for: meeting(), now: start.addingTimeInterval(-5 * 60)), "Starts in 5 minutes.")
        XCTAssertEqual(MeetingReminders.body(for: meeting(), now: start.addingTimeInterval(-60)), "Starts in 1 minute.")
        XCTAssertEqual(MeetingReminders.body(for: meeting(link: true), now: start), "Starting now. Open FnSpeak to join and record it.")
    }

    // MARK: What a finished meeting sends

    private let markdown = """
    # Launch review

    **Date:** Thursday 3 December 2026, 10:00–10:30  \n**Participants:** Sam, Alex  \n
    ## Summary
    - Ship Friday.

    ## Action items
    - [ ] Alex: Tag the release

    ## Transcript

    [00:00:00] Me: So the launch is Friday  \n[00:00:09] Others: Sounds good  \n
    """

    func testBothIsTheWholeExportAsBefore() {
        XCTAssertEqual(MeetingSendContent.both.select(from: markdown), markdown)
        XCTAssertEqual(MeetingSendContent.stored("nonsense"), .both)
        XCTAssertEqual(MeetingSendContent.stored("summary"), .summary)
    }

    func testSummaryStopsBeforeTheTranscript() {
        let summary = MeetingSendContent.summary.select(from: markdown)
        XCTAssertTrue(summary.hasPrefix("# Launch review"))
        XCTAssertTrue(summary.contains("- Ship Friday."))
        XCTAssertTrue(summary.contains("Alex: Tag the release"))
        XCTAssertFalse(summary.contains("## Transcript"))
        XCTAssertFalse(summary.contains("launch is Friday"))
    }

    func testTranscriptKeepsTheHeadingAndDate() {
        let transcript = MeetingSendContent.transcript.select(from: markdown)
        XCTAssertTrue(transcript.hasPrefix("# Launch review\n**Date:**"))
        XCTAssertTrue(transcript.contains("**Participants:** Sam, Alex"))
        XCTAssertTrue(transcript.contains("## Transcript"))
        XCTAssertTrue(transcript.contains("launch is Friday"))
        XCTAssertFalse(transcript.contains("Ship Friday"))
        XCTAssertFalse(transcript.contains("Action items"))
    }

    func testNoTranscriptSection() {
        let short = "# Quick call\n\n**Date:** today  \n\n## Summary\n- Nothing.\n"
        XCTAssertEqual(MeetingSendContent.summary.select(from: short), short)
        XCTAssertEqual(MeetingSendContent.transcript.select(from: short), "# Quick call\n**Date:** today  \n")
    }
}
