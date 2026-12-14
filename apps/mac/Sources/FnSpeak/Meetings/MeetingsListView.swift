// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// Past meetings: a sidebar by date with search, and the summary on the right.
final class MeetingsListWindowController: NSWindowController {
    init(controller: MeetingController) {
        let host = NSHostingController(rootView: MeetingsListView(controller: controller))
        host.sizingOptions = [.minSize]
        let window = NSWindow(contentViewController: host)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        window.isReleasedWhenClosed = false
        window.title = "Meetings"
        window.setContentSize(NSSize(width: 900, height: 620))
        if !window.setFrameUsingName("FnSpeakMeetings") { window.center() }
        window.setFrameAutosaveName("FnSpeakMeetings")
        super.init(window: window)
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    func show() {
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }
}

struct MeetingsListView: View {
    @ObservedObject var controller: MeetingController
    @ObservedObject private var upcoming = UpcomingMeetings.shared
    /// Ticks so "in 12 min" counts down between calendar reads.
    @State private var now = Date()
    @State private var meetings: [Meeting] = []
    @State private var selection: Int64?
    @State private var query = ""
    /// Meeting id → matching snippet, while searching.
    @State private var matches: [Int64: String]?
    @State private var matchOrder: [Int64] = []
    @State private var loaded = false

    /// Nothing recorded and nothing coming up: one message for the page,
    /// not an empty list beside an empty pane.
    private var noMeetings: Bool {
        loaded && meetings.isEmpty && query.isEmpty
            && !(upcoming.hasCalendarAccess && (!upcoming.today.isEmpty || upcoming.later != nil))
    }

    var body: some View {
        Group {
            if noMeetings {
                KitEmptyPage(symbol: "record.circle", title: "No meetings yet",
                             detail: "Click Start meeting to record one. Its transcript and summary show up here.")
            } else {
                library
            }
        }
        .task(id: controller.revision) { reload() }
        .task(id: query) { await runSearch() }
        .onChange(of: controller.focusMeetingId) { takeFocus() }
        .onReceive(Timer.publish(every: 30, tolerance: 5, on: .main, in: .common).autoconnect()) { now = $0 }
        .onAppear { upcoming.refresh() }
        .kitHeader("Meetings") {
            Button {
                controller.requestStart()
            } label: {
                Label(controller.isRecording ? "Show meeting" : "Start meeting", systemImage: "record.circle")
            }
            .buttonStyle(.kitPrimary)
            .help(controller.isRecording ? "Show the meeting being recorded" : "Start recording a meeting")
        }
        .frame(minWidth: 620, minHeight: 440)
        .tint(Theme.accent)
    }

