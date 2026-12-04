// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// Settings → Meetings: one switch for the whole feature, what it needs on
/// this Mac, reminders, and how meetings are recorded and kept. Calendars
/// are only shown here; they're connected under Connectors.
struct MeetingsTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject private var upcoming = UpcomingMeetings.shared
    @ObservedObject private var calendars = CalendarAccountList.shared
    @ObservedObject private var downloader = ModelDownloader.shared
    @State private var screenAccess = MeetingPermissions.usesAudioTap ? false : CGPreflightScreenCaptureAccess()
    @State private var notifications: MeetingReminders.Permission = .notAsked

    private static let retentionChoices = [0, 7, 30, 90, 365]

    /// Reading `revision` re-checks the disk after a download lands.
    private var state: MeetingsSectionState {
        _ = downloader.revision
        return .of(enabled: prefs.meetingsEnabled, missing: MeetingsSectionState.missing(usesCloud: prefs.usesCloud, mode: prefs.mode,
                                                                                    lacksSummaryModel: ModelLocator.lacksSummaryModel,
                                                                                    isPresent: \.isPresent))
    }

    var body: some View {
        let state = state
        KitForm {
            KitSection {
                Toggle(isOn: Binding(get: { prefs.meetingsEnabled }, set: setEnabled)) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Record meetings with FnSpeak").fontWeight(.medium)
                        Text(state.isActive
                             ? "FnSpeak can record your calls, transcribe them on this Mac and write a summary."
                             : "Turn this on and FnSpeak can record your calls, transcribe them on this Mac, write a summary and remind you before meetings.")
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }

            if case .needsDownload(let items) = state {
                KitSection(title: "Get meetings ready",
                           footer: "Meetings are always transcribed on this Mac, so they need these models. They're downloaded once.") {
                    ModelInstallBox(items: items) { item in
                        item == .speakers ? "Labels each voice on the other side as Speaker 1, Speaker 2 and so on." : nil
                    }
                }
            }

            Group {
                reminders
                calendarsSection
                starting
                ending
                audio
                MeetingsSendToSection()
                saving
                KitSection(title: "Summaries") {
                    Text("Summaries are written by the cleanup model you chose in Speech and cleanup, and follow the language of the transcript. With Filter only or Raw there's no model, so the transcript is saved with a placeholder summary; switch modes, then use Re-summarize.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            // Off: there, so you can see what turning it on gives you, but
            // visibly inactive and out of reach.
            .disabled(!state.isActive)
            .opacity(state.isActive ? 1 : 0.5)
        }
        .onAppear {
            upcoming.refresh()
            calendars.start()
            MeetingReminders.permission { notifications = $0 }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            upcoming.refresh()
            if !MeetingPermissions.usesAudioTap { screenAccess = CGPreflightScreenCaptureAccess() }
            MeetingReminders.permission { notifications = $0 }
        }
    }

    /// The app delegate watches the preference and starts or stops call
    /// detection, calendar reads and reminders straight away.
    private func setEnabled(_ on: Bool) {
        prefs.meetingsEnabled = on
    }

    // MARK: - Reminders

    private var reminders: some View {
        KitSection(title: "Reminders") {
            Toggle("Notify me before a meeting", isOn: Binding(get: { prefs.meetingNotifyBefore }, set: setReminders))
            if prefs.meetingNotifyBefore {
                LabeledContent("When") {
                    KitSegmented(selection: Binding(get: { MeetingReminderLead.nearest(prefs.meetingNotifyMinutes) },
                                                    set: { prefs.meetingNotifyMinutes = $0 }),
                                 options: MeetingReminderLead.choices.map { ($0, MeetingReminderLead.label($0)) })
                }
                if notifications == .refused {
                    HStack {
                        Label("Notifications are off for FnSpeak, so reminders can't show.", systemImage: "exclamationmark.triangle.fill")
                            .font(.callout).foregroundStyle(Theme.warning).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: Theme.Space.m)
                        Button("Open Notification Settings") { MeetingReminders.openNotificationSettings() }
                    }
                }
            }
            Text(upcoming.hasCalendarAccess
                 ? "For meetings on your connected calendars. The pill also offers to join and record ten minutes before."
                 : "Reminders come from your calendar. Connect one under Connectors.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func setReminders(_ on: Bool) {
        prefs.meetingNotifyBefore = on
        guard on else { return }
        MeetingReminders.shared.start()
        if notifications == .notAsked { MeetingReminders.requestPermission { notifications = $0 } }
    }

    // MARK: - Calendars, shown not connected here

    private var calendarsSection: some View {
        let used = calendars.accounts.filter { !prefs.calendarIgnoredAccounts.contains($0.id) }
        return KitSection(title: "Calendars") {
            if upcoming.hasCalendarAccess {
                if used.isEmpty {
                    Text("FnSpeak can read your calendars, but every account is switched off.").foregroundStyle(.secondary)
                }
                ForEach(used) { account in
                    HStack(spacing: Theme.Space.s) {
                        Image(systemName: "calendar").foregroundStyle(Theme.textSoft).frame(width: 20)
                        Text(account.label)
                        Spacer()
                        Text(Self.serviceName(account.service)).font(.callout).foregroundStyle(.secondary)
                    }
                }
            } else {
                Label("No calendar connected", systemImage: "calendar.badge.exclamationmark").foregroundStyle(Theme.warning)
            }
            HStack {
                Text("Calendars name a meeting, list who's in it, offer to record when a call starts and show the next meeting with its join link.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: Theme.Space.m)
                Button(upcoming.hasCalendarAccess ? "Change in Connectors" : "Connect in Connectors") {
                    SettingsRouter.shared.tab = .integrations
                }
            }
        }
    }

    static func serviceName(_ service: CalendarAccount.Service) -> String {
        switch service {
        case .google: return "Google"
        case .outlook: return "Outlook"
        case .other: return "Apple Calendar"
        }
    }

    // MARK: - Recording

    private var starting: some View {
        KitSection(title: "Starting") {
            Toggle("Suggest recording when a call starts", isOn: $prefs.meetingAutoDetect)
            Text("When Zoom, Teams, FaceTime, Slack or a Meet tab looks like a call, on your calendar or not, FnSpeak offers to record it, on the pill and in a notification. It never starts recording by itself.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Toggle("Ask for a title when starting", isOn: $prefs.meetingAskTitle)
            Text("Otherwise the title and participants come from the calendar event happening now, or the date.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var ending: some View {
        KitSection(title: "Ending") {
            Toggle("End meetings automatically when the call ends", isOn: $prefs.meetingAutoEnd)
            Text("When the call closes and both sides have gone quiet, FnSpeak stops recording and writes the summary. If it has only gone quiet, it asks “Meeting over?” first, and ends the meeting if there's no answer in a minute. It never ends a meeting while you're talking.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var audio: some View {
        KitSection(title: "Audio") {
            Toggle("Record the other side of the call (system audio)", isOn: $prefs.meetingSystemAudio)
            if prefs.meetingSystemAudio {
                if MeetingPermissions.usesAudioTap {
                    HStack(alignment: .firstTextBaseline) {
                        Image(systemName: "info.circle.fill").foregroundStyle(.secondary)
                        Text("At your first meeting, macOS asks once to let FnSpeak record what your Mac plays. FnSpeak records sound only, never your screen. If you said no, turn it on in System Settings.")
                            .font(.callout).fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        Button("Open System Settings") { MeetingPermissions.openSystemAudioSettings() }
                    }
                } else {
                    screenRecordingRow
                }
                Text("Without it, meetings still record your microphone.")
                    .font(.callout).foregroundStyle(.secondary)
                ModelDownloadRow(item: .speakers, note: "Labels each voice on the other side as Speaker 1, Speaker 2 and so on, starting with your next meeting. Runs on this Mac.")
            }
            Text("When the call plays out loud, what your microphone picks up of it is kept out of “Me”. Dictation keeps working during a meeting.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    /// Before macOS 14.2 the call's audio needs Screen Recording.
    private var screenRecordingRow: some View {
        HStack(alignment: .firstTextBaseline) {
            Image(systemName: screenAccess ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .foregroundStyle(screenAccess ? .green : .orange)
            Text(screenAccess
                 ? "Screen Recording permission is on."
                 : "Needs Screen Recording permission. macOS uses it for app audio too; FnSpeak captures sound only, never your screen.")
                .font(.callout).fixedSize(horizontal: false, vertical: true)
            Spacer()
            if !screenAccess {
                Button("Allow Screen Recording") { MeetingPermissions.requestScreenRecording() }
            }
        }
    }

    private var saving: some View {
        KitSection(title: "Keeping meetings") {
            KitPicker("Delete transcripts after", selection: $prefs.meetingRetentionDays) {
                ForEach(Self.retentionChoices, id: \.self) { days in
                    Text(days == 0 ? "Never" : days == 365 ? "1 year" : "\(days) days").tag(days)
                }
            }
            // Where a meeting's Export Markdown opens. With a folder connected
            // that's its meetings folder, changed under Connectors.
            LabeledContent("Export Markdown opens in") {
                HStack {
                    Text(FolderConnection.abbreviated(prefs.meetingExportFolder))
                        .foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    if FolderConnection.current.isConnected {
                        Button("Change in Connectors") { SettingsRouter.shared.tab = .integrations }
                    } else {
                        Button("Choose…", action: chooseExportFolder)
                    }
                }
            }
            Text("No audio is ever stored: only transcripts, summaries and notes, in FnSpeak's data folder. Old meetings are removed at launch.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func chooseExportFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = URL(fileURLWithPath: prefs.meetingExportFolder, isDirectory: true)
        if panel.runModal() == .OK, let url = panel.url { prefs.meetingExportFolder = url.path }
    }
}
