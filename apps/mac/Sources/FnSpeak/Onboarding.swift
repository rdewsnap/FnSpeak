// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import SwiftUI

/// The first-run steps, in order. Connectors can be skipped. The hotkey is
/// picked before the try-it box, which comes last so onboarding ends on a
/// working dictation.
enum OnboardingStep: Int, CaseIterable {
    /// `cleanup` is the mode step: on this Mac or FnSpeak Cloud, and meetings.
    case permissions, cleanup, models, connectors, hotkey, tryIt

    var title: String {
        switch self {
        case .permissions: return "Welcome to FnSpeak"
        case .cleanup: return "Where should FnSpeak run?"
        case .models: return "Get the models"
        case .connectors: return "Connect what you use"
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
        case .connectors, .hotkey, .tryIt: return true
        }
    }

    /// The forward button's words: the connectors step says Skip until
    /// something is connected or a word is added.
    static func continueTitle(on step: OnboardingStep, connectedAny: Bool) -> String {
        step == .connectors && !connectedAny ? "Skip" : "Continue"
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


/// Made-up states for drawing onboarding without touching macOS, the
/// account or the settings: DevTools and snapshot renders only.
struct OnboardingPreview {
    var choice: String?
    var offlineBackup = true
    var meetings = false
    var plan: CloudPlanState = .signedOut
    var connectors: [OnboardingConnector: ConnectorState] = [:]
    var words: [String] = []
    var hardware: Hardware?
}

/// First run: permissions; where FnSpeak runs (the hardware check's pick is
/// marked, but the user has to choose) and whether they record meetings; one
/// install of the models if any are needed; connectors, which can be
/// skipped; the hotkey; then a try-it box.
struct OnboardingView: View {
    @ObservedObject var prefs = Preferences.shared
    @ObservedObject var engine: EngineController
    let hardware: Hardware
    /// Called when the try-it step opens, with the chosen cleanup mode: the
    /// engine and hotkey have to be running for it to work.
    let prepare: (String) -> Void
    let onDone: () -> Void
    /// The step to open on; only the snapshot tools start anywhere but the first.
    var startAt = 0
    var preview: OnboardingPreview?

    /// The window's size. Every step fits it; a long one scrolls.
    static let size = CGSize(width: 600, height: 640)

    private typealias Step = OnboardingStep

    @State private var step = Step.permissions
    @State private var micStatus = AVCaptureDevice.authorizationStatus(for: .audio)
    @State private var axGranted = ContextReader.requestAccessibility(prompt: false)
    /// Nothing until the user picks: there's no getting past without a choice.
    @State private var choice: String?
    /// With Cloud: also install the models on this Mac, for dictating with
    /// no connection. Ticked unless the user unticks it.
    @State private var offlineBackup = true
    /// "I'll record meetings with FnSpeak", saved as `meetingsEnabled` as
    /// it's ticked. Meetings need models dictation doesn't, so they're only
    /// fetched for someone who ticks it, and with it off nothing about
    /// meetings shows up afterwards.
    @State private var recordsMeetings = Preferences.shared.meetingsEnabled
    @State private var practice = ""
    /// The models listed on the download step.
    @State private var shownModels: [ModelDownloader.Item] = []
    /// Downloads started here that weren't on disk, so a change of mind can stop them.
    @State private var startedHere: Set<ModelDownloader.Item> = []
    @State private var connectedAny = false
    /// Words added on the connectors step, kept when going back and forth.
    @State private var yourWords: [String] = []
    @ObservedObject private var downloader = ModelDownloader.shared
    @ObservedObject private var account = AccountController.shared
    @FocusState private var practiceFocused: Bool
    /// Custom… was picked in the try-it box: the hotkey step opens with
    /// the recorder listening.
    @State private var recordCustomKey = false

    private let poll = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
                .padding(.horizontal, Theme.Space.xl)
                .padding(.top, Theme.Space.xl)
                .padding(.bottom, Theme.Space.l)
            ScrollView {
                Group {
                    switch step {
                    case .permissions: permissions
                    case .cleanup: mode
                    case .models: models
                    case .connectors:
                        ConnectorsStep(meetings: recordsMeetings, usesCloud: choice == "cloud", preview: preview.map(\.connectors), connectedAny: $connectedAny,
                                       words: $yourWords, engine: engine)
                    case .hotkey: HotkeyStep(prefs: prefs, recordAtOnce: recordCustomKey).onDisappear { recordCustomKey = false }
                    case .tryIt: tryIt
                    }
                }
                .frame(maxWidth: .infinity, alignment: .topLeading)
                .padding(.horizontal, Theme.Space.xl)
                .padding(.bottom, Theme.Space.l)
            }
            .scrollBounceBehavior(.basedOnSize)
            Rectangle().fill(Theme.line).frame(height: 1)
            footer
                .padding(.horizontal, Theme.Space.xl)
                .padding(.vertical, Theme.Space.l)
        }
        .frame(width: Self.size.width, height: Self.size.height)
        .background(Theme.page)
        .skinned()
        .onAppear {
            if let start = Step(rawValue: startAt) { step = start }
            if let preview {
                choice = preview.choice
                offlineBackup = preview.offlineBackup
                recordsMeetings = preview.meetings
                yourWords = preview.words
            } else {
                account.refresh()
            }
        }
        .onReceive(poll) { _ in
            // Permissions are granted in System Settings, so keep checking.
            micStatus = AVCaptureDevice.authorizationStatus(for: .audio)
            axGranted = ContextReader.requestAccessibility(prompt: false)
        }
        // Back from signing in, or from the website.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if preview == nil { account.refresh() }
        }
    }

    private var micGranted: Bool { micStatus == .authorized }
    private var shownHardware: Hardware { preview?.hardware ?? hardware }
    private var recommended: String { ModeRecommendation.choice(for: shownHardware) }

    // MARK: - Header and footer

    private var header: some View {
        VStack(alignment: .leading, spacing: Theme.Space.xs) {
            Text(step.title).font(Theme.Fonts.title).foregroundStyle(Theme.text)
                .accessibilityAddTraits(.isHeader)
            if let subtitle {
                Text(subtitle).font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var subtitle: String? {
        switch step {
        case .permissions:
            return "Hold a key, talk, let go. FnSpeak types what you meant, spelled the way your projects and contacts spell it."
        case .cleanup:
            return ModeRecommendation.reason(memoryGb: shownHardware.totalMemoryGb, appleSilicon: shownHardware.appleSilicon,
                                             recommended: recommended)
        case .models:
            return choice != "cloud"
                ? "FnSpeak runs its models on this Mac, so they're downloaded once, now. Your voice never leaves the machine."
                : offlineBackup
                ? "FnSpeak Cloud does the work. These stay on this Mac for when there's no connection, and download in the background."
                : "FnSpeak Cloud does the dictation. Meetings are transcribed on this Mac, so they need these."
        case .connectors:
            return recordsMeetings
                ? "Optional. Calendars name your meetings and who's in them; contacts and notes help FnSpeak spell names and keep what you say."
                : "Optional. Contacts help FnSpeak spell the names you say, and your notes can go where you keep the rest."
        case .hotkey:
            return "The key you hold to dictate, in any app. You can change it any time in Settings."
        case .tryIt:
            return nil
        }
    }

    private var footer: some View {
        HStack(spacing: Theme.Space.m) {
            Button("Back") { move(by: -1) }
                .buttonStyle(.kit)
                .opacity(step == .permissions ? 0 : 1)
                .disabled(step == .permissions)
                .accessibilityHidden(step == .permissions)
            Spacer()
            HStack(spacing: 6) {
                ForEach(Step.allCases, id: \.rawValue) { s in
                    Capsule()
                        .fill(s == step ? Theme.accent : Theme.textFaint.opacity(0.35))
                        .frame(width: s == step ? 16 : 6, height: 6)
                }
            }
            .animation(.easeOut(duration: 0.15), value: step)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Step \(step.rawValue + 1) of \(Step.allCases.count)")
            Spacer()
            if step == Step.allCases.last {
                Button("Start dictating") {
                    prefs.applySetupChoice(choice ?? "local")
                    keepBackupCleanup()
                    if preview == nil { prefs.meetingsEnabled = recordsMeetings }
                    prefs.onboarded = true
                    onDone()
                }
                .buttonStyle(.kitPrimary)
                .keyboardShortcut(.defaultAction)
            } else {
                Button(OnboardingModels.continueTitle(on: step, connectedAny: connectedAny)) { move(by: 1) }
                    .buttonStyle(.kitPrimary)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!OnboardingModels.canContinue(from: step, micGranted: micGranted, choice: choice,
                                                             speechModelReady: speechModelReady))
            }
        }
    }

    // MARK: - Steps

    private var permissions: some View {
        VStack(alignment: .leading, spacing: Theme.Space.l) {
            #if FNSPEAK_TESTER
            TesterNoticeLabel(text: TesterNotice.onboarding)
                .font(Theme.Fonts.support)
                .padding(Theme.Space.m)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous).fill(Theme.warning.opacity(0.1)))
            #endif
            KitSection(title: "Two things macOS has to allow",
                       footer: "These update as soon as you allow them.") {
                ForEach(Permission.allCases) { PermissionRow($0) }
            }
        }
    }

    private var mode: some View {
        VStack(alignment: .leading, spacing: Theme.Space.l) {
            HStack(alignment: .top, spacing: Theme.Space.m) {
                OnboardingChoiceCard(title: "On this Mac", symbol: "laptopcomputer",
                           badge: recommended == "local" ? "Recommended" : nil, selected: choice == "local",
                           action: { pick("local") }) {
                    ChoicePoint("lock", "Your voice never leaves this Mac")
                    ChoicePoint("wifi.slash", "Works with no connection")
                    ChoicePoint("arrow.down.circle", "Downloads the models once")
                }
                OnboardingChoiceCard(title: "FnSpeak Cloud", symbol: "cloud",
                           badge: recommended == "cloud" ? "Recommended" : nil, selected: choice == "cloud",
                           action: { pick("cloud") }) {
                    ChoicePoint("bolt", "Fast on any Mac")
                    ChoicePoint("arrow.up.circle", "Your audio is sent to FnSpeak Cloud")
                    ChoicePoint("person.crop.circle", "Needs an account")
                }
            }
            .fixedSize(horizontal: false, vertical: true)

            if choice == "cloud" {
                KitSection {
                    CloudPlanRow(state: preview?.plan ?? CloudPlanState.of(signedIn: account.isSignedIn, email: account.email,
                                                                            plan: account.plan))
                    VStack(alignment: .leading, spacing: 4) {
                        Toggle(isOn: $offlineBackup) {
                            Text("Also download the models to this Mac, so you can dictate without a connection (recommended)")
                                .font(.system(size: 13))
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .toggleStyle(.kitCheckbox)
                        .onChange(of: offlineBackup) { choicesChanged() }
                        Text(AccountTab.cloudPrivacyLine)
                            .font(.system(size: 12)).foregroundStyle(Theme.textSoft)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.leading, 24)
                    }
                }
            }

            OptInCard(title: "I'll record meetings with FnSpeak",
                      detail: recordsMeetings
                        ? "Transcripts and summaries of your calls. Adds a small model that tells voices apart to the downloads."
                        : "Leave it off and FnSpeak never brings up meetings. You can turn them on later in Settings → Meetings.",
                      symbol: "person.2.wave.2", isOn: $recordsMeetings)
                .onChange(of: recordsMeetings) {
                    if preview == nil { prefs.meetingsEnabled = recordsMeetings }
                    choicesChanged()
                }

            Text("You can change all of this any time in Settings.")
                .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                .padding(.leading, 2)
        }
    }

    private func pick(_ value: String) {
        guard choice != value else { return }
        choice = value
        choicesChanged()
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
        VStack(alignment: .leading, spacing: Theme.Space.m) {
            Card {
                ModelInstallBox(items: shownModels, note: Self.note, onInstall: noteStarted)
            }
            if let size = OfflineModels.sizeNote(recommended: shownHardware.recommendedMode, installing: shownModels) {
                Text(size).font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if choice == "local", shownModels.contains(.cleanup), !ModelDownloader.Item.cleanup.isPresent {
                Text("The cleanup model can finish in the background. Until it lands, FnSpeak uses the instant filter.")
                    .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .onAppear {
            // Fixed when the step opens, so a row stays (ticked) after its download finishes.
            if shownModels.isEmpty { shownModels = neededModels }
        }
    }

    private var tryIt: some View {
        VStack(alignment: .leading, spacing: Theme.Space.m) {
            Text("Click the box, then \(prefs.triggerStyle == "toggle" ? "press" : "hold") **\(prefs.hotkey.displayName)** and say a sentence.")
                .font(.system(size: 14))
            TextField("Your words appear here", text: $practice, axis: .vertical)
                .lineLimit(4...6)
                .textFieldStyle(.plain)
                .font(.system(size: 15))
                .focused($practiceFocused)
                .padding(Theme.Space.m)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous).fill(Theme.raised))
                .overlay(RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous)
                    .strokeBorder(practiceFocused ? Theme.accent : Theme.line, lineWidth: practiceFocused ? 1.5 : 1))
            if practice.isEmpty {
                FnMissingNotice(prefs: prefs, fallback: 15) {
                    recordCustomKey = true
                    step = .hotkey
                }
            }
            tryItStatus
                .font(Theme.Fonts.support)
        }
        .onAppear {
            guard preview == nil else { return }
            prepare(choice ?? "local")
            keepBackupCleanup()
            practiceFocused = true
        }
    }

    @ViewBuilder private var tryItStatus: some View {
        switch engine.status {
        case .loading:
            Label("Loading the speech model…", systemImage: "hourglass").foregroundStyle(Theme.textSoft)
        case .failed(let message):
            Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(Theme.warning)
        case .ready:
            if !practice.isEmpty {
                Label("That's it. This is what dictating feels like everywhere.", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(Theme.good)
            } else if !axGranted {
                Label("The hotkey needs Accessibility. Go back and allow it.", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.warning)
            } else if let hint = OnboardingModels.tryItHint(blocked: engine.blockedReason != nil,
                                                            downloading: downloader.isBusy) {
                Label(hint, systemImage: "person.crop.circle.badge.questionmark").foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
                if !downloader.isBusy {
                    Button("Download the models") {
                        ModelInstallWindow.show(OfflineModels.toInstall(isPresent: \.isPresent))
                    }
                }
            } else {
                Label("Ready when you are.", systemImage: "mic").foregroundStyle(Theme.textSoft)
            }
        }
    }

    // MARK: - Moving between steps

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
