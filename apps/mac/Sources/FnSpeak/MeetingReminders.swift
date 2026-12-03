// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import UserNotifications

/// A notification a set number of minutes before each meeting on today's
/// calendar, when Settings → Meetings asks for one. It reads the list the
/// menu bar and the pill already keep (`UpcomingMeetings.today`), so it
/// adds no calendar reads of its own, and each occurrence is notified once.
final class MeetingReminders {
    static let shared = MeetingReminders()

    private var timer: Timer?
    /// Occurrences already notified, by event and start.
    private var sent: Set<String> = []

    /// Start checking every half minute. Safe to call more than once.
    func start() {
        guard timer == nil else { return }
        let timer = Timer(timeInterval: 30, repeats: true) { [weak self] _ in self?.check() }
        timer.tolerance = 5
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
        check()
    }

    /// Meetings were switched off: stop checking. Turning them back on starts it again.
    func stop() {
        timer?.invalidate()
        timer = nil
    }

    private func check() {
        let prefs = Preferences.shared
        guard prefs.meetingsEnabled, prefs.meetingNotifyBefore, Self.canNotify else { return }
        let now = Date()
        // Forget occurrences that started over a day ago; they can't be due again.
        let cutoff = Int(now.timeIntervalSince1970) - 86_400
        sent = sent.filter { key in key.split(separator: "|").last.flatMap { Int($0) }.map { $0 > cutoff } ?? false }
        for meeting in Self.due(UpcomingMeetings.shared.today, minutes: prefs.meetingNotifyMinutes, now: now, sent: sent) {
            sent.insert(Self.key(meeting))
            post(meeting, now: now)
        }
    }

    // MARK: - Deciding, over plain values

    static func key(_ meeting: UpcomingMeeting) -> String {
        "\(meeting.id)|\(Int(meeting.start.timeIntervalSince1970))"
    }

    /// The meetings to notify now: from `minutes` before the start until a
    /// minute after it, so "when it starts" still lands with a half-minute
    /// timer, and not yet notified. A meeting already a minute under way
    /// (FnSpeak opened late) gets nothing.
    static func due(_ meetings: [UpcomingMeeting], minutes: Int, now: Date, sent: Set<String>) -> [UpcomingMeeting] {
        let lead = TimeInterval(max(0, minutes) * 60)
        return meetings.filter { meeting in
            now >= meeting.start.addingTimeInterval(-lead)
                && now < meeting.start.addingTimeInterval(60)
                && !sent.contains(key(meeting))
        }
    }

    /// The notification's text: when it starts, counted from now.
    static func body(for meeting: UpcomingMeeting, now: Date) -> String {
        let minutes = Int((meeting.start.timeIntervalSince(now) / 60).rounded())
        let when = minutes <= 0 ? "Starting now" : minutes == 1 ? "Starts in 1 minute" : "Starts in \(minutes) minutes"
        return meeting.joinURL == nil ? "\(when)." : "\(when). Open FnSpeak to join and record it."
    }

    // MARK: - Notifications

    /// UserNotifications only works from an app bundle (not a bare `swift run`).
    private static var canNotify: Bool { Bundle.main.bundleURL.pathExtension == "app" }

    private func post(_ meeting: UpcomingMeeting, now: Date) {
        let content = UNMutableNotificationContent()
        content.title = meeting.title.isEmpty ? "Meeting" : meeting.title
        content.body = Self.body(for: meeting, now: now)
        content.sound = .default
        let request = UNNotificationRequest(identifier: "meeting-reminder-\(Self.key(meeting))", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request) { error in
            if let error { Log.error("Meeting reminder failed: \(error.localizedDescription)") }
        }
    }

    /// Whether macOS lets FnSpeak show notifications.
    enum Permission: Equatable {
        case allowed, refused, notAsked
    }

    static func permission(_ completion: @escaping (Permission) -> Void) {
        guard canNotify else { return completion(.notAsked) }
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            let permission: Permission
            switch settings.authorizationStatus {
            case .authorized, .provisional: permission = .allowed
            case .notDetermined: permission = .notAsked
            default: permission = .refused
            }
            DispatchQueue.main.async { completion(permission) }
        }
    }

    /// Ask, the first time reminders are switched on.
    static func requestPermission(_ completion: @escaping (Permission) -> Void) {
        guard canNotify else { return completion(.notAsked) }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
            DispatchQueue.main.async { completion(granted ? .allowed : .refused) }
        }
    }

    /// FnSpeak's page in System Settings → Notifications.
    static func openNotificationSettings() {
        let id = Bundle.main.bundleIdentifier ?? "com.fnspeak.FnSpeak"
        if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(id)") {
            NSWorkspace.shared.open(url)
        }
    }
}
