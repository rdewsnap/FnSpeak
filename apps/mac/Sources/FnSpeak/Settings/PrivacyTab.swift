// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

struct PrivacyTab: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    @ObservedObject var account = AccountController.shared

    @State private var confirmClearHistory = false
    @State private var confirmDeleteVocabulary = false
    @State private var notice: String?
    /// Custom was picked while the number still matches a preset, so the
    /// number entry stays open until another choice is made.
    @State private var customPicked = false

    var body: some View {
        KitForm {
            KitSection(title: "Permissions") {
                ForEach(Permission.allCases) { PermissionRow($0) }
            }

            KitSection(title: "Where your data goes") {
                if leaving.isEmpty {
                    Label("Nothing leaves this Mac with your current settings.", systemImage: "lock.fill")
                        .foregroundStyle(Theme.good)
                } else {
                    // Only FnSpeak Cloud dictation leaving counts as safe;
                    // sync and other providers keep the caution colour.
                    Label("Leaving this Mac: \(leaving.joined(separator: ", and ")). Everything else stays here.", systemImage: onlyCloudLeaves ? "lock.fill" : "arrow.up.right.circle.fill")
                        .foregroundStyle(onlyCloudLeaves ? Theme.good : Theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                }
                #if FNSPEAK_TESTER
                TesterNoticeLabel(text: TesterNotice.report)
                #endif
                if cloudIsSafe {
                    Label(AccountTab.cloudPrivacyLine, systemImage: "lock.fill")
                        .foregroundStyle(Theme.good)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if prefs.usesCloud {
                    fact("mic.fill", "Your voice", "Sent to FnSpeak Cloud", stays: cloudIsSafe,
                         "Each dictation's audio goes to FnSpeak Cloud, which turns it into text, tidies it and sends the text back. Some context goes with it: the app name, the website's host or a few words of the window title, the text before your cursor, and up to 40 of your vocabulary words, which can include names from Contacts and Calendar, to help spell them. If FnSpeak Cloud can't be reached, the dictation is done on this Mac instead. \(Self.keptAudio) Meetings are always transcribed on this Mac; FnSpeak Cloud writes their summaries from the transcript, the event's title and who's in it.")
                } else {
                    #if FNSPEAK_TESTER
                    fact("mic.fill", "Your voice", "Never leaves", stays: true,
                         "Audio is turned into text on this Mac. This tester build also saves a copy of each dictation on this Mac, for problem reports you choose to send.")
                    #else
                    fact("mic.fill", "Your voice", "Never leaves", stays: true,
                         "Audio is turned into text on this Mac and deleted. \(Self.keptAudio)")
                    #endif
                }
                switch prefs.usesCloud ? "cloud" : prefs.mode {
                case "cloud":
                    fact("text.bubble", "Dictation text", "Sent with the audio", stays: cloudIsSafe,
                         "The text comes back from FnSpeak Cloud with the cleanup done there. Apps you've excluded and password fields are never read.")
                case "ownModel":
                    fact("text.bubble", "Dictation text", "Sent for cleanup", stays: false,
                         "After transcription, the text goes to \(prefs.cloudProvider.label) to be tidied: the transcript, up to 40 of your vocabulary words, which can include names from Contacts and Calendar, and some on-screen context (app name, window title and the text before your cursor). Apps you've excluded and password fields are never read.")
                case "local":
                    fact("text.bubble", "Dictation text", "Stays here", stays: true,
                         "Cleanup runs in a model on this Mac.")
                case "filterOnly":
                    fact("text.bubble", "Dictation text", "Stays here", stays: true,
                         "Fixed rules clean up the text on this Mac.")
                default:
                    fact("text.bubble", "Dictation text", "Stays here", stays: true,
                         "Nothing is cleaned up, and nothing is sent.")
                }
                if syncing {
                    fact("note.text", "Notes and meetings", "Synced to your account", stays: false,
                         "Titles, text, summaries and transcript text go to your account's server so your other Macs have them. Turn Sync off in Account to stop.\(notesAlsoSent)")
                } else {
                    fact("note.text", "Notes and meetings", notesStay ? "Stay here" : "Kept here", stays: notesStay,
                         "Kept in a folder on this Mac. They only sync if you sign in and turn Sync on.\(notesAlsoSent)")
                }
                fact("person.crop.circle", "Contacts, calendar and projects", namesStay ? "Stay here" : "Some names sent", stays: namesStay,
                     namesDetail)
                fact("chart.bar.xaxis", "Analytics", "None collected", stays: true,
                     "No tracking, telemetry or crash reports. The app also goes online to download models (when you ask, when you turn on Meetings, or in the background after you choose FnSpeak Cloud) and to check for updates when you click the button.")
            }

            #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
            CaptureSettingsSection()
            #endif

            KitSection(title: "History") {
                KitPicker("Keep dictation history", selection: keepChoice) {
                    ForEach(HistoryKeep.presets, id: \.self) { days in
                        Text(HistoryKeep.label(days: days)).tag(HistoryKeep.days(days))
                    }
                    Text("Custom…").tag(HistoryKeep.custom)
                }
                .onChange(of: prefs.historyDays) { engine.purgeHistory(olderThanDays: prefs.historyDays) { _ in } }
                if keepChoice.wrappedValue == .custom {
                    Stepper("Keep for \(HistoryKeep.label(days: prefs.historyDays).lowercased())", value: $prefs.historyDays, in: HistoryKeep.range)
                }
                Text("History is the text only, stored on this Mac, and older entries are deleted automatically.")
                    .font(.callout).foregroundStyle(.secondary)
                Button("Clear history…") { confirmClearHistory = true }
                    .confirmationDialog("Delete all dictation history?", isPresented: $confirmClearHistory) {
                        Button("Delete history", role: .destructive) {
                            RecentDictations.shared.clear()
                            DictationSafetyNet.shared.discardAll()
                            engine.purgeHistory(olderThanDays: 0) { count in
                                notice = count.map { "Deleted \($0) dictations." } ?? "Couldn't clear history."
                            }
                        }
                    } message: {
                        Text("This can't be undone.")
                    }
            }

            KitSection(title: "Vocabulary") {
                Button("Delete all vocabulary…") { confirmDeleteVocabulary = true }
                    .confirmationDialog("Delete every term?", isPresented: $confirmDeleteVocabulary) {
                        Button("Delete all terms", role: .destructive) {
                            engine.clearVocabulary { count in notice = "Deleted \(count) terms." }
                        }
                    } message: {
                        Text("Names from projects, contacts and your calendar come back at the next re-index unless you turn those off in Apps and context, or disconnect Contacts under Connectors.")
                    }
            }

            KitSection(title: "Your data") {
                LabeledContent("Folder", value: ModelLocator.supportDirectory.path.replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                Button("Open data folder") {
                    try? FileManager.default.createDirectory(at: ModelLocator.supportDirectory, withIntermediateDirectories: true)
                    NSWorkspace.shared.open(ModelLocator.supportDirectory)
                }
                if let notice { Text(notice).font(.callout).foregroundStyle(.secondary) }
            }
        }
    }

    /// What `DictationSafetyNet` does, said wherever a dictation's audio is.
    private static let keptAudio = "If a dictation doesn't come through, its audio stays on this Mac for up to a day so you can try again. That never happens in password fields, in apps you've excluded or during meetings."

    /// The history dropdown over the stored number of days.
    private var keepChoice: Binding<HistoryKeep> {
        Binding(
            get: { customPicked ? .custom : HistoryKeep.choice(for: prefs.historyDays) },
            set: { choice in
                customPicked = choice == .custom
                let days = HistoryKeep.days(for: choice, current: prefs.historyDays)
                if days != prefs.historyDays { prefs.historyDays = days }
            }
        )
    }

    /// Notes and meetings are going to the account's server.
    private var syncing: Bool { account.isSignedIn && prefs.syncEnabled }

    /// Dictation goes to FnSpeak Cloud itself, signed in, so it gets the
    /// same green as staying here. Signed out it isn't really happening, and
    /// a self-hosted server isn't ours to vouch for: both keep the caution.
    private var cloudIsSafe: Bool { prefs.usesCloud && account.isSignedIn && account.usesCloud }

    /// The only thing leaving is dictation to FnSpeak Cloud.
    private var onlyCloudLeaves: Bool { cloudIsSafe && !syncing && !webhookOn }

    private var webhookOn: Bool { Webhook.endpoint != nil }

    /// A model off this Mac writes summaries and titles: FnSpeak Cloud or
    /// the user's own provider.
    private var summariesLeave: Bool { prefs.usesCloud || prefs.mode == "ownModel" }

    private var summaryPlace: String { prefs.usesCloud ? "FnSpeak Cloud" : prefs.cloudProvider.label }

    private var notesStay: Bool { !summariesLeave && !webhookOn }

    /// What else happens to notes and meetings, after a leading space.
    private var notesAlsoSent: String {
        var out = ""
        if summariesLeave {
            out += " Meeting transcripts go to \(summaryPlace) for summaries, and an untitled note's text for a title."
        }
        if webhookOn { out += " New and changed notes and finished meetings are posted to your webhook." }
        return out
    }

    private var namesStay: Bool { !summariesLeave && !prefs.calendarAppendSummary }

    private var namesDetail: String {
        var out = "Names are read on this Mac and kept in a local list."
        if summariesLeave {
            out += " With \(summaryPlace), \(Self.vocabularySent) go with each request to help spell them, whether you say them or not. Meeting summaries also get the event's title and who's in it."
        }
        if prefs.calendarAppendSummary {
            out += " A recorded meeting's summary is added to its calendar event, which your calendar service then syncs."
        }
        return out
    }

    static let vocabularySent = "up to 40 of your vocabulary words, which can include names from Contacts and Calendar,"

    /// What is leaving this Mac right now, in a few words each.
    private var leaving: [String] {
        var out: [String] = []
        if prefs.usesCloud {
            out.append("dictation audio and context, meeting transcripts and untitled notes, to FnSpeak Cloud")
        } else if prefs.mode == "ownModel" {
            out.append("dictation text, meeting transcripts and untitled notes, to \(prefs.cloudProvider.label)")
        }
        if syncing { out.append("notes and meetings, to sync them") }
        if webhookOn { out.append("notes and meetings, to your webhook") }
        return out
    }

    /// One kind of data: what it is, where it goes in two words, then the
    /// detail. `stays` draws the tag green: kept here, or sent to FnSpeak Cloud.
    private func fact(_ symbol: String, _ title: String, _ status: String, stays: Bool, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol).frame(width: 20).foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title).fontWeight(.medium)
                    Spacer()
                    KitTag(text: status, kind: stays ? .good : .warning)
                }
                Text(detail).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// How long dictation history is kept, as the dropdown offers it. The stored
/// preference is still a plain number of days from 1 to 365; there is no
/// "forever", since 0 means delete everything.
enum HistoryKeep: Hashable {
    case days(Int)
    case custom

    static let presets = [1, 7, 30, 90, 365]
    /// What the custom number entry allows, as before.
    static let range = 1...365

    /// The choice that shows for a stored number of days.
    static func choice(for days: Int) -> HistoryKeep {
        presets.contains(days) ? .days(days) : .custom
    }

    /// The number of days to store for a choice. Custom keeps what's there.
    static func days(for choice: HistoryKeep, current: Int) -> Int {
        switch choice {
        case .days(let days): return days
        case .custom: return min(max(current, range.lowerBound), range.upperBound)
        }
    }

    static func label(days: Int) -> String {
        switch days {
        case 1: return "1 day"
        case 365: return "1 year"
        default: return "\(days) days"
        }
    }
}