    private var library: some View {
        NavigationSplitView {
            sidebar
                .safeAreaInset(edge: .top, spacing: 0) {
                    KitField(prompt: "Search meetings", text: $query, symbol: "magnifyingglass")
                        .padding(.horizontal, Theme.Space.m)
                        .padding(.vertical, Theme.Space.s)
                        .background(Theme.page)
                }
                .navigationSplitViewColumnWidth(min: 220, ideal: 270, max: 380)
        } detail: {
            if let meeting = meetings.first(where: { $0.id == selection }) {
                MeetingDetailView(controller: controller, meeting: meeting).id(meeting.id)
            } else {
                Text("Select a meeting")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .toolbar(removing: .sidebarToggle)
        // No navigation title: it would be drawn in the window's top bar,
        // beside the close buttons. The window sets its own name.
    }

    private var sidebar: some View {
        List(selection: $selection) {
            if let matches {
                if matchOrder.isEmpty {
                    Text("No matches").foregroundStyle(.secondary)
                }
                ForEach(matchOrder.compactMap { id in meetings.first { $0.id == id } }, id: \.id) { meeting in
                    MeetingListRow(meeting: meeting, snippet: matches[meeting.id]).tag(meeting.id)
                }
            } else {
                comingUp
                ForEach(groups, id: \.day) { group in
                    Section(group.title) {
                        ForEach(group.meetings, id: \.id) { MeetingListRow(meeting: $0, snippet: nil).tag($0.id) }
                    }
                }
            }
        }
        .listStyle(.sidebar)
        // Lets the hairline under today's meetings be a hairline, not a full row.
        .environment(\.defaultMinListRowHeight, 1)
        // The split view backs this column with the system's see-through
        // sidebar material. Cover it, so the column is the kit's page colour.
        .scrollContentBackground(.hidden)
        .background(Theme.page.ignoresSafeArea())
    }

    /// Today's meetings still to come, a line, then the next one after
    /// today however many days off, so there's always one to look ahead to.
    @ViewBuilder private var comingUp: some View {
        if upcoming.hasCalendarAccess, !upcoming.today.isEmpty || upcoming.later != nil {
            Section("Coming up") {
                if upcoming.today.isEmpty {
                    Text("Nothing else today")
                        .font(Theme.Fonts.support)
                        .foregroundStyle(Theme.textFaint)
                        .padding(.vertical, 2)
                }
                ForEach(upcoming.today) { meeting in
                    UpcomingListRow(meeting: meeting, now: now, today: true, recording: !controller.canStart,
                                    inCall: upcoming.inCall.contains(meeting.id)) {
                        guard controller.canStart else { return }
                        OpenCall.joinToRecord(meeting)
                        controller.requestStart(title: meeting.title)
                    }
                }
                if let later = upcoming.later {
                    Rectangle()
                        .fill(Theme.line)
                        .frame(height: 1)
                        .padding(.vertical, Theme.Space.xs)
                        .listRowSeparator(.hidden)
                        .selectionDisabled()
                        .accessibilityHidden(true)
                    UpcomingListRow(meeting: later, now: now, today: false, recording: !controller.canStart) {}
                }
            }
        }
    }

    private struct DayGroup { let day: Date; let title: String; let meetings: [Meeting] }

    private var groups: [DayGroup] {
        let calendar = Calendar.current
        let byDay = Dictionary(grouping: meetings) {
            calendar.startOfDay(for: Date(timeIntervalSince1970: TimeInterval($0.startedAt)))
        }
        return byDay.keys.sorted(by: >).map { day in
            let title: String
            if calendar.isDateInToday(day) { title = "Today" }
            else if calendar.isDateInYesterday(day) { title = "Yesterday" }
            else { title = day.formatted(date: .complete, time: .omitted) }
            return DayGroup(day: day, title: title, meetings: byDay[day]!.sorted { $0.startedAt > $1.startedAt })
        }
    }

    private func reload() {
        controller.meetings { list in
            meetings = list
            loaded = true
            if let selection, !list.contains(where: { $0.id == selection }) { self.selection = nil }
            takeFocus()
        }
    }

    /// Select the meeting the dock handed over.
    private func takeFocus() {
        guard let id = controller.focusMeetingId, meetings.contains(where: { $0.id == id }) else { return }
        query = ""
        selection = id
        controller.focusMeetingId = nil
    }

    private func runSearch() async {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else {
            matches = nil
            matchOrder = []
            return
        }
        try? await Task.sleep(for: .milliseconds(250))
        guard !Task.isCancelled else { return }
        controller.search(text) { hits in
            guard text == query.trimmingCharacters(in: .whitespaces) else { return }
            var order: [Int64] = []
            var snippets: [Int64: String] = [:]
            for hit in hits {
                guard let id = hit.meetingId, hit.kind != .note else { continue }
                if snippets[id] == nil {
                    order.append(id)
                    let at = hit.startedMs.map { "[\(MeetingController.timestamp(ms: $0))] " } ?? ""
                    snippets[id] = at + hit.snippet
                }
            }
            matchOrder = order
            matches = snippets
        }
    }
}

/// A meeting on the calendar, in the sidebar's "Coming up". One with a call
/// link has a Join button for the call alone; today's have a Transcribe
/// button too (which joins the call as well), off while a meeting is being
/// recorded.
private struct UpcomingListRow: View {
    let meeting: UpcomingMeeting
    let now: Date
    let today: Bool
    let recording: Bool
    var inCall = false
    let transcribe: () -> Void

    private var actions: MeetingRowActions {
        MeetingRowActions(hasLink: meeting.joinURL != nil, today: today, recording: recording, inCall: inCall)
    }

    var body: some View {
        let actions = actions
        VStack(alignment: .leading, spacing: 2) {
            Text(meeting.title).lineLimit(1).foregroundStyle(Theme.textSoft)
            HStack(spacing: Theme.Space.xs) {
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1).layoutPriority(1)
                Spacer(minLength: Theme.Space.xs)
                // In a narrow column, Join shrinks to the call's logo, app icon or camera.
                ViewThatFits(in: .horizontal) {
                    buttons(actions, compact: false)
                    buttons(actions, compact: true)
                }
            }
        }
        .padding(.vertical, 2)
    }

    private func buttons(_ actions: MeetingRowActions, compact: Bool) -> some View {
        HStack(spacing: Theme.Space.xs) {
            if actions.join, let url = meeting.joinURL {
                Button { NSWorkspace.shared.open(url) } label: {
                    HStack(spacing: Theme.Space.xs) {
                        ServiceLogo.Icon(image: meeting.serviceIcon, service: meeting.service, size: 14)
                        if !compact { Text("Join") }
                    }
                }
                .buttonStyle(KitButtonStyle(kind: .secondary, size: .small))
                .help(meeting.service.map { "Join on \($0)" } ?? "Join the call")
                .accessibilityLabel("Join")
            }
            if actions.transcribe {
                // Beside Join it reads as the other half of the pair; the tooltip says it joins too.
                Button("Transcribe", action: transcribe)
                    .buttonStyle(KitButtonStyle(kind: .secondary, size: .small))
                    .disabled(!actions.canTranscribe)
                    .help(!actions.canTranscribe ? "Another meeting is being transcribed"
                          : actions.join && !actions.inCall ? "Join the call and transcribe it" : "Transcribe this meeting")
            }
        }
        .fixedSize()
    }

    private var detail: String {
        let when = meeting.when(at: now)
        return when == "now" ? "On now" : when
    }
}

private struct MeetingListRow: View {
    let meeting: Meeting
    let snippet: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                if meeting.status == .recording {
                    Circle().fill(Color.red).frame(width: 7, height: 7)
                }
                Text(meeting.title).lineLimit(1)
            }
            Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            if let snippet {
                Text(MeetingMarkdown.inline(snippet)).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
        }
        .padding(.vertical, 2)
    }

    private var detail: String {
        let start = Date(timeIntervalSince1970: TimeInterval(meeting.startedAt))
        var parts = [start.formatted(date: snippet == nil ? .omitted : .abbreviated, time: .shortened)]
        if let end = meeting.endedAt { parts.append("\(max(1, Int((end - meeting.startedAt + 30) / 60))) min") }
        switch meeting.status {
        case .recording: parts.append("recording")
        case .processing: parts.append("no summary")
        case .done: if !meeting.actionItems.isEmpty { parts.append("\(meeting.actionItems.count) action items") }
        }
        return parts.joined(separator: " · ")
    }
}
