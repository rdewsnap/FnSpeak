// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices
import UserNotifications

/// Notices when you seem to be on a call and offers to record it. Every
/// 10 seconds while nothing is recording, it checks for a call app (in
/// front, or running with the mic in use) during a calendar event, or for
/// one that's plainly mid-call when the calendar is empty. It only ever
/// suggests; recording starts when you click Start.
final class MeetingDetector: NSObject {
    private static let category = "com.fnspeak.meeting-suggestion"
    private static let startAction = "start"

    /// Native call apps.
    static let callApps: Set<String> = [
        "us.zoom.xos",
        "com.microsoft.teams2",
        "com.microsoft.teams",
        "com.apple.FaceTime",
        "com.tinyspeck.slackmacgap",
        "com.cisco.webexmeetingsapp",
        "Cisco-Systems.Spark",
    ]

    /// Browsers whose window titles can show a call (Meet, Teams on the web).
    private static let browsers = browserBundleIds
    static let browserBundleIds: Set<String> = [
        "com.google.Chrome", "com.apple.Safari", "company.thebrowser.Browser",
        "com.microsoft.edgemac", "com.brave.Browser", "org.mozilla.firefox",
    ]

    /// Window title pieces that mean a browser tab is in a call, and the
    /// service each one is, so the call is named "Google Meet call" and not
    /// after the browser.
    private static let browserCallTitles: [(needle: String, service: String)] = [
        ("Meet - ", "Google Meet"), ("Meet – ", "Google Meet"), ("meet.google.com", "Google Meet"),
        ("Microsoft Teams", "Teams"), ("Zoom Meeting", "Zoom"), ("Whereby", "Whereby"),
    ]

    /// The call service a browser window title shows, or nil for any other tab.
    static func browserCallService(title: String) -> String? {
        browserCallTitles.first { title.contains($0.needle) }?.service
    }

    private weak var controller: MeetingController?
    private let prefs = Preferences.shared
    private var timer: Timer?
    /// Calendar occurrences already suggested, so each is offered once.
    /// Keyed by event and start: a repeating meeting keeps one id for every
    /// occurrence, and tomorrow's must still be offered.
    private var suggested: Set<String> = []
    private var notificationsReady = false
    /// Checks in a row that looked like a call with nothing on the calendar.
    private var unscheduledChecks = 0
    private var offeredUnscheduled = false
    /// The call off the calendar last offered, and when it was last seen.
    private var lastUnscheduled: (name: String, seen: Date)?
    /// Where the calendar and the apps' windows are read: either can take
    /// seconds, so never on the main thread.
    private static let looks = DispatchQueue(label: "com.fnspeak.call-detector", qos: .utility)
    /// A look is out, so this check leaves it to that one.
    private var looking = false
    /// Bumped by `stop`, so a look already out lands nowhere.
    private var generation = 0

    init(controller: MeetingController) {
        self.controller = controller
    }

