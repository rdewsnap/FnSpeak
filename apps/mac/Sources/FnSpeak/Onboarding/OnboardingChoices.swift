// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import Foundation

/// Which mode onboarding marks "Recommended". There is one rule, the core's
/// hardware check (`tier.rs`, also printed as "Recommended mode" in the
/// diagnostics report): Local on Apple silicon with 16 GB of memory or
/// more, FnSpeak Cloud otherwise. The user can pick either.
enum ModeRecommendation {
    /// `local` or `cloud` for a Mac with this much memory and this chip.
    static func choice(memoryGb: Double, appleSilicon: Bool) -> String {
        name(recommendedModeFor(totalMemoryGb: memoryGb, appleSilicon: appleSilicon, gpuMemoryGb: nil, measuredTokensPerSec: nil))
    }

    /// The hardware check's own answer for this Mac.
    static func choice(for hardware: Hardware) -> String {
        name(hardware.recommendedMode)
    }

    private static func name(_ mode: Mode) -> String {
        EngineController.name(of: mode) == "cloud" ? "cloud" : "local"
    }

    /// One line under the step's title: what this Mac has and why that
    /// points where it does.
    static func reason(memoryGb: Double, appleSilicon: Bool, recommended: String) -> String {
        let memory = String(format: "%.0f GB", memoryGb)
        if recommended == "local" {
            return appleSilicon
                ? "This Mac has Apple silicon and \(memory) of memory, so FnSpeak's models run well on it."
                : "This Mac can run FnSpeak's models well."
        }
        return appleSilicon
            ? "This Mac has \(memory) of memory, which makes FnSpeak's models slow here. FnSpeak Cloud is quicker."
            : "This Mac has an Intel chip, which makes FnSpeak's models slow here. FnSpeak Cloud is quicker."
    }
}

/// What the Cloud card says about plans. Prices and plan names are never
/// written into the app: a signed-in account gets the server's own words and
/// buttons (the same ones as Settings → Account), and a button there opens
/// the website's checkout in the browser.
enum CloudPlanState: Equatable {
    /// Plans come with an account: sign in to see them.
    case signedOut
    /// The server has no plans to show.
    case signedIn(email: String?)
    /// The server's summary and its buttons.
    case plan(summary: String, actions: [ServerClient.Plan.Action])

    static func of(signedIn: Bool, email: String?, plan: ServerClient.Plan?) -> CloudPlanState {
        guard signedIn else { return .signedOut }
        guard let plan, let summary = plan.summary, !summary.isEmpty else { return .signedIn(email: email) }
        return .plan(summary: summary, actions: plan.offeredActions)
    }
}

/// The rows on onboarding's connectors step: onboarding's own names and
/// lines, over the connectors in Settings → Connectors.
enum OnboardingConnector: String, CaseIterable, Identifiable {
    case appleCalendar, google, outlook, contacts, notesFolder, appleNotes

    var id: String { rawValue }

    /// Calendars and meeting services are only asked about when meetings are on.
    var forMeetings: Bool {
        switch self {
        case .appleCalendar, .google, .outlook: return true
        case .contacts, .notesFolder, .appleNotes: return false
        }
    }

    static func shown(meetings: Bool) -> [OnboardingConnector] {
        allCases.filter { meetings || !$0.forMeetings }
    }

    var name: String {
        switch self {
        case .appleCalendar: return "Apple Calendar"
        case .google: return "Google Calendar"
        case .outlook: return "Outlook"
        case .contacts: return "Contacts"
        case .notesFolder: return "Obsidian or a Markdown folder"
        case .appleNotes: return "Apple Notes"
        }
    }

    /// What it's for, under the name.
    var detail: String {
        switch self {
        case .appleCalendar: return "Names your meetings and lists who's in them, from the calendars on this Mac."
        case .google: return "Read through macOS. FnSpeak never signs in to Google."
        case .outlook: return "Outlook and Microsoft 365, read through macOS."
        case .contacts: return "Spells the people you know the way they spell their names."
        case .notesFolder: return "Keeps a Markdown copy of every note there, ready for Obsidian."
        case .appleNotes: return "Send a note or a meeting summary to Notes in one click."
        }
    }

    /// The connector it is: connecting, disconnecting and its state all
    /// come from `ConnectorsModel`, the same as Settings → Connectors.
    var kind: ConnectorKind {
        switch self {
        case .appleCalendar: return .appleCalendar
        case .google: return .googleCalendar
        case .outlook: return .outlookCalendar
        case .contacts: return .contacts
        case .notesFolder: return .markdownFolder
        case .appleNotes: return .appleNotes
        }
    }
}
