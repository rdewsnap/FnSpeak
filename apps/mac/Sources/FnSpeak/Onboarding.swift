// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import SwiftUI

/// The first-run steps, in order. The hotkey is picked before the try-it
/// box, which comes last so onboarding ends on a working dictation.
enum OnboardingStep: Int, CaseIterable {
    case permissions, cleanup, models, hotkey, tryIt

    var title: String {
        switch self {
        case .permissions: return "Welcome to FnSpeak"
        case .cleanup: return "How should it clean up?"
        case .models: return "Get the models"
        case .hotkey: return "Pick your hotkey"
        case .tryIt: return "Try it"
        }
    }
}

/// Which models the onboarding download step asks for.
enum OnboardingModels {
    /// The setup choices onboarding offers. "Filter only" is no longer one;
    /// it still works for anyone who already has it set.
    static let choices = ["local", "cloud"]

    /// What still has to be downloaded for a setup choice, in the order
    /// shown, all fetched by one install.
    ///
    /// Speech and cleanup always come together: Local runs on them, and
    /// FnSpeak Cloud, which does both itself, keeps them only as the offline
    /// backup the user can turn down. Meetings are transcribed on this Mac
    /// whatever the choice, so they bring the speech model too, and the
    /// speaker model.
    static func needed(choice: String, offlineBackup: Bool, recordsMeetings: Bool,
                       isPresent: (ModelDownloader.Item) -> Bool,
                       lacksSummaryModel: Bool) -> [ModelDownloader.Item] {
        let local = choice == "local"
        var needed: [ModelDownloader.Item] = local || offlineBackup ? OfflineModels.backup : []
        if recordsMeetings {
            if !needed.contains(.whisper) { needed.append(.whisper) }
            needed.append(.speakers)
            // The cleanup download is a general model and writes summaries
            // itself. Only a Mac that already has a cleanup-only model
            // needs a second one for them. On Cloud, Cloud writes them.
            if local, lacksSummaryModel { needed.append(.general) }
        }
        return needed.filter { !isPresent($0) }
    }

    /// Whether Continue works on `step`. A choice has to be made, and Local
    /// can't start without its speech model; Cloud works while its backup
    /// downloads.
    static func canContinue(from step: OnboardingStep, micGranted: Bool, choice: String?, speechModelReady: Bool) -> Bool {
        switch step {
        case .permissions: return micGranted
        case .cleanup: return choice != nil
        case .models: return choice != "local" || speechModelReady
        case .hotkey, .tryIt: return true
        }
    }

    /// Downloads this onboarding started that the choices no longer want:
    /// stopped, so unticking the backup (or the meetings box, or switching
    /// choice) takes back what ticking it began. Models already on disk,
    /// whether the user had them before or they've just finished, are left.
    static func toCancel(started: Set<ModelDownloader.Item>, needed: [ModelDownloader.Item],
                         isPresent: (ModelDownloader.Item) -> Bool) -> [ModelDownloader.Item] {
        ModelDownloader.Item.allCases.filter { started.contains($0) && !needed.contains($0) && !isPresent($0) }
    }

    /// What the try-it step says when a key press can't dictate yet:
    /// FnSpeak Cloud with no account and no speech model here.
    static func tryItHint(blocked: Bool, downloading: Bool) -> String? {
        guard blocked else { return nil }
        return downloading
            ? "To try it now, sign in under Settings → Account. Or wait for the models to finish downloading."
            : "To try it, sign in under Settings → Account, or download the models to dictate on this Mac."
    }
}

