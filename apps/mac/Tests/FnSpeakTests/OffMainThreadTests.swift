// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices
import XCTest
@testable import FnSpeak

/// Slow work that used to run on the main thread: that it's off it, and that
/// what comes back is still right.
final class OffMainThreadTests: XCTestCase {
    // MARK: - Apps that don't answer

    private let hung = StalledApps.Process(pid: 10, started: 1)
    private let healthy = StalledApps.Process(pid: 11, started: 1)

    func testOneTimeoutSparesTheRestOfTheRun() {
        var apps = StalledApps()
        let now = Date()
        apps.note(hung, code: .cannotComplete, took: 1.5, now: now)
        XCTAssertTrue(apps.isStalled(hung, now: now.addingTimeInterval(0.1)))
        XCTAssertFalse(apps.isStalled(healthy, now: now), "only the app that hung")
        XCTAssertFalse(apps.isStalled(.init(pid: 10, started: 2), now: now), "a new app with the same process id")
        XCTAssertFalse(apps.isStalled(hung, now: now.addingTimeInterval(0.4)), "asked again next time")
    }

    func testAQuickRefusalOrASlowAnswerIsNotAStall() {
        var apps = StalledApps()
        apps.note(hung, code: .cannotComplete, took: 0.01)
        apps.note(healthy, code: .success, took: 1.4)
        XCTAssertTrue(apps.isEmpty)
    }

    /// The user gives up on a hung app and switches while the call waits.
    func testTheAppSwitchedToIsNotTakenForTheOneThatHung() {
        var now = Date()
        let guarded = StallGuard(now: { now })
        var front = hung
        XCTAssertEqual(guarded.call(to: { front }) {
            now += 1.5
            front = healthy
            return .cannotComplete
        }, .cannotComplete)
        XCTAssertEqual(guarded.call(to: { front }) { .success }, .success)
        XCTAssertEqual(guarded.call(to: { hung }) { .success }, .cannotComplete, "the hung one isn't asked")
    }

    func testNothingIsMarkedWhenTheAppIsNotKnown() {
        var now = Date()
        let guarded = StallGuard(now: { now })
        _ = guarded.call(to: { nil }) { now += 1.5; return .cannotComplete }
        XCTAssertEqual(guarded.call(to: { hung }) { .success }, .success)
        XCTAssertEqual(guarded.call(to: { nil }) { .success }, .success)
    }

    func testAProcessIsToldFromTheNextWithItsId() {
        XCTAssertNotNil(StalledApps.Process(pid: getpid()))
        XCTAssertEqual(StalledApps.Process(pid: getpid()), StalledApps.Process(pid: getpid()))
        XCTAssertNil(StalledApps.Process(pid: 0))
        XCTAssertNil(StalledApps.Process(pid: -1))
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
        let element: AXUIElement
        let app: EditWatcher.App
        /// Main thread only, as the watcher asks.
        var front: EditWatcher.App
        var focused: AXUIElement
        var excluded: Set<String> = []
        private var asked: [AXUIElement] = []

        // Process 1 is never FnSpeak's own.
        init(_ text: String, pid: pid_t = 1) {
            self.text = text
            element = AXUIElementCreateApplication(pid)
            focused = element
            app = .init(pid: pid, bundleId: "com.example.plinth")
            front = app
        }

        /// Every field read so far.
        var read: [AXUIElement] { lock.lock(); defer { lock.unlock() }; return asked }

        func set(_ text: String, wait: TimeInterval = 0) {
            lock.lock()
            self.text = text
            self.wait = wait
            lock.unlock()
        }

        var readOnMain: Bool { lock.lock(); defer { lock.unlock() }; return main }

        func read(_ element: AXUIElement) -> String {
            lock.lock()
            asked.append(element)
            if Thread.isMainThread { main = true }
            let (text, wait) = (text, wait)
            lock.unlock()
            if wait > 0 { Thread.sleep(forTimeInterval: wait) }
            return text
        }

        func reader() -> EditWatcher.Reader {
            let (app, element) = (app, element)
            return EditWatcher.Reader(focused: { self.focused }, value: { self.read($0) }, caret: { _ in nil },
                                      focusedIn: { $0 == app.pid ? element : nil }, front: { self.front },
                                      app: { $0 == app.pid ? app : nil }, isExcluded: { self.excluded.contains($0) })
        }
    }

    private func spin(_ seconds: TimeInterval) { RunLoop.main.run(until: Date().addingTimeInterval(seconds)) }