    func start() {
        guard timer == nil else { return }
        setUpNotifications()
        let timer = Timer(timeInterval: 10, repeats: true) { [weak self] _ in self?.check() }
        timer.tolerance = 2
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    /// Meetings were switched off: stop looking, and take back a call on offer.
    func stop() {
        timer?.invalidate()
        timer = nil
        generation += 1
        looking = false
        unscheduledChecks = 0
        lastUnscheduled = nil
        if offeredUnscheduled {
            offeredUnscheduled = false
            controller?.onCallDetected?(nil)
        }
    }

    private func check() {
        // A Mac that can't transcribe a meeting doesn't suggest recording one.
        guard prefs.meetingAutoDetect, let controller, controller.offersRecording else { return }
        guard controller.phase == .idle else {
            // Recording it counts as seeing it: after a long recording the call
            // isn't offered as new the moment the mic goes quiet for a check.
            if lastUnscheduled != nil { lastUnscheduled?.seen = Date() }
            return
        }
        guard !looking else { return }
        looking = true
        let current = generation
        let front = NSWorkspace.shared.frontmostApplication.flatMap(Self.app)
        let running = Self.appsThatCanShowACall().compactMap(Self.app)
        let suggested = suggested
        let dictating = controller.isDictating?() == true
        Self.looks.async {
            let sight = Self.look(
                event: { MeetingCalendar.hasAccess ? MeetingCalendar.current() : nil },
                suggested: suggested, dictating: dictating,
                micInUse: { MeetingAudio.micInUseSomewhere }, front: front, running: running)
            DispatchQueue.main.async { [weak self] in
                guard let self, self.generation == current else { return }
                self.looking = false
                self.saw(sight)
            }
        }
    }

    /// What one look found.
    enum Sight: Equatable {
        /// Something on the calendar now, and the call app in use, if it was
        /// looked for: not once the event has been suggested.
        case event(MeetingCalendar.Event, app: String?)
        /// Nothing on the calendar, and the app that's plainly in a call.
        case unscheduled(app: String?)
    }

    /// Reads the calendar and then only as many windows as it has to.
    /// Blocks on busy apps, so keep it off the main thread.
    static func look(event: () -> MeetingCalendar.Event?, suggested: Set<String>, dictating: Bool,
                     micInUse: () -> Bool, front: App?, running: [App]) -> Sight {
        if let event = event() {
            let occurrence = MeetingPromptDismissals.occurrenceKey(eventId: event.id, start: event.start)
            return .event(event, app: suggested.contains(occurrence) ? nil : callAppInUse(front: front, running: running, micInUse: micInUse))
        }
        return .unscheduled(app: !dictating && micInUse() ? appInCall(running) : nil)
    }

    /// Act on a look, unless things have moved on since it began.
    private func saw(_ sight: Sight) {
        guard prefs.meetingAutoDetect, let controller, controller.offersRecording, controller.phase == .idle else { return }
        if case .event(let event, let app) = sight {
            endUnscheduled()
            let occurrence = MeetingPromptDismissals.occurrenceKey(eventId: event.id, start: event.start)
            guard !suggested.contains(occurrence), let app else { return }
            suggested.insert(occurrence)
            // The pill offers it either way; the notification needs permission.
            controller.onCallDetected?(event)
            if notificationsReady {
                suggest(id: event.id, body: "“\(event.title)” is on your calendar and \(app) looks like a call. FnSpeak can transcribe it and write a summary.")
            }
            return
        }
        if case .unscheduled(let app) = sight { checkUnscheduled(controller, app: app) }
    }

    /// With nothing on the calendar there's less to go on, so a call has to
    /// look like one for two checks running: the microphone in use by
    /// something other than FnSpeak, and a call app that is actually in a call.
    private func checkUnscheduled(_ controller: MeetingController, app: String?) {
        guard controller.isDictating?() != true, let app else {
            return endUnscheduled()
        }
        unscheduledChecks += 1
        let now = Date()
        let title = "\(app) call"
        guard unscheduledChecks == 2 else {
            if unscheduledChecks > 2, lastUnscheduled?.name == title { lastUnscheduled?.seen = now }
            return
        }
        offeredUnscheduled = true
        // The mic went quiet for a check and the call came back: the same
        // call, so no second notification for it.
        let returning = Self.isReturningCall(title, last: lastUnscheduled, at: now)
        lastUnscheduled = (title, now)
        let id = "call-\(Int(now.timeIntervalSince1970))"
        controller.onCallDetected?(MeetingCalendar.Event(id: id, title: title, attendees: [], start: now,
                                                         end: now.addingTimeInterval(4 * 3600)))
        if notificationsReady, !returning {
            suggest(id: id, body: "\(app) looks like a call. FnSpeak can transcribe it and write a summary.")
        }
    }

    /// Whether a call off the calendar noticed now is the one last offered,
    /// back after dropping out for a check or two.
    static func isReturningCall(_ title: String, last: (name: String, seen: Date)?, at now: Date) -> Bool {
        guard let last, last.name == title else { return false }
        return now.timeIntervalSince(last.seen) <= MeetingPromptDismissals.callGap
    }

    /// The call is over, or never was one: stop offering it.
    private func endUnscheduled() {
        unscheduledChecks = 0
        guard offeredUnscheduled else { return }
        offeredUnscheduled = false
        controller?.onCallDetected?(nil)
    }

    /// A running app as far as call detection cares: what it is, and its
    /// window titles, read one at a time and only as far as needed.
    struct App {
        let bundleId: String
        /// Empty when the app doesn't give one.
        let name: String
        let windowTitles: () -> AnySequence<String>
        /// Whether reading the windows failed or timed out on the last read, so
        /// an empty list means "couldn't tell" rather than "no call window".
        let readFailed: () -> Bool

        init(bundleId: String, name: String, readFailed: @escaping () -> Bool = { false },
             windowTitles: @escaping () -> AnySequence<String>) {
            self.bundleId = bundleId
            self.name = name
            self.readFailed = readFailed
            self.windowTitles = windowTitles
        }

        init(bundleId: String, name: String, readFailed: @escaping () -> Bool, titles: @escaping () -> [String]) {
            self.init(bundleId: bundleId, name: name, readFailed: readFailed) { AnySequence(titles()) }
        }

        init(bundleId: String, name: String, titles: @escaping () -> [String]) {
            self.init(bundleId: bundleId, name: name) { AnySequence(titles()) }
        }
    }

    /// What the app's call is called, if it looks like it's in one: the app's
    /// own name, or for a browser the service in one of its tabs. Zoom and
    /// Slack stay open all day, so when `strict` they only count with a call
    /// window up; otherwise (during a calendar event) being open is enough.
    static func callName(of app: App, strict: Bool) -> String? {
        switch app.bundleId {
        case "us.zoom.xos" where strict:
            return app.windowTitles().contains { $0.contains("Zoom Meeting") || $0.contains("Zoom Webinar") } ? app.name : nil
        case "com.tinyspeck.slackmacgap" where strict:
            return app.windowTitles().contains { $0.contains("Huddle") } ? app.name : nil
        case _ where callApps.contains(app.bundleId):
            return app.name
        case _ where browsers.contains(app.bundleId):
            return app.windowTitles().lazy.compactMap(browserCallService(title:)).first
        default:
            return nil
        }
    }

    /// Whether a meeting started from the pill's Meeting button should ask
    /// first. It starts at once when there's a call to record: a meeting on
    /// the calendar now, or a call app plainly in a call, either in front or
    /// running while the microphone is in use.
    static func shouldConfirmStart(calendarMeetingNow: Bool, front: App?, running: [App], micInUse: Bool) -> Bool {
        if calendarMeetingNow { return false }
        if let front, callName(of: front, strict: true) != nil { return false }
        if micInUse, running.contains(where: { callName(of: $0, strict: true) != nil }) { return false }
        return true
    }

    /// How long a press of the Meeting button waits to hear if there's a call.
    static let answerWithin: TimeInterval = 2

    /// `shouldConfirmStart` with what's on this Mac right now. Looks off the
    /// main thread and answers on it, once, within `answerWithin`. Call on
    /// the main thread.
    static func shouldConfirmStartNow(_ completion: @escaping (Bool) -> Void) {
        let front = NSWorkspace.shared.frontmostApplication.flatMap(app)
        let running = appsThatCanShowACall().compactMap(app)
        answer(within: answerWithin, {
            let calendarNow = MeetingCalendar.hasAccess && MeetingCalendar.current() != nil
            return shouldConfirmStart(calendarMeetingNow: calendarNow, front: front, running: running,
                                      micInUse: MeetingAudio.micInUseSomewhere)
        }, completion)
    }

    /// Runs `look` off the main thread. If it takes too long, no call has
    /// been found yet, so the answer is to ask; what it finds later is dropped.
    static func answer(within limit: TimeInterval, _ look: @escaping () -> Bool, _ completion: @escaping (Bool) -> Void) {
        var answered = false
        let answer = { (confirm: Bool) in
            guard !answered else { return }
            answered = true
            completion(confirm)
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let confirm = look()
            DispatchQueue.main.async { answer(confirm) }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + limit) { answer(true) }
    }

    static func app(_ running: NSRunningApplication) -> App? {
        guard let id = running.bundleIdentifier else { return nil }
        let failed = ReadFailure()
        return App(bundleId: id, name: running.localizedName ?? "", readFailed: { failed.value }) {
            windowTitles(of: running, failure: failed)
        }
    }

    /// A call app that looks mid-call, wherever it is on screen.
    private static func appInCall(_ running: [App]) -> String? {
        running.lazy.compactMap { callName(of: $0, strict: true) }.first
            .map { $0.isEmpty ? "A" : $0 }
    }

    /// The name of the call app in use, if any.
    private static func callAppInUse(front: App?, running: [App], micInUse: () -> Bool) -> String? {
        let named: (String) -> String = { $0.isEmpty ? "a call" : $0 }
        if let front, let name = callName(of: front, strict: false) { return named(name) }
        // Not in front: only counts when something has the mic open.
        guard micInUse() else { return nil }
        return running.lazy.compactMap { callName(of: $0, strict: false) }.first.map(named)
    }

    /// Running browsers and call apps, whose window titles may show which
    /// call is open. Call on the main thread; read their titles anywhere.
    static func appsThatCanShowACall() -> [NSRunningApplication] {
        NSWorkspace.shared.runningApplications.filter { app in
            app.bundleIdentifier.map { browsers.contains($0) || callApps.contains($0) } ?? false
        }
    }

    /// The calls those apps' window titles identify, such as a Meet tab's
    /// code. Only titles are read (through Accessibility, as for the rest
    /// of the detector), never a tab's address. Blocks on busy apps for up
    /// to a quarter second a window, so keep it off the main thread.
    static func callLinks(in apps: [NSRunningApplication]) -> Set<MeetingLink> {
        var links = Set<MeetingLink>()
        for app in apps {
            for title in windowTitles(of: app) {
                if let link = MeetingLink.link(inWindowTitle: title) { links.insert(link) }
            }
        }
        return links
    }

    /// Reads window titles through Accessibility, which FnSpeak already has
    /// for pasting. Each title is asked for only when the one before didn't
    /// settle it, since every ask can wait on a busy app.
    /// Set when an Accessibility read fails or times out, so "no windows" can
    /// be told from "couldn't look".
    final class ReadFailure {
        private let lock = NSLock()
        private var failed = false
        var value: Bool { lock.lock(); defer { lock.unlock() }; return failed }
        func set(_ on: Bool) { lock.lock(); failed = on; lock.unlock() }
    }

    private static func windowTitles(of app: NSRunningApplication, failure: ReadFailure = ReadFailure()) -> AnySequence<String> {
        AnySequence { () -> AnyIterator<String> in
            failure.set(false)
            guard AXIsProcessTrusted() else { failure.set(true); return AnyIterator { nil } }
            let element = AXUIElementCreateApplication(app.processIdentifier)
            AXUIElementSetMessagingTimeout(element, 0.25)
            var value: CFTypeRef?
            guard AXUIElementCopyAttributeValue(element, kAXWindowsAttribute as CFString, &value) == .success,
                  let windows = value as? [AXUIElement] else { failure.set(true); return AnyIterator { nil } }
            var rest = windows.prefix(20).makeIterator()
            return AnyIterator {
                while let window = rest.next() {
                    // The app element's timeout isn't inherited by its windows.
                    AXUIElementSetMessagingTimeout(window, 0.25)
                    var title: CFTypeRef?
                    let result = AXUIElementCopyAttributeValue(window, kAXTitleAttribute as CFString, &title)
                    if result == .success, let title = title as? String {
                        return title
                    }
                    if result == .cannotComplete { failure.set(true) }
                }
                return nil
            }
        }
    }

    // MARK: - Notifications

    /// UserNotifications only works from an app bundle (not a bare `swift run`).
    private var canNotify: Bool { Bundle.main.bundleURL.pathExtension == "app" }

    private func setUpNotifications() {
        guard canNotify else { return }
        let center = UNUserNotificationCenter.current()
        let start = UNNotificationAction(identifier: Self.startAction, title: "Start recording", options: [])
        let category = UNNotificationCategory(identifier: Self.category, actions: [start], intentIdentifiers: [])
        center.setNotificationCategories([category])
        center.delegate = self
        center.getNotificationSettings { settings in
            DispatchQueue.main.async {
                switch settings.authorizationStatus {
                case .authorized, .provisional: self.notificationsReady = true
                case .notDetermined: self.requestAuthorization()
                default: self.notificationsReady = false
                }
            }
        }
    }

    private func requestAuthorization() {
        guard prefs.meetingAutoDetect else { return }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
            DispatchQueue.main.async { self.notificationsReady = granted }
        }
    }

    private func suggest(id: String, body: String) {
        let content = UNMutableNotificationContent()
        content.title = "In a meeting? Start recording"
        content.body = body
        content.categoryIdentifier = Self.category
        let request = UNNotificationRequest(identifier: "meeting-\(id)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request) { error in
            if let error { Log.error("Meeting suggestion failed: \(error.localizedDescription)") }
        }
    }
}

extension MeetingDetector: UNUserNotificationCenterDelegate {
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let category = response.notification.request.content.categoryIdentifier
        let action = response.actionIdentifier
        DispatchQueue.main.async {
            // Clicking the notification itself counts as yes too.
            if category == Self.category, action == Self.startAction || action == UNNotificationDefaultActionIdentifier {
                self.controller?.requestStart()
            }
            completionHandler()
        }
    }
}
