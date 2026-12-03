// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Where notes and meetings leave FnSpeak: the webhook, the calendar
/// event, and the Markdown export folder. The rest of the app reports what
/// happened here and doesn't need to know which integrations are on.
enum Integrations {
    private static var pendingUpdates: [Int64: DispatchWorkItem] = [:]
    /// The notes editor saves every second or so while typing; the webhook
    /// gets the note once typing stops.
    private static let updateDelay: TimeInterval = 5

    static func noteCreated(_ note: Note) {
        Webhook.post(.noteCreated, data: note.webhookData)
    }

    /// Call on the main queue.
    static func noteUpdated(_ note: Note) {
        pendingUpdates[note.id]?.cancel()
        let work = DispatchWorkItem {
            pendingUpdates[note.id] = nil
            Webhook.post(.noteUpdated, data: note.webhookData)
        }
        pendingUpdates[note.id] = work
        DispatchQueue.main.asyncAfter(deadline: .now() + updateDelay, execute: work)
    }

    /// A meeting was recorded and summarized (or the summary failed and only
    /// the transcript is there).
    static func meetingFinished(_ meeting: Meeting, core: FnSpeakEngine) {
        Webhook.post(.meetingFinished, data: meeting.webhookData)
        let prefs = Preferences.shared
        let folder = NoteExporter.meetingFolder
        let appendToCalendar = prefs.calendarAppendSummary && meeting.calendarEventId != nil
        let toAppleNotes = prefs.meetingSendToAppleNotes
        // The folder and Apple Notes get the part chosen under Meetings.
        let content = MeetingSendContent.stored(prefs.meetingSendContent)
        guard folder != nil || appendToCalendar || toAppleNotes else { return }
        DispatchQueue.global(qos: .utility).async {
            if appendToCalendar { CalendarNotes.append(meeting) }
            guard folder != nil || toAppleNotes else { return }
            let markdown: String
            do {
                markdown = content.select(from: try core.exportMeetingMarkdown(id: meeting.id))
            } catch {
                return Log.error("Couldn't export meeting \(meeting.id): \(error.localizedDescription)")
            }
            if let folder {
                do {
                    let url = try NoteExporter.write(meeting, markdown: markdown, to: folder)
                    Log.info("Saved meeting \(meeting.id) to \(url.path)")
                } catch {
                    Log.error("Couldn't save meeting \(meeting.id) as Markdown: \(error.localizedDescription)")
                }
            }
            if toAppleNotes {
                AppleNotes.send(title: meeting.title, markdown: markdown) { result in
                    if case .failure(let error) = result {
                        Log.error("Couldn't send meeting \(meeting.id) to Apple Notes: \(error.localizedDescription)")
                    }
                }
            }
        }
    }
}
