// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ApplicationServices
import XCTest
@testable import FnSpeak

/// Slow work that used to run on the main thread: that it's off it, and that
/// what comes back is still right.
final class OffMainThreadTests: XCTestCase {
    // MARK: - Apps that don't answer

    func testOneTimeoutSparesTheRestOfTheRun() {
        var apps = StalledApps()
        let now = Date()
        apps.note(10, code: .cannotComplete, took: 1.5, now: now)
        XCTAssertTrue(apps.isStalled(10, now: now.addingTimeInterval(0.1)))
        XCTAssertFalse(apps.isStalled(11, now: now), "only the app that hung")
        XCTAssertFalse(apps.isStalled(10, now: now.addingTimeInterval(0.4)), "asked again next time")
    }

    func testAQuickRefusalOrASlowAnswerIsNotAStall() {
        var apps = StalledApps()
        apps.note(10, code: .cannotComplete, took: 0.01)
        apps.note(11, code: .success, took: 1.4)
        XCTAssertTrue(apps.isEmpty)
    }

    // MARK: - Watching for edits

    private let typed = "Lunch with Zorbeks on Tuesday."
    private let fixed = "Lunch with Zorbex on Tuesday."

    /// Another app's text field, as the watcher's thread sees it.
    private final class Field: @unchecked Sendable {
        private let lock = NSLock()
        private var text: String
        private var wait: TimeInterval = 0
        private var main = false
        // Process 1 is never FnSpeak's own.
        let element = AXUIElementCreateApplication(1)

        init(_ text: String) { self.text = text }

        func set(_ text: String, wait: TimeInterval = 0) {
            lock.lock()
            self.text = text
            self.wait = wait
            lock.unlock()
        }

        var readOnMain: Bool { lock.lock(); defer { lock.unlock() }; return main }

        func read() -> String {
            lock.lock()
            if Thread.isMainThread { main = true }
            let (text, wait) = (text, wait)
            lock.unlock()
            if wait > 0 { Thread.sleep(forTimeInterval: wait) }
            return text
        }

        func reader(ours: Bool = false) -> EditWatcher.Reader {
            EditWatcher.Reader(focused: { self.element }, value: { _ in self.read() }, caret: { _ in nil }, focusIsOurs: { ours })
        }
    }

    private func spin(_ seconds: TimeInterval) { RunLoop.main.run(until: Date().addingTimeInterval(seconds)) }

