// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// What the Meetings settings page shows under its switch.
enum MeetingsSectionState: Equatable {
    /// Meetings are off: everything below is dimmed, with a line on what
    /// turning them on does.
    case off
    /// On, but this Mac is missing what meetings need. Meetings are always
    /// transcribed here, so the install box comes first.
    case needsDownload([ModelDownloader.Item])
    /// On and ready.
    case ready

    static func of(enabled: Bool, missing: [ModelDownloader.Item]) -> MeetingsSectionState {
        guard enabled else { return .off }
        return missing.isEmpty ? .ready : .needsDownload(missing)
    }

    /// What meetings still need on this Mac: the same set switching them on
    /// downloads (`MeetingsGate.modelsToTurnOn`), so the page never asks
    /// for a model the switch didn't fetch, or misses one it did.
    static func missing(usesCloud: Bool, mode: String, lacksSummaryModel: Bool,
                        isPresent: (ModelDownloader.Item) -> Bool) -> [ModelDownloader.Item] {
        MeetingsGate.modelsToTurnOn(usesCloud: usesCloud, mode: mode, isPresent: isPresent, lacksSummaryModel: lacksSummaryModel)
    }

    var isActive: Bool { self != .off }
}

/// How long before a meeting its notification comes.
enum MeetingReminderLead {
    /// Minutes, as offered. 0 is when it starts.
    static let choices = [0, 1, 5, 10]

    static func label(_ minutes: Int) -> String {
        minutes == 0 ? "When it starts" : minutes == 1 ? "1 min before" : "\(minutes) min before"
    }

    /// A stored value that isn't one of the choices shows as the nearest.
    static func nearest(_ minutes: Int) -> Int {
        choices.min { abs($0 - minutes) < abs($1 - minutes) } ?? 1
    }
}

/// What a finished meeting sends to the folder and to Apple Notes. Stored
/// in `meetingSendContent`.
enum MeetingSendContent: String, CaseIterable, Identifiable {
    case both, summary, transcript

    var id: String { rawValue }

    var label: String {
        switch self {
        case .both: return "Summary and transcript"
        case .summary: return "Summary"
        case .transcript: return "Transcript"
        }
    }

    static func stored(_ raw: String) -> MeetingSendContent {
        MeetingSendContent(rawValue: raw) ?? .both
    }

    /// The part of the core's meeting Markdown to send. The export is the
    /// title and date lines, the summary, notes and action items, then
    /// `## Transcript` and the transcript to the end. The summary keeps
    /// everything before the transcript; the transcript keeps the title and
    /// date lines and the transcript.
    func select(from markdown: String) -> String {
        guard self != .both else { return markdown }
        let lines = markdown.components(separatedBy: "\n")
        let transcriptStart = lines.firstIndex { $0.trimmingCharacters(in: .whitespaces) == "## Transcript" }
        switch self {
        case .both:
            return markdown
        case .summary:
            guard let start = transcriptStart else { return markdown }
            return lines[..<start].joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines) + "\n"
        case .transcript:
            guard let start = transcriptStart else { return Self.header(lines).joined(separator: "\n") + "\n" }
            let head = Self.header(lines)
            let body = lines[start...].joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            return (head.isEmpty ? "" : head.joined(separator: "\n") + "\n\n") + body + "\n"
        }
    }

    /// The `# Title` line and the bold `**Date:**` lines under it.
    private static func header(_ lines: [String]) -> [String] {
        var out: [String] = []
        for line in lines {
            if line.trimmingCharacters(in: .whitespaces).isEmpty {
                // Blank lines before the title, and the one after it, are skipped.
                if out.isEmpty || (out.count == 1 && out[0].hasPrefix("# ")) { continue }
                break
            }
            guard (out.isEmpty && line.hasPrefix("# ")) || line.hasPrefix("**") else { break }
            out.append(line)
        }
        return out
    }
}