/// First run: permissions, the cleanup mode (the hardware check's pick is
/// marked, but the user has to choose), one install of the models if any are
/// needed, the hotkey, then a try-it box.
struct OnboardingView: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    let hardware: Hardware
    /// Called when the try-it step opens, with the chosen cleanup mode: the
    /// engine and hotkey have to be running for it to work.
    let prepare: (String) -> Void
    let onDone: () -> Void
    /// The step to open on; only the snapshot tool starts anywhere but the first.
    var startAt = 0

    private typealias Step = OnboardingStep

    @State private var step = Step.permissions
    @State private var micStatus = AVCaptureDevice.authorizationStatus(for: .audio)
    @State private var axGranted = ContextReader.requestAccessibility(prompt: false)
    /// Nothing until the user picks: there's no getting past without a choice.
    @State private var choice: String?
    /// With Cloud: also install the models on this Mac, for dictating with
    /// no connection. Ticked unless the user unticks it.
    @State private var offlineBackup = true
    /// Meetings need models that dictation doesn't, so they're only fetched
    /// for someone who says they'll record meetings.
    @State private var recordsMeetings = false
    @State private var practice = ""
    /// The models listed on the download step.
    @State private var shownModels: [ModelDownloader.Item] = []
    /// Downloads started here that weren't on disk, so a change of mind can stop them.
    @State private var startedHere: Set<ModelDownloader.Item> = []
    @ObservedObject private var downloader = ModelDownloader.shared
    @FocusState private var practiceFocused: Bool
    /// Custom… was picked in the try-it box: the hotkey step opens with
    /// the recorder listening.
    @State private var recordCustomKey = false

    private let poll = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(step.title).font(Theme.Fonts.title)

            Group {
                switch step {
                case .permissions: permissions
                case .cleanup: cleanup
                case .models: models
                case .hotkey: hotkey
                case .tryIt: tryIt
                }
            }
            .frame(maxWidth: .infinity, alignment: .topLeading)

            Spacer(minLength: 0)
            footer
        }
        .padding(24)
        .frame(width: 540, height: 480)
        .onAppear {
            if let start = Step(rawValue: startAt) { step = start }
        }
        .onReceive(poll) { _ in
            // Permissions are granted in System Settings, so keep checking.
            micStatus = AVCaptureDevice.authorizationStatus(for: .audio)
            axGranted = ContextReader.requestAccessibility(prompt: false)
        }
    }

    private var micGranted: Bool { micStatus == .authorized }

    // MARK: - Steps

    private var permissions: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Hold a key, talk, let go. FnSpeak types what you meant, spelled the way your projects and contacts spell it.")
            #if FNSPEAK_TESTER
            TesterNoticeLabel(text: TesterNotice.onboarding)
            #endif
            GroupBox("Two things macOS has to allow") {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(Permission.allCases) { PermissionRow($0) }
                }
                .padding(4)
            }
            Text("These update as soon as you allow them.").font(.callout).foregroundStyle(.secondary)
        }
    }

    private var cleanup: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(String(format: "This Mac has %.0f GB of memory.", hardware.totalMemoryGb)).foregroundStyle(.secondary)
            Picker("", selection: $choice) {
                ForEach(OnboardingModels.choices, id: \.self) { Text(label(for: $0)).tag(Optional($0)) }
            }
            .pickerStyle(.radioGroup)
            .labelsHidden()
            .onChange(of: choice) { choicesChanged() }
            if choice == "cloud" {
                Toggle("Also download the models to this Mac, so you can dictate without an internet connection (recommended)",
                       isOn: $offlineBackup)
                    .toggleStyle(.checkbox)
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .onChange(of: offlineBackup) { choicesChanged() }
                Text(offlineBackup
                     ? "Sign in under Settings → Account. Until then, FnSpeak runs on this Mac once the models are downloaded."
                     : "Sign in under Settings → Account. Without an account and a connection you can't dictate.")
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text("You can change this any time in Settings.").font(.callout).foregroundStyle(.secondary)
            Divider().padding(.vertical, 4)
            Toggle("I'll record meetings with FnSpeak too", isOn: $recordsMeetings)
                .onChange(of: recordsMeetings) { choicesChanged() }
            Text("Adds what meetings need to the downloads: a small model that tells the people on a call apart, and one that can write summaries if this Mac doesn't have one. Leave it off and you can still get them later from a meeting.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func label(for choice: String) -> String {
        let label = choice == "cloud"
            ? "FnSpeak Cloud: fast on any Mac. Your audio is sent to FnSpeak Cloud."
            : "Local model: everything stays on this Mac"
        return choice == EngineController.name(of: hardware.recommendedMode) ? label + " (recommended for this Mac)" : label
    }

    /// What still has to be downloaded for the chosen setup.
    private var neededModels: [ModelDownloader.Item] {
        _ = downloader.revision
        guard let choice else { return [] }
        return OnboardingModels.needed(choice: choice, offlineBackup: offlineBackup, recordsMeetings: recordsMeetings,
                                       isPresent: \.isPresent, lacksSummaryModel: ModelLocator.lacksSummaryModel)
    }

    private static func note(for item: ModelDownloader.Item) -> String? {
        switch item {
        case .whisper: return "Turns your voice into text."
        case .cleanup: return "Tidies what you said."
        case .speakers: return "Tells the people on a call apart."
        case .general: return "Writes meeting summaries."
        case .parakeet: return nil
        }
    }

    private var speechModelReady: Bool {
        _ = downloader.revision
        return ModelDownloader.Item.whisper.isPresent
    }

    private var models: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(choice != "cloud"
                 ? "FnSpeak runs its models on this Mac, so they're downloaded once, now. Your voice never leaves the machine."
                 : offlineBackup
                 ? "FnSpeak Cloud does the work. These stay on this Mac for when there's no connection, and download in the background."
                 : "FnSpeak Cloud does the dictation. Meetings are transcribed on this Mac, so they need these.")
                .fixedSize(horizontal: false, vertical: true)
            GroupBox {
                ModelInstallBox(items: shownModels, note: Self.note, onInstall: noteStarted).padding(4)
            }
            if let size = OfflineModels.sizeNote(recommended: hardware.recommendedMode, installing: shownModels) {
                Text(size).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if choice == "local", shownModels.contains(.cleanup), !ModelDownloader.Item.cleanup.isPresent {
                Text("The cleanup model can finish in the background. Until it lands, FnSpeak uses the instant filter.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
        .onAppear {
            // Fixed when the step opens, so a row stays (ticked) after its download finishes.
            if shownModels.isEmpty { shownModels = neededModels }
        }
    }

    private var tryIt: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Click the box, then \(prefs.triggerStyle == "toggle" ? "press" : "hold") **\(prefs.hotkey.displayName)** and say a sentence.")
            TextField("Your words appear here", text: $practice, axis: .vertical)
                .lineLimit(3...5)
                .textFieldStyle(.roundedBorder)
                .focused($practiceFocused)
            if practice.isEmpty {
                FnMissingNotice(prefs: prefs, fallback: 15) {
                    recordCustomKey = true
                    step = .hotkey
                }
            }
            switch engine.status {
            case .loading:
                Label("Loading the speech model…", systemImage: "hourglass").foregroundStyle(.secondary)
            case .failed(let message):
                Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            case .ready:
                if !practice.isEmpty {
                    Label("That's it. This is what dictating feels like everywhere.", systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                } else if !axGranted {
                    Label("The hotkey needs Accessibility. Go back and allow it.", systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                } else if let hint = OnboardingModels.tryItHint(blocked: engine.blockedReason != nil,
                                                                downloading: downloader.isBusy) {
                    Label(hint, systemImage: "person.crop.circle.badge.questionmark").foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if !downloader.isBusy {
                        Button("Download the models") {
                            ModelInstallWindow.show(OfflineModels.toInstall(isPresent: \.isPresent))
                        }
                    }
                } else {
                    Label("Ready when you are.", systemImage: "mic").foregroundStyle(.secondary)
                }
            }
        }
        .onAppear {
            prepare(choice ?? "local")
            keepBackupCleanup()
            practiceFocused = true
        }
    }

    private var hotkey: some View {
        Form {
            HotkeyChooser(prefs: prefs, recordAtOnce: recordCustomKey)
        }
        .onDisappear { recordCustomKey = false }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
    }

    // MARK: - Footer

    private var footer: some View {
        HStack {
            if step != .permissions {
                Button("Back") { move(by: -1) }
            }
            Spacer()
            HStack(spacing: 6) {
                ForEach(Step.allCases, id: \.rawValue) { s in
                    Circle().fill(s == step ? Theme.accent : Color.secondary.opacity(0.3)).frame(width: 6, height: 6)
                }
            }
            Spacer()
            if step == Step.allCases.last {
                Button("Start dictating") {
                    prefs.applySetupChoice(choice ?? "local")
                    keepBackupCleanup()
                    prefs.onboarded = true
                    onDone()
                }
                .keyboardShortcut(.defaultAction)
            } else {
                Button("Continue") { move(by: 1) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!OnboardingModels.canContinue(from: step, micGranted: micGranted, choice: choice,
                                                             speechModelReady: speechModelReady))
            }
        }
    }

    /// Cloud with the backup: what "Run on this Mac" switches to is the
    /// cleanup model being downloaded, not the filter. (Cloud's offline
    /// fallback uses that model whenever it's on disk, whatever this says.)
    private func keepBackupCleanup() {
        if choice == "cloud", offlineBackup { prefs.mode = "local" }
    }

    private func noteStarted(_ items: [ModelDownloader.Item]) {
        startedHere.formUnion(items)
    }

    /// A choice changed: the download list is worked out again, and any
    /// download this onboarding started that's no longer wanted is stopped.
    private func choicesChanged() {
        shownModels = []
        let stop = OnboardingModels.toCancel(started: startedHere, needed: neededModels, isPresent: \.isPresent)
        guard !stop.isEmpty else { return }
        Log.info("Onboarding: stopped downloads no longer wanted: \(stop.map(\.rawValue).joined(separator: ", "))")
        downloader.cancel(stop)
        startedHere.subtract(stop)
    }

    private func move(by delta: Int) {
        // Ticking the backup is asking for it: leaving the step starts the
        // install if the button wasn't pressed.
        if step == .models, delta > 0 {
            noteStarted(shownModels.filter { !$0.isPresent })
            downloader.install(shownModels)
        }
        guard var next = Step(rawValue: step.rawValue + delta) else { return }
        // Nothing to download: skip that step in either direction.
        if next == .models, shownModels.isEmpty, neededModels.isEmpty {
            guard let beyond = Step(rawValue: next.rawValue + delta) else { return }
            next = beyond
        }
        step = next
    }
}