    func testEditsAreReadOffTheMainThreadAndStillCaught() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader())
        var edit: EditWatcher.Edit?
        watcher.onEdit = { edit = $0 }
        watcher.snapshot(typed, raw: false)
        spin(0.3)
        field.set(fixed)
        spin(1.8)
        let done = expectation(description: "looked")
        watcher.finish { done.fulfill() }
        wait(for: [done], timeout: 3)
        XCTAssertEqual(edit?.edited, fixed)
        XCTAssertFalse(field.readOnMain)
    }

    /// The next dictation starts while the app is hung.
    func testAHungAppDoesNotHoldUpTheNextDictation() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader())
        var edits = 0
        watcher.onEdit = { _ in edits += 1 }
        watcher.snapshot(typed, raw: false)
        spin(0.3)
        field.set(fixed, wait: 1.3)
        let done = expectation(description: "looked")
        let start = Date()
        watcher.finish { done.fulfill() }
        XCTAssertLessThan(Date().timeIntervalSince(start), 0.5)
        wait(for: [done], timeout: 5)
        XCTAssertEqual(edits, 0, "an answer that late may already hold the next dictation")
    }

    func testFnSpeaksOwnFieldsAreReadOnTheMainThread() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader(ours: true))
        watcher.snapshot(typed, raw: false)
        XCTAssertTrue(field.readOnMain)
        var over = false
        watcher.finish { over = true }
        XCTAssertTrue(over)
    }

    func testFinishingWithNothingWatchedIsImmediate() {
        var over = false
        EditWatcher(reader: Field("").reader()).finish { over = true }
        XCTAssertTrue(over)
    }

    // MARK: - Looking for calls

    private let zoom = MeetingDetector.App(bundleId: "us.zoom.xos", name: "Zoom") { ["Zoom Meeting"] }
    private let event = MeetingCalendar.Event(id: "e", title: "Plinth", attendees: [], start: Date(timeIntervalSince1970: 1000),
                                              end: Date(timeIntervalSince1970: 2000))

    private func look(event: MeetingCalendar.Event? = nil, suggested: Set<String> = [], dictating: Bool = false, mic: Bool = true,
                      front: MeetingDetector.App? = nil, running: [MeetingDetector.App] = []) -> MeetingDetector.Sight {
        MeetingDetector.look(event: { event }, suggested: suggested, dictating: dictating, micInUse: { mic }, front: front, running: running)
    }

    func testACalendarMeetingLooksForACallUnlessAlreadySuggested() {
        XCTAssertEqual(look(event: event, mic: false, front: zoom), .event(event, app: "Zoom"))
        XCTAssertEqual(look(event: event, running: [zoom]), .event(event, app: "Zoom"))
        XCTAssertEqual(look(event: event, mic: false, running: [zoom]), .event(event, app: nil))
        let key = MeetingPromptDismissals.occurrenceKey(eventId: event.id, start: event.start)
        XCTAssertEqual(look(event: event, suggested: [key], front: zoom), .event(event, app: nil))
    }

    func testAnUnscheduledCallNeedsTheMicAndNoDictation() {
        XCTAssertEqual(look(running: [zoom]), .unscheduled(app: "Zoom"))
        XCTAssertEqual(look(mic: false, running: [zoom]), .unscheduled(app: nil))
        XCTAssertEqual(look(dictating: true, running: [zoom]), .unscheduled(app: nil))
    }

    // MARK: - AppleScript

    func testScriptErrorsAreRead() {
        XCTAssertEqual(AppleScriptRunner.failure(from: "6:16: execution error: Not allowed (to ask) Notes. (-1743)\n"),
                       .init(code: -1743, message: "Not allowed (to ask) Notes."))
        XCTAssertEqual(AppleScriptRunner.failure(from: "0:3: syntax error: Expected end of line. (-2741)"),
                       .init(code: -2741, message: "Expected end of line."))
        XCTAssertEqual(AppleScriptRunner.failure(from: ""), .init(code: 0, message: "unknown error"))
    }

    private func run(_ script: String, timeout: TimeInterval = 20) -> AppleScriptRunner.Failure? {
        let done = expectation(description: "ran")
        var failure: AppleScriptRunner.Failure?
        AppleScriptRunner.run(script, timeout: timeout) {
            XCTAssertTrue(Thread.isMainThread)
            failure = $0
            done.fulfill()
        }
        wait(for: [done], timeout: 30)
        return failure
    }

    func testAScriptThatWorksAndOneThatFails() {
        XCTAssertNil(run("return \"é\""))
        XCTAssertEqual(run("error \"Nope é\" number -1743"), .init(code: -1743, message: "Nope é"))
    }

    func testAScriptThatNeverEndsIsGivenUpOn() {
        let start = Date()
        XCTAssertEqual(run("delay 60", timeout: 1)?.code, -1712)
        XCTAssertLessThan(Date().timeIntervalSince(start), 15)
    }

    // MARK: - Folders and sync

    func testAFolderIsCheckedOffTheMainThread() {
        let changed = expectation(description: "changed")
        let monitor = FolderHealthMonitor(check: { _ in
            XCTAssertFalse(Thread.isMainThread)
            return .missing
        }, changed: { changed.fulfill() })
        XCTAssertEqual(monitor.health(of: "/plinth"), .ok)
        wait(for: [changed], timeout: 5)
        XCTAssertEqual(monitor.health(of: "/plinth"), .missing)
        XCTAssertEqual(monitor.health(of: ""), .notChosen)
    }

    func testFingerprintsTakenTogetherMatchOnesTakenSingly() {
        let notes = (1...3).map {
            Note(id: $0, createdAt: 1, updatedAt: 2, title: "T\($0)", bodyMd: "Zorbex", source: .quick, meetingId: nil, tags: [], pinned: false)
        }
        let meetings = (1...2).map {
            Meeting(id: $0, startedAt: 1, endedAt: 2, title: "M\($0)", calendarEventId: nil, participants: [], status: .done,
                    summaryMd: nil, actionItems: [], transcriptMd: "Plinth", notesMd: nil, segments: [])
        }
        let done = expectation(description: "hashed")
        DispatchQueue.global().async {
            let (n, m) = (Fingerprint.notes(notes), Fingerprint.meetings(meetings))
            DispatchQueue.main.async {
                XCTAssertEqual(n.count, 3)
                XCTAssertEqual(m.count, 2)
                for note in notes { XCTAssertEqual(n[note.id], Fingerprint.note(note)) }
                for meeting in meetings { XCTAssertEqual(m[meeting.id], Fingerprint.meeting(meeting)) }
                done.fulfill()
            }
        }
        wait(for: [done], timeout: 5)
    }
}