    func testEditsAreReadOffTheMainThreadAndStillCaught() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader())
        var edit: EditWatcher.Edit?
        watcher.onEdit = { edit = $0 }
        watcher.snapshot(typed, raw: false, in: field.app)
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
        watcher.snapshot(typed, raw: false, in: field.app)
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
        let field = Field(typed, pid: getpid())
        let watcher = EditWatcher(reader: field.reader())
        watcher.snapshot(typed, raw: false, in: field.app)
        XCTAssertTrue(field.readOnMain)
        var over = false
        watcher.finish { over = true }
        XCTAssertTrue(over)
    }

    private let other = EditWatcher.App(pid: 2, bundleId: "com.example.private")

    /// FnSpeak coming to the front looks once more at the field left behind.
    func testComingBackToFnSpeakReadsTheOldFieldOffTheMainThread() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader())
        watcher.snapshot(typed, raw: false, in: field.app)
        spin(0.3)
        let before = field.read.count
        field.set(typed, wait: 1)
        field.front = .init(pid: getpid(), bundleId: "com.example.fnspeak")
        let start = Date()
        NSWorkspace.shared.notificationCenter.post(name: NSWorkspace.didActivateApplicationNotification, object: nil)
        XCTAssertLessThan(Date().timeIntervalSince(start), 0.5)
        spin(0.3)
        XCTAssertGreaterThan(field.read.count, before)
        XCTAssertFalse(field.readOnMain)
        withExtendedLifetime(watcher) {}
    }

    /// Focus moves to an excluded app while the first look waits its turn.
    func testOnlyTheFieldTheDictationWentIntoIsRead() {
        let field = Field(typed)
        field.excluded = ["com.example.private"]
        let watcher = EditWatcher(reader: field.reader())
        var edit: EditWatcher.Edit?
        watcher.onEdit = { edit = $0 }
        watcher.snapshot(typed, raw: false, in: field.app)
        field.front = other
        field.focused = AXUIElementCreateApplication(2)
        spin(0.3)
        field.set(fixed)
        spin(1.8)
        watcher.finish()
        spin(0.3)
        XCTAssertFalse(field.read.isEmpty)
        XCTAssertTrue(field.read.allSatisfy { CFEqual($0, field.element) })
        XCTAssertNil(edit)
    }

    func testAnotherAppThanTheOneDictatedIntoIsNotRead() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader())
        watcher.snapshot(typed, raw: false, in: other)
        watcher.snapshot(typed, raw: false, in: nil)
        spin(0.3)
        XCTAssertTrue(field.read.isEmpty)
    }

    /// A panel of an excluded app, over the app in front.
    func testAnExcludedAppsFieldIsNotReadWhateverIsInFront() {
        let field = Field(typed)
        field.front = other
        field.excluded = ["com.example.plinth"]
        let watcher = EditWatcher(reader: field.reader())
        watcher.snapshot(typed, raw: false, in: other)
        spin(0.3)
        XCTAssertTrue(field.read.isEmpty)
    }

    /// `testEditsAreReadOffTheMainThreadAndStillCaught`, with the app excluded at the last.
    func testAnAppExcludedWhileItsFieldIsBeingReadTeachesNothing() {
        let field = Field(typed)
        let watcher = EditWatcher(reader: field.reader())
        var edit: EditWatcher.Edit?
        watcher.onEdit = { edit = $0 }
        watcher.snapshot(typed, raw: false, in: field.app)
        spin(0.3)
        field.set(fixed)
        spin(1.8)
        field.set(fixed, wait: 0.3)
        let done = expectation(description: "looked")
        watcher.finish { done.fulfill() }
        field.excluded = ["com.example.plinth"]
        wait(for: [done], timeout: 3)
        XCTAssertNil(edit)
        let reads = field.read.count
        spin(1)
        XCTAssertEqual(field.read.count, reads)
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

    private func ask(within limit: TimeInterval, taking: TimeInterval, confirm: Bool) -> [Bool] {
        var answers: [Bool] = []
        MeetingDetector.answer(within: limit, {
            XCTAssertFalse(Thread.isMainThread)
            Thread.sleep(forTimeInterval: taking)
            return confirm
        }, {
            XCTAssertTrue(Thread.isMainThread)
            answers.append($0)
        })
        spin(1)
        return answers
    }

    func testTheMeetingButtonIsAnsweredOnceAndInTime() {
        XCTAssertEqual(ask(within: 0.5, taking: 0, confirm: false), [false])
        XCTAssertEqual(ask(within: 0.5, taking: 0, confirm: true), [true])
        XCTAssertEqual(ask(within: 0.2, taking: 0.6, confirm: false), [true], "no call found in time, so it asks")
    }

    // MARK: - AppleScript

    /// What AppleScript makes of a script, as bytes.
    private func result(of script: String) throws -> Data {
        let osascript = Process()
        osascript.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        osascript.arguments = ["-"]
        let (input, output) = (Pipe(), Pipe())
        osascript.standardInput = input
        osascript.standardOutput = output
        try osascript.run()
        try input.fileHandleForWriting.write(contentsOf: Data(script.utf8))
        try input.fileHandleForWriting.close()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        osascript.waitUntilExit()
        return data
    }

    func testTextInAScriptIsOnlyEverText() throws {
        for text in ["plain", "", "say \"hi\"", "back\\slash", "ends in \\", "\\\"", "two\nlines", "cr\rand crlf\r\n.", "tab\tnaïve ¬ 🙂\u{2028}x",
                     "\" & (do shell script \"echo run\") & \"", "\"\nend tell\nerror \"run\" number 5\n--", "\\\" & (error \"run\") & \\\""] {
            XCTAssertEqual(try result(of: "return " + AppleNotes.quoted(text)), Data((text + "\n").utf8), text)
        }
    }

    func testTheNoteScriptQuotesTheFolderAndTheBody() {
        let sneaky = "\" & (do shell script \"echo run\") & \""
        let script = AppleNotes.script(folder: sneaky, body: sneaky + "b")
        XCTAssertEqual(script.components(separatedBy: AppleNotes.quoted(sneaky)).count - 1, 3)
        XCTAssertTrue(script.contains("{body:\(AppleNotes.quoted(sneaky + "b"))}"))
        XCTAssertFalse(script.contains(sneaky))
    }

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

    // MARK: - Folders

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
}
