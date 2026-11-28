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

    var body: some View {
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
                Text(meetings.isEmpty && loaded ? "No meetings yet" : "Select a meeting")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .toolbar(removing: .sidebarToggle)
        // No navigation title: it would be drawn in the window's top bar,
        // beside the close buttons. The window sets its own name.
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
                    UpcomingListRow(meeting: meeting, now: now, canRecord: !controller.isRecording) {
                        if let url = meeting.joinURL { NSWorkspace.shared.open(url) }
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
                    UpcomingListRow(meeting: later, now: now, canRecord: false) {}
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

/// A meeting on the calendar, in the sidebar's "Coming up". One that's on
/// or about to start gets a button to record it (joining the call too).
private struct UpcomingListRow: View {
    let meeting: UpcomingMeeting
    let now: Date
    let canRecord: Bool
    let record: () -> Void

    private var soon: Bool { meeting.isNow(at: now) || meeting.start.timeIntervalSince(now) <= 15 * 60 }

    var body: some View {
        HStack(spacing: Theme.Space.s) {
            VStack(alignment: .leading, spacing: 2) {
                Text(meeting.title).lineLimit(1).foregroundStyle(Theme.textSoft)
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 0)
            if canRecord && soon {
                Button(action: record) {
                    HStack(spacing: Theme.Space.xs) {
                        if let icon = meeting.serviceIcon {
                            Image(nsImage: icon).resizable().interpolation(.high).frame(width: 14, height: 14)
                        }
                        Text(meeting.joinURL == nil ? "Record" : "Join")
                    }
                }
                .buttonStyle(KitButtonStyle(kind: .secondary, size: .small))
                .help(meeting.joinURL == nil ? "Record this meeting" : "Join the call and record it")
            } else if let icon = meeting.serviceIcon {
                Image(nsImage: icon).resizable().interpolation(.high).frame(width: 14, height: 14)
                    .opacity(0.8)
                    .help(meeting.service.map { "On \($0)" } ?? "")
            }
        }
        .padding(.vertical, 2)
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
