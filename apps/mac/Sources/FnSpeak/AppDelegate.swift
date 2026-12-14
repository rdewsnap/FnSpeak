// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import AVFoundation
import Combine
import SwiftUI

final class AppDelegate: NSObject, NSApplicationDelegate {
    private let prefs = Preferences.shared
    private let engine = EngineController()
    private let recorder = AudioRecorder()
    private let hotkeys = HotkeyMonitor()
    private let overlay = Overlay()
    private lazy var copyBar = CopyBar(overlay: overlay)
    private let safetyNet = DictationSafetyNet.shared
    private var wakeWarmUp: WakeWarmUp?
    private var promptObserver: AnyCancellable?
    private var inCallObserver: AnyCancellable?
    private var phaseObserver: AnyCancellable?
    private var agendaObserver: AnyCancellable?
    private var meetingsObserver: AnyCancellable?
    /// What `meetingsEnabled` was last seen as, to tell a switch from launch.
    private var meetingsWereEnabled: Bool?
    /// The calendar event a call was last noticed during.
    private var detectedCall: MeetingCalendar.Event?
    /// Meetings whose pill prompt was used or waved away.
    private var dismissedPrompts = MeetingPromptDismissals()
    private let editWatcher = EditWatcher()
    #if FNSPEAK_CAPTURE
    private lazy var capture = CaptureController { [overlay] in overlay.show(.message($0)) }
    #endif
    private lazy var indexer = PersonalIndexer(engine: engine)
    private let notes = NotesController.shared
    private lazy var meetings = MeetingController(engine: engine, overlay: overlay)

    private var statusItem: NSStatusItem!
    private var mainWindow: MainWindowController?
    private var settingsWindow: SettingsWindowController?
    /// Keeps Settings on the main window while both are open.
    private let settingsDocking = SettingsDocking()
    private var onboardingWindow: NSWindow?
    private var prefsObserver: AnyCancellable?
    private var signalSources: [DispatchSourceSignal] = []

    private enum Phase { case idle, listening, processing }
    private var phase = Phase.idle {
        didSet {
            updateStatusIcon()
            // The pill is the dictation's now.
            lookingForCall = false
            if phase == .idle, !afterRecording.isEmpty { DispatchQueue.main.async { [weak self] in self?.runAfterRecording() } }
        }
    }

    /// What an older dictation had to show while a newer one was recording
    /// or finishing: its card or its error. Shown once nothing is.
    private var afterRecording: [() -> Void] = []

    /// Do `work` now if no dictation is recording or finishing, else after.
    private func whenRecordingDone(_ work: @escaping () -> Void) {
        afterRecording.append(work)
        runAfterRecording()
    }

    /// An older dictation's card waiting for the newer one.
    private var waitingCard = NewestCard()

    private func card(_ text: String, newest: Bool) {
        guard newest else {
            waitingCard.wait(text)
            return whenRecordingDone { [weak self] in
                guard let self, let text = self.waitingCard.take() else { return }
                self.copyBar.show(text)
            }
        }
        waitingCard.shownNewer()
        copyBar.show(text)
    }

    private func runAfterRecording() {
        guard phase == .idle, !recorder.isRecording else { return }
        let waiting = afterRecording
        afterRecording = []
        waiting.forEach { $0() }
    }

    /// Captured when recording starts, so the text goes where the user was.
    private var pendingContext: Context?
    /// The secure-input lock was seen at some point while recording.
    private var sawSecureInput = false
    /// What had focus when the dictation began, and in which app, to tell
    /// whether the user has clicked out of the field by the time it's done.
    private var pendingFocus: (target: TextInserter.Target, pid: pid_t?, element: AXUIElement?) = (.unknown, nil, nil)
    /// The engine is transcribing the current recording as it goes.
    private var liveDictation = false
    /// The raw transcript is kept with it: the engine's last one may be a
    /// phone dictation that came in since.
    private var lastInsert: (text: String, appId: String, raw: String)?
    private var started = false
    private var heardSpeech = false
    private var silentSince: Date?

    func applicationDidFinishLaunching(_ notification: Notification) {
        let atLogin = Self.launchedAtLogin
        Log.info("FnSpeak \(AppInfo.version) starting on macOS \(ProcessInfo.processInfo.operatingSystemVersionString)\(atLogin ? ", at login" : "")")
        Log.info("Permissions: microphone \(Self.microphoneState), accessibility \(ContextReader.requestAccessibility(prompt: false) ? "allowed" : "off")")
        quitOnTerminationSignal()
        ContextReader.limitWaits()
        ElectronAccessibility.startWatching()
        MainMenu.install(target: self, settings: #selector(openSettings), about: #selector(openAbout))
        if let folder = ProcessInfo.processInfo.environment["FNSPEAK_KIT_GALLERY"] {
            return KitGallery.render(into: URL(fileURLWithPath: folder, isDirectory: true))
        }
        if let directory = DevTools.snapshotDirectory {
            return DevTools.run(engine: engine, indexer: indexer, into: directory)
        }
        Preferences.shared.applyAppearance()
        setUpStatusItem()
        applyPresentation()
        prefsObserver = prefs.objectWillChange.receive(on: DispatchQueue.main).sink { [weak self] in
            self?.applyPresentation()
            FnKeySetting.sync()
        }
        FnKeySetting.sync()
        // Any real window (settings, notes, a meeting) puts the app in the Dock
        // while it's open, so there's something to click on and ⌘Q to press.
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.willCloseNotification, NSWindow.didMiniaturizeNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(windowsChanged(_:)), name: name, object: nil)
        }
        recorder.onLevel = { [weak self] in self?.handleLevel($0) }
        recorder.onFailure = { [weak self] in
            guard let self, self.phase == .listening else { return }
            self.hotkeys.recordingEnded()
            // It went away part-way through: type what was said before that.
            if self.recorder.isRecording { return self.finishRecording() }
            self.cancelRecording()
            self.overlay.show(.error("Couldn't start the microphone"))
        }
        hotkeys.onStart = { [weak self] in self?.startRecording() ?? false }
        hotkeys.onFinish = { [weak self] in self?.finishRecording(releasedAt: $0) }
        hotkeys.onEndSeen = { [recorder] in recorder.hold(from: $0) }
        hotkeys.onCancel = { [weak self] in self?.cancelRecording() }
        hotkeys.onHandsFree = { [weak self] in self?.overlay.show(.listening(handsFree: true)) }
        hotkeys.onSwapToRaw = { [weak self] in self?.swapToRaw() }
        hotkeys.whyNotStarted = { [weak self] in self?.startRefusal ?? "unknown" }
        editWatcher.onEdit = { [weak self] in self?.learn($0) }
        notes.start(engine: engine, toggleMic: { [weak self] in self?.toggleNoteDictation() },
                    cancelMic: { [weak self] in
                        self?.hotkeys.recordingEnded()
                        self?.cancelRecording()
                    },
                    isListening: { [weak self] in self?.phase == .listening })
        meetings.onRecordingChange = { [weak self] in
            self?.updateStatusIcon()
            self?.updateMeetingPrompt()
        }
        meetings.isDictating = { [weak self] in self?.phase != .idle }
        meetings.onCallDetected = { [weak self] event in
            self?.detectedCall = event
            self?.updateMeetingPrompt()
        }
        // The agenda's Transcribe buttons come back once the last meeting's summary is written.
        phaseObserver = meetings.$phase
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.lookForOpenCall() }
        promptObserver = UpcomingMeetings.shared.$meetings
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.lookForOpenCall() }
        inCallObserver = UpcomingMeetings.shared.$inCall
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.updateMeetingPrompt() }
        // "in 9 min" counts down, and a meeting comes into range, between calendar changes.
        let promptTimer = Timer(timeInterval: 30, repeats: true) { [weak self] _ in self?.lookForOpenCall() }
        promptTimer.tolerance = 5
        RunLoop.main.add(promptTimer, forMode: .common)
        overlay.actions = pillActions()
        #if FNSPEAK_CAPTURE
        capture.start()
        #endif
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        startTestDriver()
        #endif
        #if FNSPEAK_TESTER
        ProblemReportContext.engine = engine
        ProblemReportContext.meetingState = { [weak self] in self.map { String(describing: $0.meetings.phase) } ?? "unknown" }
        let onboarded = prefs.onboarded
        DispatchQueue.main.async { TesterNotice.showOnce(onboarded: onboarded) }
        #endif
        agendaObserver = UpcomingMeetings.shared.$today
            .combineLatest(UpcomingMeetings.shared.$later, UpcomingMeetings.shared.$hasCalendarAccess)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.updateAgenda() }
        setUpActions()
        AccountController.shared.engine = engine
        SettingsRouter.shared.openSettingsWindow = { [weak self] in self?.showSettingsWindow() }
        notes.showLibrary = { [weak self] in self?.showSettings(tab: .notesPage) }
        copyBar.saveNote = { [weak self] text, done in
            guard let self else { return done(false) }
            self.notes.addDictation(text, completion: done)
        }
        meetings.showLibrary = { [weak self] in self?.showSettings(tab: .meetingsPage) }
        // Docking a meeting to the edge takes the place of the main window.
        meetings.hideApp = { [weak self] in
            // Settings comes off the main window first, or it goes too.
            self?.settingsDocking.mainWillHide()
            self?.mainWindow?.window?.orderOut(nil)
        }
        // Starts the calendar reads, the pill's Meeting button and (once
        // `begin` has run) the call detector, if meetings are on.
        meetingsObserver = prefs.$meetingsEnabled
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] on in self?.meetingsSwitched(on: on) }
        ModelDownloader.shared.onReady = { [weak self] item in self?.modelArrived(item) }

        MCPSetup.primeConnected()
        ConnectorsModel.shared.refresh()
        if prefs.onboarded {
            begin()
            // Opened by hand, show the window; started at login, stay out of the way.
            // A missing permission means dictation can't work, so say so even then.
            if !atLogin || !Permission.missing.isEmpty { showSettings(tab: .home) }
        } else {
            showOnboarding()
        }
    }

    private static var microphoneState: String {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return "allowed"
        case .notDetermined: return "not asked yet"
        case .denied: return "denied"
        case .restricted: return "restricted"
        @unknown default: return "unknown"
        }
    }

    /// `kill` and friends skip `applicationWillTerminate` unless asked nicely,
    /// which would leave the cleanup server running. Turn them into a quit.
    private func quitOnTerminationSignal() {
        for number in [SIGTERM, SIGINT] {
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
            source.setEventHandler { NSApp.terminate(nil) }
            source.resume()
            signalSources.append(source)
        }
    }

    /// Whether macOS started the app as a login item rather than the user opening it.
    private static var launchedAtLogin: Bool {
        guard let event = NSAppleEventManager.shared().currentAppleEvent, event.eventID == kAEOpenApplication else { return false }
        return event.paramDescriptor(forKeyword: keyAEPropData)?.enumCodeValue == keyAELaunchedAsLogInItem
    }

    /// The pill when a dictation or meeting can't happen on this Mac: why,
    /// and a Download button for the models that would let it. A Whisper
    /// file that wouldn't load is downloaded again.
    private func showOffline(_ code: String) {
        let broken = engine.speechModelBroken
        overlay.showOffline(OfflineModels.message(for: broken ? OfflineModels.brokenModelCode : code)) {
            let items = code == OfflineModels.noModelCode
                ? OfflineModels.forThisSetup(usesCloud: false, mode: self.prefs.mode, stored: self.prefs.speechEngine, isPresent: \.isPresent)
                : OfflineModels.toInstall(after: code, isPresent: \.isPresent)
            ModelInstallWindow.show(items, replacing: broken ? [.whisper] : [])
        }
    }

    /// The pill's buttons. Meeting only while meetings are on.
    private func pillActions() -> [Overlay.PillAction] {
        var actions: [Overlay.PillAction] = [
            .init(id: "dictate", symbol: "mic.fill", label: "Dictate",
                  hint: "Start dictating. Press \(prefs.hotkey.displayName) to finish.", key: prefs.hotkey.displayName) { [weak self] in self?.dictateFromPill() },
            .init(id: "note", symbol: "square.and.pencil", label: "Note",
                  hint: "Jot a note and start talking.") { [weak self] in self?.notes.newNote() },
        ]
        if meetings.gate.showsMeetingButton {
            actions.append(.init(id: "meeting", symbol: "record.circle", label: "Meeting",
                                 hint: "Record and transcribe a meeting.") { [weak self] in self?.meetingFromPill() })
        }
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        // The tester build captures too, but keeps the customer app's pill.
        actions.append(capture.pillAction)
        #endif
        return actions
    }

    /// Meetings were switched on or off (or the app just started). On: read
    /// the calendar, show the Meeting button, notice calls, and, when it was
    /// switched on after onboarding (from Settings), download what meetings
    /// need. Onboarding has its own download step. Off: all of that stops,
    /// reminders too, and whatever was on offer goes. The one place meetings
    /// start and stop; Settings and onboarding only set the preference.
    private func meetingsSwitched(on: Bool) {
        let switchedOn = on && meetingsWereEnabled == false
        meetingsWereEnabled = on
        Log.info("Meetings \(on ? "on" : "off")")
        overlay.actions = pillActions()
        meetings.meetingsSwitched(on: on)
        // The app menu's Meetings… (a hidden item isn't validated again, so set it here).
        NSApp.mainMenu?.items.first?.submenu?.items.first { $0.action == #selector(showMeetings(_:)) }?.isHidden = !on
        if on {
            UpcomingMeetings.shared.start()
            MeetingReminders.shared.start()
            if switchedOn, prefs.onboarded {
                let items = MeetingsGate.modelsToTurnOn(usesCloud: prefs.usesCloud, mode: prefs.mode, isPresent: \.isPresent,
                                                        lacksSummaryModel: ModelLocator.lacksSummaryModel)
                if !items.isEmpty {
                    Log.info("Meetings switched on: downloading \(items.map(\.rawValue).joined(separator: ", "))")
                    ModelDownloader.shared.install(items)
                }
            }
        } else {
            UpcomingMeetings.shared.stop()
            MeetingReminders.shared.stop()
            detectedCall = nil
        }
        updateMeetingPrompt()
    }

    /// Start recording a meeting from a prompt, the agenda or the menu, and
    /// join its call unless it's open already. Without the speech model it says meetings need it and
    /// returns false, so the caller leaves its prompt where it was.
    @discardableResult
    private func startMeeting(title: String, joining meeting: UpcomingMeeting?) -> Bool {
        guard meetings.offersRecording else {
            showOffline(OfflineModels.meetingCode)
            return false
        }
        if let meeting { OpenCall.joinToRecord(meeting) }
        meetings.requestStart(title: title)
        return true
    }

    private func begin() {
        guard !started else { return }
        started = true
        engine.load()
        hotkeys.start()
        startSafetyNet()
        NetworkWatch.start()
        wakeWarmUp = WakeWarmUp { [weak self] wanted in
            // In use already, so warm already.
            guard let self, self.phase == .idle, !self.meetings.isRecording else { return }
            self.recorder.renewSpare()
            self.engine.warmAfterWake(wanted: wanted)
        }
        // Purges old transcripts; the call detector waits for meetings to be on.
        meetings.begin()
        PhoneLink.shared.begin(engine: engine, isMacDictating: { [weak self] in self?.phase != .idle })
        MainActor.assumeIsolated { SyncEngine.shared.start(engine: engine, meetings: meetings) }
        // Contacts and Calendar prompts wait until onboarding is done.
        if prefs.onboarded { scheduleIndexing() }
    }

    private func scheduleIndexing() {
        // Index once the engine has its databases open.
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) { [weak self] in self?.indexer.indexAll() }
    }

    // MARK: - Links and Shortcuts

    /// What fnspeak:// links and the Shortcuts actions can do. Each waits
    /// for the engine, since a link can be what launched the app.
    private func setUpActions() {
        let actions = AppActions.shared
        actions.toggleDictation = { [weak self] in self?.whenEngineReady { self?.toggleNoteDictation() } }
        actions.startMeeting = { [weak self] title in self?.whenEngineReady { self?.meetings.requestStart(title: title) } }
        actions.stopMeeting = { [weak self] in self?.meetings.stop() }
        actions.openMeeting = { [weak self] id in self?.whenEngineReady { self?.meetings.open(id: id) } }
        actions.isRecordingMeeting = { [weak self] in self?.meetings.isRecording ?? false }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            // The browser saying a sign-in is ready to collect. It carries
            // nothing, so it isn't one of the commands other apps can send.
            if url.scheme == "fnspeak", url.host == "signin" {
                // The emailed link, handed over by the browser, brings its
                // token; it is worth nothing without the secret kept here.
                let token = URLComponents(url: url, resolvingAgainstBaseURL: false)?
                    .queryItems?.first { $0.name == "token" }?.value
                if let token, token.hasPrefix("fsl_") {
                    AccountController.shared.completeSignIn(linkToken: token)
                    showSettings(tab: .account)
                } else {
                    AccountController.shared.finishGoogleSignIn()
                }
                continue
            }
            whenEngineReady { URLCommands.handle(url) }
        }
    }

    private var engineWaiters: [() -> Void] = []
    private var engineWatch: AnyCancellable?

    private func whenEngineReady(_ work: @escaping () -> Void) {
        guard !engine.isReady else { return work() }
        if case .failed = engine.status { return work() }
        engineWaiters.append(work)
        guard engineWatch == nil else { return }
        engineWatch = engine.$status
            .receive(on: DispatchQueue.main)
            .sink { [weak self] status in
                guard let self, status != .loading else { return }
                let waiting = self.engineWaiters
                self.engineWaiters = []
                self.engineWatch = nil
                waiting.forEach { $0() }
            }
    }

    // MARK: - Dictation

    /// Why `startRecording` last said no, for the hotkey's log line.
    private var startRefusal = "unknown"

    /// Which recording is the newest. One still finishing when the next
    /// starts leaves the phase and the pill to the new one.
    private var turns = NewestRecording()

    private func startRecording() -> Bool {
        let keyDown = Date()
        // A new dictation replaces the one waiting to be copied.
        copyBar.hide()
        guard !prefs.paused else {
            startRefusal = "paused"
            overlay.show(.message("Dictation is paused"))
            return false
        }
        guard AudioRecorder.hasPermission || AudioRecorder.usesTestAudio else {
            startRefusal = "no microphone permission"
            if AVCaptureDevice.authorizationStatus(for: .audio) == .notDetermined {
                // Never asked, e.g. settings carried over from another Mac or
                // an older name: ask now rather than sending them to Settings.
                AudioRecorder.requestPermission { [weak self] granted in
                    self?.overlay.show(granted ? .message("Microphone allowed. Try again.") : .error("Microphone access is off"))
                }
            } else {
                overlay.show(.error("Microphone is off for FnSpeak in System Settings"))
                // The window says why it's needed and has the button to fix it.
                showSettings(tab: .home)
            }
            return false
        }
        if let front = NSWorkspace.shared.frontmostApplication,
           let id = front.bundleIdentifier, prefs.excludedApps.contains(id) {
            startRefusal = "dictation is off in \(id)"
            overlay.show(.message("Dictation is off in \(front.localizedName ?? "this app")"))
            return false
        }
        // No speech model here and no FnSpeak Cloud: say so now, not after
        // the user has talked. Only looked into without a model: it reads
        // the Keychain, and the microphone is waiting.
        if engine.lacksLocalSpeech, let code = engine.blockedReason {
            startRefusal = "no speech model here and no FnSpeak Cloud"
            showOffline(code)
            return false
        }
        // The microphone before anything that waits on another app: what's
        // said until it opens is lost.
        wakeWarmUp?.dictationBegan()
        do {
            try recorder.start()
            // The key may have come up before there was a recording to say it of.
            hotkeys.reportEndSeen()
        } catch {
            Log.error("Couldn't start recording: \(error.localizedDescription)")
            startRefusal = "the microphone didn't start"
            endLiveDictation()
            overlay.show(.error("Couldn't start the microphone"))
            return false
        }
        let micMs = Int(Date().timeIntervalSince(keyDown) * 1000)
        heardSpeech = false
        silentSince = nil
        Sounds.start(micAlreadyOpen: AudioRecorder.lender != nil)
        turns.began()
        phase = .listening
        // Whatever the user did to the last dictation, they're done with it.
        editWatcher.finish()
        // Still where the user pressed the key: the app in front can't
        // change until this returns.
        let context = ContextReader.current()
        #if FNSPEAK_CAPTURE
        capture.dictationStarting(context: context)
        #endif
        pendingContext = context
        sawSecureInput = SecureInput.isOn
        pendingFocus = (TextInserter.target(), NSWorkspace.shared.frontmostApplication?.processIdentifier, TextInserter.lastElement)
        Log.debug("Key down: microphone asked for after \(micMs) ms, context read after \(Int(Date().timeIntervalSince(keyDown) * 1000)) ms")
        // Transcribe while the user talks, so release has little left to do.
        // Never a password's words on screen.
        let onLive: ((LiveText) -> Void)? = prefs.showLiveWords && !context.secure ? { [weak self] live in
            guard let self, self.phase == .listening, self.pendingContext?.secure == false else { return }
            self.overlay.setLive(.init(settled: live.settled, pending: live.pending))
        } : nil
        // Unless the key is up already: what was said is dictated whole, up
        // to then, once that's handled.
        let sink = recorder.isHeld ? nil : engine.beginDictation(context: context, onLive: onLive)
        liveDictation = sink != nil
        if let sink { recorder.feed(sink) }
        // Words only come with the setting on, a live session, and not on Cloud.
        overlay.expectingWords = onLive != nil && sink != nil && engine.showsLiveWords
        overlay.show(.listening(handsFree: prefs.triggerStyle == "toggle"))
        safetyNet.dictationStarted(.init(place: engine.place, appId: context.appId), secure: context.secure)
        recorder.quiet = context.secure
        return true
    }

    /// A model finished downloading: start using it if it's what was missing.
    private func modelArrived(_ item: ModelDownloader.Item) {
        guard started else { return }
        switch item {
        case .whisper:
            if !engine.isReady { engine.load() } else { engine.adoptLocalSpeech() }
            safetyNet.modelsArrived()
        case .cleanup, .general:
            if item == .cleanup { ModelLocator.useDownloadedCleanupModel() }
            // On Cloud the cleanup model is the offline backup, loaded beside it.
            if prefs.usesCloud || prefs.mode == "local" {
                if engine.isReady { engine.reconfigureCleanup() } else if engine.status != .loading { engine.load() }
            }
        case .speakers, .parakeet:
            break // The next meeting finds the speaker model on its own.
        }
    }

    /// Drop the live session, when a recording ends without being dictated.
    private func endLiveDictation() {
        if liveDictation { engine.cancelDictation() }
        liveDictation = false
    }

    private func startSafetyNet() {
        safetyNet.isFree = { [weak self] in
            guard let self else { return false }
            return self.phase == .idle && !self.recorder.isRecording
        }
        // Not over a dictation being recorded or finished.
        safetyNet.say = { [weak self] state in self?.whenRecordingDone { self?.overlay.show(state) } }
        safetyNet.showModels = { [weak self] in self?.showOffline($0) }
        safetyNet.ask = { [weak self] heading, tryAgain in
            guard let self else { return }
            // The question is drawn on the resting pill, which isn't there now.
            guard !self.meetings.isRecording, self.prefs.overlayPosition != "hidden" else {
                return self.overlay.show(.error(DictationSafetyNet.Words.useMenu))
            }
            // One line, gone in a few seconds; it stays in the menu for a day.
            self.overlay.confirm(.tryAgain(heading), timeout: Overlay.Confirmation.briefLifetime, action: tryAgain)
            self.overlay.show(.hidden)
        }
        safetyNet.run = { [weak self] in self?.dictateAgain($0) }
        safetyNet.remember = { RecentDictations.shared.add($0) }
        safetyNet.showText = { [weak self] in self?.copyBar.show($0, heading: DictationSafetyNet.Words.card) }
        safetyNet.start()
    }

    /// Run a dictation that didn't come through again. It never touches the
    /// live dictation: no phase, no focus, nothing typed.
    private func dictateAgain(_ kept: DictationSafetyNet.Kept) {
        overlay.show(.working)
        if case .failed = engine.status { engine.load() }
        whenEngineReady { [weak self] in
            guard let self else { return }
            guard self.safetyNet.isFree() else { return self.safetyNet.putBack(kept) }
            self.engine.dictateAgain(kept.audio, context: DictationSafetyNet.neutralContext(kept.origin), recorded: kept.origin.place) { [weak self] result in
                if case .failure(let error) = result { Log.error("Trying a dictation again failed: \(error.localizedDescription)") }
                self?.safetyNet.retried(kept, result.map { .init(raw: $0.raw, soundCheck: $0.soundCheck, text: $0.text, insert: $0.insert) })
            }
        }
    }

    /// Type the last dictation again at the cursor.
    @objc func pasteLastDictation() {
        lastInsert = nil
        PasteLast.run(engine: engine, overlay: overlay, copyBar: copyBar)
    }

    /// The same, from the main window: only into `app`, else the copy card.
    func pasteLastDictationFromWindow(onlyInto app: pid_t?) {
        lastInsert = nil
        PasteLast.run(engine: engine, overlay: overlay, copyBar: copyBar, into: .only(app))
    }

    /// `releasedAt`: when the key that ended it went, if one did (see
    /// `AudioRecorder.stop`).
    private func finishRecording(releasedAt: TimeInterval? = nil) {
        let released = Date()
        // Before the tail is waited for: focus can move into a password box
        // while talking.
        settlePrivacy(atRelease: true)
        let audio = recorder.stop(releasedAt: releasedAt)
        let stopMs = Int(Date().timeIntervalSince(released) * 1000)
        Sounds.stop(mic: recorder.lastTimings)
        let soundMs = Int(Date().timeIntervalSince(released) * 1000) - stopMs
        if stopMs + soundMs > 50 { Log.debug("After release: stopping the mic took \(stopMs) ms, the sound \(soundMs) ms") }
        phase = .idle
        guard let context = pendingContext else {
            endLiveDictation()
            return overlay.show(.hidden)
        }
        pendingContext = nil
        let startFocus = pendingFocus
        // Under ~0.3 s there's nothing to transcribe.
        guard audio.count > 4_800 else {
            endLiveDictation()
            return overlay.show(.hidden)
        }
        guard engine.isReady else {
            endLiveDictation()
            if let kept = safetyNet.keep(audio) { return safetyNet.failed(kept, .notReady) }
            if case .failed(let message) = engine.status { return overlay.show(.error(Overlay.reason(message))) }
            return overlay.show(.message("Still loading the speech model"))
        }

        // Kept once the engine is at work, so that nothing holds it up.
        var kept: DictationSafetyNet.Kept?
        overlay.show(.working)
        phase = .processing
        let turn = turns.current
        let done: (Result<Dictation, Error>) -> Void = { [weak self] result in
            guard let self else { return }
            // A newer recording owns the pill. This one says nothing over it:
            // its card or error waits until that one is done.
            let newest = self.turns.isNewest(turn)
            if newest { self.phase = .idle }
            let pill = newest ? self.overlay : nil
            let show: (@escaping () -> Void) -> Void = { work in newest ? work() : self.whenRecordingDone(work) }
            // A password that can't be typed is dropped, never offered to copy.
            let dropPrivate = { show { self.overlay.show(.error(PrivateDictation.notTyped)) } }
            switch result {
            case .success(let dictation):
                #if FNSPEAK_CAPTURE
                self.capture.dictationFinished(dictation, audio: audio, context: context, released: released)
                #endif
                if !context.secure { self.logDictation(dictation, audio: audio, context: context, released: released) }
                if let kept, !self.safetyNet.finished(kept, raw: dictation.raw, soundCheck: dictation.soundCheck) { return }
                let send = dictation.pressEnter && self.prefs.allowSendCommand
                // Typed anywhere but at that cursor, the comma that carries on
                // the last dictation has nothing to join.
                let standalone = dictation.deleteBefore > 0 ? String(dictation.insert.drop(while: { $0 == "," })) : dictation.insert
                let copy = standalone.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !dictation.insert.isEmpty else {
                    // "Send it" on its own sends what's already typed.
                    if send, newest, !self.notes.bar.wantsDictation { TextInserter.pressReturn(after: 0) }
                    pill?.show(.hidden)
                    return
                }
                let frontPid = NSWorkspace.shared.frontmostApplication?.processIdentifier
                let now = TextInserter.target()
                // One overtaken by a newer recording only goes where it was
                // said: the user may be talking into something else by now.
                let sameField = NewestRecording.sameField(startPid: startFocus.pid, nowPid: frontPid,
                                                          startElement: startFocus.element, nowElement: TextInserter.lastElement)
                // A private one, newest or not, only ever goes into its own field.
                guard NewestRecording.mayType(newest: newest, secure: context.secure, sameField: sameField) else {
                    if !context.secure { Log.info("An older dictation finished after the user moved on; opening the card") }
                    #if FNSPEAK_CAPTURE
                    self.capture.dictationDelivered("card")
                    #endif
                    if context.secure { return dropPrivate() }
                    RecentDictations.shared.add(dictation.text)
                    return self.card(copy, newest: newest)
                }
                if self.notes.bar.wantsDictation {
                    // Notes are kept: a password never goes in one.
                    if context.secure { return dropPrivate() }
                    // An older one mustn't save the note the newer is for.
                    if self.notes.insertDictation(standalone, mayFinish: newest) {
                        RecentDictations.shared.add(dictation.text)
                        InsertionMemory.forget()
                        #if FNSPEAK_CAPTURE
                        self.capture.dictationDelivered("notes")
                        #endif
                        pill?.show(.pasted)
                        return
                    }
                }
                // Nowhere to put it: keep the text on screen to copy, rather
                // than pasting into nothing and calling it done.
                let sameApp = startFocus.pid != nil && startFocus.pid == frontPid
                let delivery = TextInserter.delivery(started: startFocus.target, now: now, sameApp: sameApp)
                // Which focus the app in front reported: roles and codes, never text.
                if !context.secure { Log.info("Text target in \(NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "?"): \(TextInserter.lastReading); started \(startFocus.target), same app \(sameApp), so \(delivery)") }
                if delivery == .card {
                    #if FNSPEAK_CAPTURE
                    self.capture.dictationDelivered("card")
                    #endif
                    if context.secure { return dropPrivate() }
                    Log.info("Nothing to paste into; opening the card")
                    RecentDictations.shared.add(dictation.text)
                    InsertionMemory.forget()
                    return self.card(copy, newest: newest)
                }
                // The full stop is only replaced if the cursor is still right after it.
                let carriesOn = dictation.deleteBefore > 0
                    && InsertionMemory.stillAfterLast(appId: NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "")
                let typed = dictation.deleteBefore > 0 && !carriesOn ? standalone : dictation.insert
                if dictation.deleteBefore > 0, !carriesOn, !context.secure { Log.debug("Cursor: moved since the key went down, so the last dictation was left as it was") }
                TextInserter.insert(typed, bundleId: context.appId, replacingPrevious: carriesOn ? 1 : 0)
                #if FNSPEAK_CAPTURE
                self.capture.dictationTyped(typed, deleteBefore: carriesOn ? Int(dictation.deleteBefore) : 0,
                                            delivery: delivery == .pasteOfferingCopy ? "paste_offering_copy" : "pasted")
                #endif
                if send { TextInserter.pressReturn() }
                if context.secure {
                    // Nothing to carry on, swap back or learn from.
                    InsertionMemory.forget()
                    self.lastInsert = nil
                } else {
                    InsertionMemory.remember(typed, appId: context.appId, field: ContextReader.focusedTextElement(),
                                             deleteBefore: carriesOn ? Int(dictation.deleteBefore) : 0)
                    // The raw swap puts back the full stop the comma replaced.
                    self.lastInsert = (typed, context.appId, carriesOn ? ". " + dictation.raw : dictation.raw)
                    // Snippet text isn't something the user dictated; edits to it teach nothing.
                    if self.prefs.learnFromCorrections, dictation.expandedSnippets == 0 { self.editWatcher.watch(typed) }
                    RecentDictations.shared.add(dictation.text)
                }
                guard delivery == .pasteOfferingCopy else {
                    pill?.showPasted(copying: nil)
                    return
                }
                // Pasted without knowing there was a text box: look again once
                // the app has had time to take it, and say what happened.
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) {
                    let outcome = TextInserter.blindPaste(after: TextInserter.target(), answered: TextInserter.lastAnswered,
                                                          appId: NSWorkspace.shared.frontmostApplication?.bundleIdentifier)
                    if !context.secure { Log.info("Text target after the paste: \(TextInserter.lastReading), so \(outcome)") }
                    let newest = self.turns.isNewest(turn)
                    let show: (@escaping () -> Void) -> Void = { work in newest ? work() : self.whenRecordingDone(work) }
                    switch outcome {
                    case .landed:
                        if newest { self.overlay.showPasted(copying: nil) }
                    case .nowhere:
                        if context.secure { return show { self.overlay.show(.error(PrivateDictation.notTyped)) } }
                        self.card(copy, newest: newest)
                    case .cantTell:
                        // No Copy button for a password.
                        if newest { self.overlay.showPasted(copying: context.secure ? nil : copy) }
                    }
                }
            case .failure(let error):
                #if FNSPEAK_CAPTURE
                self.capture.dictationFailed(error, audio: audio, context: context)
                #endif
                Log.error("Dictation failed: \(error.localizedDescription)")
                if let kept { return self.safetyNet.failed(kept, DictationSafetyNet.failure(for: error)) }
                show {
                    if case FnSpeakError.NeedsSpeechModel(let code) = error { return self.showOffline(code) }
                    self.overlay.show(.error(Overlay.reason(for: error)))
                }
            }
        }
        if recorder.heardPastRelease { endLiveDictation() }
        if liveDictation {
            liveDictation = false
            engine.finishDictation(audio, context: context, completion: done)
        } else {
            engine.dictate(audio, context: context, completion: done)
        }
        kept = safetyNet.keep(audio)
    }

    /// Timings, levels and counts of a dictation that may be logged: never the words.
    private func logDictation(_ dictation: Dictation, audio: [Float], context: Context, released: Date) {
        Log.info("Dictation ok: stt \(dictation.sttMs) ms after release (\(dictation.sttLiveMs) ms while talking), cleanup \(dictation.cleanupMs) ms (\(dictation.cleanerLabel)\(dictation.partsReused > 0 ? ", \(dictation.partsReused) cleaned while talking" : "")), \(Int(Date().timeIntervalSince(released) * 1000)) ms from release to text")
        Log.info("Dictation audio: \(audio.count * 1000 / 16_000) ms, \(dictation.soundCheck.isEmpty ? "not measured" : dictation.soundCheck), prompt terms \(dictation.promptTerms), no speech \(dictation.noSpeech < 0 ? "n/a" : String(format: "%.2f", dictation.noSpeech)), \(dictation.raw.split(separator: " ").count) words heard, \(dictation.insert.count) chars typed")
        // Kinds of character only, never the text.
        Log.debug("Cursor: \(describeCursor(textBefore: context.textBefore, textAfter: context.textAfter))\(dictation.deleteBefore > 0 ? ", carried on the last dictation" : "")")
    }

    /// The recording going on turned out to be near a password: from here
    /// on it's kept nowhere, and its words aren't shown.
    /// Unsure only goes up to known while recording; at release an app that
    /// now answers "not a password" makes an unsure start ordinary again,
    /// unless the secure-input lock was ever seen.
    private func latchPrivate(_ privacy: PrivateDictation.Privacy = .known) {
        guard var context = pendingContext else { return }
        let sofar = PrivateDictation.of(context)
        let now = PrivateDictation.combine(sofar, privacy, atRelease: false, sawSecureInput: sawSecureInput)
        guard now != sofar else { return }
        PrivateDictation.apply(now, to: &context)
        pendingContext = context
        // At once, so a Cloud stream that's running is dropped.
        engine.setDictationPrivacy(now)
        guard sofar == .none else { return }
        safetyNet.dictationIsPrivate()
        recorder.quiet = true
        overlay.setLive(.none)
        overlay.expectingWords = false
        #if FNSPEAK_CAPTURE
        capture.dictationTurnedPrivate()
        #endif
    }

    /// The last look at the field before the audio is taken: at release, or
    /// when quitting. Logs "not kept" once the answer is private.
    private func settlePrivacy(atRelease: Bool) {
        guard var context = pendingContext else { return }
        if SecureInput.isOn { sawSecureInput = true }
        let sofar = PrivateDictation.of(context)
        let inStartField = sofar == .unsure && NewestRecording.sameField(
            startPid: pendingFocus.pid, nowPid: NSWorkspace.shared.frontmostApplication?.processIdentifier,
            startElement: pendingFocus.element, nowElement: ElectronAccessibility.focusedElement().0)
        let final = PrivateDictation.combine(sofar, PrivateDictation.now(), atRelease: atRelease,
                                             sawSecureInput: sawSecureInput, inStartField: inStartField)
        if final == .none, sofar != .none {
            PrivateDictation.apply(.none, to: &context)
            pendingContext = context
            safetyNet.dictationIsOrdinary()
        } else if final != sofar {
            latchPrivate(final)
        }
        if final != .none { Log.info(PrivateDictation.logLine) }
    }

    private func handleLevel(_ level: Float) {
        // Cheap enough for every level: a password box taking the keys
        // while talking makes the dictation private.
        if phase == .listening, let context = pendingContext, PrivateDictation.of(context) != .known, SecureInput.isOn {
            sawSecureInput = true
            latchPrivate()
        }
        overlay.setLevel(level)
        guard phase == .listening, prefs.autoStopEnabled else { return }
        if level > 0.12 {
            heardSpeech = true
            silentSince = nil
            return
        }
        // Only a pause after speech counts, not the quiet before you start.
        guard heardSpeech else { return }
        let since = silentSince ?? Date()
        silentSince = since
        if Date().timeIntervalSince(since) >= prefs.autoStopSeconds {
            hotkeys.recordingEnded()
            finishRecording()
        }
    }

    private func cancelRecording() {
        recorder.stop()
        Sounds.cancel(mic: recorder.lastTimings)
        endLiveDictation()
        phase = .idle
        pendingContext = nil
        overlay.show(.hidden)
    }

    /// The pill's Dictate: a hands-free dictation into whatever app is in
    /// front, finished with the hotkey or by going quiet.
    private func dictateFromPill() {
        guard phase == .idle, startRecording() else { return }
        hotkeys.recordingStartedElsewhere()
        overlay.show(.listening(handsFree: true))
    }

    /// The pill's Meeting button. It's a small target that's always there,
    /// so a stray click shouldn't start recording the room: with no call
    /// and nothing on the calendar, it asks first. A meeting already under
    /// way just comes back into view, and a start that can't go ahead (model
    /// still loading, no mic) says why without asking.
    private func meetingFromPill() {
        guard meetings.canStart, meetings.readyToRecord else { return meetings.requestStart() }
        // The look is already on its way: a second click adds nothing.
        guard !lookingForCall else { return }
        lookingForCall = true
        overlay.show(.working)
        MeetingDetector.shouldConfirmStartNow { [weak self] confirm in
            guard let self else { return }
            if self.lookingForCall, !self.overlay.isIdle { self.overlay.show(.hidden) }
            self.lookingForCall = false
            guard confirm, self.meetings.canStart else { return self.meetings.requestStart() }
            self.overlay.confirm(.init(heading: "No call detected", question: "Transcribe anyway?", action: "Transcribe")) { [weak self] in
                self?.meetings.requestStart()
            }
        }
    }

    /// The Meeting button was pressed, and the pill shows it's being seen to.
    private var lookingForCall = false

    /// The notes bar's mic button: start a dictation, or finish the running one.
    private func toggleNoteDictation() {
        if phase == .listening {
            hotkeys.recordingEnded()
            finishRecording()
        } else {
            _ = startRecording()
        }
    }

    private func swapToRaw() {
        guard let last = lastInsert, !last.raw.isEmpty,
              NSWorkspace.shared.frontmostApplication?.bundleIdentifier == last.appId else { return }
        let raw = last.raw
        TextInserter.replacePrevious(last.text.count, with: raw)
        lastInsert = (raw, last.appId, raw)
        InsertionMemory.forget()
        if prefs.learnFromCorrections { editWatcher.watch(raw, raw: true) }
    }

    private func learn(_ edit: EditWatcher.Edit) {
        guard prefs.learnFromCorrections else { return }
        engine.learnFromEdit(edit) { [weak self] learned in
            guard let self, !learned.isEmpty, self.overlay.isIdle else { return }
            let names = learned.map(\.corrected).joined(separator: ", ")
            self.overlay.showLearned("Learned \(names)") { [weak self] in self?.engine.forget(learned) }
        }
    }

    // MARK: - UI

    /// Menu bar icon and Dock presence follow the prefs; at least one stays on.
    /// The Dock icon also appears whenever a window is open, whatever the pref.
    private func applyPresentation(closing: NSWindow? = nil) {
        statusItem.isVisible = prefs.showInMenuBar || !prefs.showInDock
        let hasWindow = NSApp.windows.contains { $0 !== closing && $0.isVisible && !($0 is NSPanel) }
        let policy: NSApplication.ActivationPolicy = prefs.showInDock || hasWindow ? .regular : .accessory
        if NSApp.activationPolicy() != policy { NSApp.setActivationPolicy(policy) }
        updateStatusIcon()
        // objectWillChange fires before the new value lands; look next turn.
        DispatchQueue.main.async { [weak self] in self?.overlay.refreshIdle() }
    }

    @objc private func windowsChanged(_ note: Notification) {
        let closing = note.name == NSWindow.willCloseNotification ? note.object as? NSWindow : nil
        applyPresentation(closing: closing)
    }

    private func updateStatusIcon() {
        let (symbol, label): (String, String)
        if prefs.paused {
            (symbol, label) = ("mic.slash", "FnSpeak (paused)")
        } else {
            switch phase {
            case .idle: (symbol, label) = ("waveform", "FnSpeak")
            case .listening: (symbol, label) = ("mic.fill", "FnSpeak (listening)")
            case .processing: (symbol, label) = ("ellipsis.circle", "FnSpeak (working)")
            }
        }
        statusItem.button?.image = NSImage(systemSymbolName: symbol, accessibilityDescription: label)
        if meetings.isRecording { statusItem.button?.image = MeetingStatusBadge.badge(statusItem.button?.image) }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        // A meeting that's recording gets finished first, so a quit or
        // restart doesn't cut off its last stretch.
        let waiting = meetings.finishBeforeQuit { sender.reply(toApplicationShouldTerminate: true) }
        return waiting ? .terminateLater : .terminateNow
    }

    func applicationWillTerminate(_ notification: Notification) {
        FnKeySetting.release()
        PhoneLink.shared.shutdown()
        // A FnSpeak paste can't be left on the clipboard, and audio from a
        // password field can't go to the safety net.
        TextInserter.restoreClipboardNow()
        if recorder.isRecording { settlePrivacy(atRelease: false) }
        safetyNet.quitting(with: recorder.stop())
        engine.shutdown()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { showSettings(tab: .home) }
        return true
    }

    private func setUpStatusItem() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        statusItem.button?.image = NSImage(systemSymbolName: "waveform", accessibilityDescription: "FnSpeak")
        let menu = NSMenu()
        menu.delegate = self
        statusItem.menu = menu
    }

    @objc private func openSettings() {
        showSettings(tab: .general)
    }

    @objc private func openHome() {
        showSettings(tab: .home)
    }

    @objc private func openHistory() {
        showSettings(tab: .history)
    }

    @objc func showMeetings(_ sender: Any?) {
        guard meetings.gate.showsMeetingsPage else { return }
        meetings.showList()
    }

    @objc private func openAccount() {
        showSettings(tab: .account)
    }

    @objc private func openAbout() {
        showSettings(tab: .about)
    }

    /// Show a page: settings pages open the settings window, the rest the
    /// main one. With no page, the main window as it was left.
    private func showSettings(tab: SettingsTab? = nil) {
        if let tab, SettingsTab.settings.contains(tab) {
            // The router opens the settings window through `openSettingsWindow`.
            SettingsRouter.shared.tab = tab
            return
        }
        if mainWindow == nil {
            let actions = MainWindowActions(
                newNote: { [weak self] in self?.notes.newNote() },
                startMeeting: { [weak self] in self?.meetings.requestStart() },
                meetings: meetings,
                togglePause: { [weak self] in self?.togglePause() }
            )
            mainWindow = MainWindowController(engine: engine, indexer: indexer, actions: actions)
        }
        mainWindow?.show(tab: tab)
        if let window = mainWindow?.window {
            settingsDocking.setMain(window)
            settingsDocking.mainShown()
        }
    }

    private func showSettingsWindow() {
        if settingsWindow == nil {
            settingsWindow = SettingsWindowController(engine: engine, indexer: indexer)
        }
        if let window = settingsWindow?.window { settingsDocking.setSettings(window) }
        if let window = mainWindow?.window { settingsDocking.setMain(window) }
        settingsDocking.settingsWillShow()
        settingsWindow?.show()
        settingsDocking.settingsShown()
    }

    // MARK: - Meetings on the calendar

    /// What the pill offers: recording a call that was just noticed, or the
    /// meeting that's on or starts in the next ten minutes.
    /// What's left of today's calendar, for the pill's meeting button.
    private func updateAgenda() {
        guard meetings.gate.showsMeetingButton else {
            return overlay.setAgenda([], calendarConnected: UpcomingMeetings.shared.hasCalendarAccess) {}
        }
        let now = Date()
        let busy = !meetings.canStart
        let items = UpcomingMeetings.shared.today.map { meeting in
            Overlay.AgendaItem(id: meeting.id, title: meeting.title, when: meeting.when(at: now), hasLink: meeting.joinURL != nil,
                               icon: meeting.serviceIcon, link: meeting.joinURL, service: meeting.service,
                               recording: busy, inCall: UpcomingMeetings.shared.inCall.contains(meeting.id)) { [weak self] click in
                self?.agendaClicked(click, meeting: meeting)
            }
        }
        // The next meeting after today, under a line: its call can be joined, and the row opens the Meetings page.
        // Just past midnight it's today's, and waits for the next read to join that list.
        let later = UpcomingMeetings.laterRow(UpcomingMeetings.shared.later, now: now).map { row in
            Overlay.AgendaItem(id: row.meeting.id, title: row.meeting.title, when: row.meeting.time(), hasLink: row.meeting.joinURL != nil,
                               icon: row.meeting.serviceIcon, link: row.meeting.joinURL, day: row.day,
                               service: row.meeting.service, recording: busy) { [weak self] click in
                self?.agendaClicked(click, meeting: row.meeting)
            }
        }
        overlay.setAgenda(items, later: later, calendarConnected: UpcomingMeetings.shared.hasCalendarAccess) {
            UpcomingMeetings.shared.connectCalendar()
        }
    }

    /// A row in the pill's agenda, or one of its Join and Transcribe buttons.
    private func agendaClicked(_ click: MeetingRowActions.Click, meeting: UpcomingMeeting) {
        switch click {
        case .join:
            if let url = meeting.joinURL { NSWorkspace.shared.open(url) }
        case .joinAndTranscribe, .transcribe:
            guard meetings.canStart else { return }
            guard startMeeting(title: meeting.title, joining: meeting) else { return }
            dismissedPrompts.dismiss(.of(meeting), at: Date())
            updateMeetingPrompt()
        case .showUpcoming:
            showSettings(tab: .meetingsPage)
        }
    }

    /// Update the prompt, and again if a look at what's open finds the user
    /// already in a meeting's call (or out of it).
    private func lookForOpenCall() {
        updateMeetingPrompt()
        UpcomingMeetings.shared.updateInCall(looking: meetings.phase == .idle && meetings.offersRecording)
    }

    private func updateMeetingPrompt() {
        // "in 9 min" counts down here too.
        updateAgenda()
        let now = Date()
        // A closed call stays closed while it's still detected, a recording of it included
        // (see MeetingPromptDismissals).
        if let call = detectedCall, call.end > now { dismissedPrompts.seen(.of(call), at: now) }
        // Recording isn't offered on a Mac that can't transcribe it.
        guard meetings.phase == .idle, meetings.offersRecording else { return overlay.setMeetingPrompt(nil) }
        if let call = detectedCall, call.end > now, dismissedPrompts.shouldShow(.of(call), at: now) {
            // The icon of what the call is in: the service a call off the calendar is
            // named after, or the call link on the calendar event (never its title).
            let icon = JoinLink.serviceNamedInCall(id: call.id, title: call.title).flatMap(JoinLink.icon(forService:))
                ?? UpcomingMeetings.shared.meetings.first { $0.id.hasPrefix(call.id + "@") }?.serviceIcon
            let prompt = Overlay.MeetingPrompt(id: call.id, title: call.title, when: "", action: "Record", detected: true, icon: icon)
            return overlay.setMeetingPrompt(prompt, action: { [weak self] in
                guard self?.startMeeting(title: call.title, joining: nil) == true else { return }
                self?.dismissedPrompts.dismiss(.of(call), at: Date())
                self?.updateMeetingPrompt()
            }, dismiss: { [weak self] in
                self?.dismissedPrompts.dismiss(.of(call), at: Date())
                self?.updateMeetingPrompt()
            })
        }
        guard let next = UpcomingMeetings.shared.next, dismissedPrompts.shouldShow(.of(next), at: now),
              next.isNow() || next.start.timeIntervalSinceNow <= 10 * 60 else { return overlay.setMeetingPrompt(nil) }
        let joins = next.joinURL != nil && !UpcomingMeetings.shared.inCall.contains(next.id)
        let prompt = Overlay.MeetingPrompt(id: next.id, title: next.title, when: next.when(),
                                           action: joins ? "Join and Record" : "Record", detected: false,
                                           icon: next.serviceIcon, service: next.service)
        overlay.setMeetingPrompt(prompt, action: { [weak self] in
            guard self?.startMeeting(title: next.title, joining: next) == true else { return }
            self?.dismissedPrompts.dismiss(.of(next), at: Date())
            self?.updateMeetingPrompt()
        }, dismiss: { [weak self] in
            self?.dismissedPrompts.dismiss(.of(next), at: Date())
            self?.updateMeetingPrompt()
        })
    }

    @objc private func joinMeeting(_ sender: NSMenuItem) {
        guard let meeting = sender.representedObject as? MeetingBox, let url = meeting.value.joinURL else { return }
        NSWorkspace.shared.open(url)
    }

    @objc private func joinAndRecordMeeting(_ sender: NSMenuItem) {
        guard let meeting = sender.representedObject as? MeetingBox else { return }
        startMeeting(title: meeting.value.title, joining: meeting.value)
    }

    /// The meeting that's on or about to start, at the top of the menu.
    private func addUpcomingMeeting(to menu: NSMenu) {
        let shown = meetings.gate.upcomingInMenu
        guard shown != .hidden, let meeting = UpcomingMeetings.shared.next else { return }
        let box = MeetingBox(meeting)
        let title = meeting.title.count > 40 ? String(meeting.title.prefix(39)) + "…" : meeting.title
        let header = NSMenuItem(title: "\(title) · \(meeting.when())", action: nil, keyEquivalent: "")
        header.image = NSImage(systemSymbolName: "calendar", accessibilityDescription: nil)
        menu.addItem(header)
        // Without the speech model only joining is offered.
        let records = shown == .joinAndRecord
        if meeting.joinURL != nil {
            let service = meeting.service.map { " on \($0)" } ?? ""
            let icon = meeting.serviceIcon.map { image -> NSImage in
                let small = image.copy() as! NSImage
                small.size = NSSize(width: 16, height: 16)
                return small
            }
            let inCall = UpcomingMeetings.shared.inCall.contains(meeting.id)
            let both = NSMenuItem(title: inCall ? "Record This Meeting" : "Join\(service) and Record", action: #selector(joinAndRecordMeeting(_:)), keyEquivalent: "")
            both.image = icon
            both.target = self
            both.representedObject = box
            both.indentationLevel = 1
            both.isEnabled = !meetings.isRecording
            if records { menu.addItem(both) }
            let join = NSMenuItem(title: "Join\(service)", action: #selector(joinMeeting(_:)), keyEquivalent: "")
            join.image = icon
            join.target = self
            join.representedObject = box
            join.indentationLevel = 1
            menu.addItem(join)
        } else if !meetings.isRecording, records {
            let record = NSMenuItem(title: "Record This Meeting", action: #selector(joinAndRecordMeeting(_:)), keyEquivalent: "")
            record.target = self
            record.representedObject = box
            record.indentationLevel = 1
            menu.addItem(record)
        }
        menu.addItem(.separator())
    }

    #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
    /// Developer build on a stand-in run: what a test script may do through
    /// `TestDriver`, the same calls the hotkey, menu and pill make.
    private func startTestDriver() {
        guard TestDriver.folder() != nil else { return }
        TestDriver.actions = [
            "page": { [weak self] args in
                guard let tab = args.first.flatMap(SettingsTab.init(rawValue:)) else { return "pages: \(SettingsTab.allCases.map(\.rawValue))" }
                self?.showSettings(tab: tab)
                return nil
            },
            "settings": { [weak self] _ in self?.showSettings(tab: .general); return nil },
            "notesbar": { [weak self] _ in self?.notes.bar.toggle(); return nil },
            "newnote": { [weak self] _ in self?.notes.newNote(); return nil },
            "meetings": { [weak self] _ in self?.showMeetings(nil); return nil },
            "meeting-start": { [weak self] _ in self?.meetings.requestStart(title: "Test meeting"); return nil },
            "meeting-begin": { [weak self] _ in self?.meetings.beginRecording(); return nil },
            "meeting-stop": { [weak self] _ in self?.meetings.stop(); return nil },
            "dictate-start": { [weak self] _ in
                guard let self else { return nil }
                return self.hotkeys.onStart?() == true ? "recording" : "refused: \(self.startRefusal)"
            },
            "dictate-finish": { [weak self] _ in self?.hotkeys.onFinish?(nil); return nil },
            "tryagain-card": { [weak self] args in
                self?.safetyNet.ask(args.first ?? "That one didn't come through.", {})
                return nil
            },
        ]
        TestDriver.report = [
            "phase": { [weak self] in self.map { "\($0.phase)" } ?? "-" },
            "pill": { [weak self] in self?.overlay.testSummary ?? "-" },
            "onboarded": { "\(Preferences.shared.onboarded)" },
            "meeting": { [weak self] in self.map { "\($0.meetings.phase)" } ?? "-" },
            "front": { NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "-" },
        ]
        TestDriver.start()
    }
    #endif

    private func showOnboarding() {
        let view = OnboardingView(
            engine: engine,
            hardware: detectHardware(),
            prepare: { [weak self] in self?.prepareForTryIt(mode: $0) },
            onDone: { [weak self] in
                self?.onboardingWindow?.close()
                self?.begin()
                self?.scheduleIndexing()
                self?.showSettings(tab: .home)
            }
        )
        let window = NSWindow(contentViewController: NSHostingController(rootView: view))
        window.title = "FnSpeak"
        window.styleMask = [.titled, .closable]
        window.backgroundColor = Theme.pageNSColor
        window.isReleasedWhenClosed = false
        onboardingWindow = window
        NSApp.activate(ignoringOtherApps: true)
        window.center()
        window.makeKeyAndOrderFront(nil)
    }

    /// The try-it step needs a running engine and hotkey before onboarding is done.
    private func prepareForTryIt(mode: String) {
        let changed = prefs.mode != mode || prefs.usesCloud != (mode == "cloud")
        prefs.applySetupChoice(mode)
        if started {
            if changed { engine.reconfigureCleanup() }
        } else {
            begin()
        }
    }

    @objc private func setRunsOn(_ sender: NSMenuItem) {
        guard let place = sender.representedObject as? String, place != prefs.runsOn else { return }
        prefs.runsOn = place
        engine.reconfigureCleanup()
    }

    @objc private func downloadOfflineModels() {
        ModelInstallWindow.show(OfflineModels.forThisSetup(usesCloud: prefs.usesCloud, mode: prefs.mode,
                                                           stored: prefs.speechEngine, isPresent: \.isPresent))
    }

    @objc private func togglePause() {
        prefs.paused.toggle()
    }

    @objc private func copyRecent(_ sender: NSMenuItem) {
        guard let text = sender.representedObject as? String else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    @objc private func clearRecents() {
        RecentDictations.shared.clear()
    }

    @objc private func quit() {
        NSApp.terminate(nil)
    }

    /// The Dock icon's menu is the same as the menu bar's.
    func applicationDockMenu(_ sender: NSApplication) -> NSMenu? {
        let menu = NSMenu()
        menu.delegate = self
        return menu
    }
}

extension AppDelegate: NSMenuDelegate {
    /// Rebuilt on open so it always reflects the current state.
    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
        capture.addMenuItems(to: menu)
        #endif
        let key = prefs.hotkey.displayName
        let status: String
        switch engine.status {
        case .loading: status = "Loading speech model…"
        case .ready:
            // Only asked without a model: it reads the Keychain.
            let blocked = engine.lacksLocalSpeech ? engine.blockedReason : nil
            status = OfflineModels.menuStatus(blocked: blocked, toggle: prefs.triggerStyle == "toggle", key: key)
        case .failed(let message): status = "Problem: \(message)"
        }
        let open = NSMenuItem(title: "Open FnSpeak", action: #selector(openHome), keyEquivalent: "")
        open.target = self
        menu.addItem(open)
        menu.addItem(.separator())
        addUpcomingMeeting(to: menu)
        if let missing = Permission.missing.first {
            let fix = NSMenuItem(title: "FnSpeak needs \(missing == .microphone ? "the microphone" : "Accessibility")…", action: #selector(openHome), keyEquivalent: "")
            fix.target = self
            fix.image = NSImage(systemSymbolName: "exclamationmark.triangle", accessibilityDescription: nil)
            menu.addItem(fix)
        }
        menu.addItem(withTitle: prefs.paused ? "Paused" : status, action: nil, keyEquivalent: "")
        if engine.cleanupProblem != nil {
            let fix = NSMenuItem(title: "\(CleanupProblem.title). Fix…", action: #selector(openHome), keyEquivalent: "")
            fix.target = self
            fix.image = NSImage(systemSymbolName: "exclamationmark.triangle", accessibilityDescription: nil)
            menu.addItem(fix)
        }
        if let warning = engine.cloudWarning {
            let fix = NSMenuItem(title: warning, action: #selector(openAccount), keyEquivalent: "")
            fix.target = self
            menu.addItem(fix)
        }
        if engine.isReady, !engine.hasLocalSpeech {
            let offline = NSMenuItem(title: "Download offline models…", action: #selector(downloadOfflineModels), keyEquivalent: "")
            offline.target = self
            menu.addItem(offline)
        }
        if let last = engine.lastDictation {
            let item = NSMenuItem(title: "Last: \(last.totalMs) ms (\(last.cleanerLabel))", action: nil, keyEquivalent: "")
            menu.addItem(item)
        }
        menu.addItem(.separator())

        let places: [(String, String)] = [("mac", "Run on this Mac"), ("cloud", "Run on FnSpeak Cloud")]
        for (value, title) in places {
            let item = NSMenuItem(title: title, action: #selector(setRunsOn(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = value
            item.state = prefs.runsOn == value ? .on : .off
            menu.addItem(item)
        }
        menu.addItem(.separator())

        let pause = NSMenuItem(title: "Pause dictation", action: #selector(togglePause), keyEquivalent: "")
        pause.target = self
        pause.state = prefs.paused ? .on : .off
        menu.addItem(pause)

        safetyNet.addMenuItems(to: menu)
        let again = NSMenuItem(title: "Paste last dictation again", action: #selector(pasteLastDictation), keyEquivalent: "")
        again.target = self
        menu.addItem(again)

        let recents = NSMenuItem(title: "Recent dictations", action: nil, keyEquivalent: "")
        let submenu = NSMenu()
        let items = RecentDictations.shared.items
        if items.isEmpty {
            submenu.addItem(withTitle: "Nothing yet", action: nil, keyEquivalent: "")
        } else {
            for entry in items {
                let oneLine = entry.text.replacingOccurrences(of: "\n", with: " ")
                let title = oneLine.count > 48 ? String(oneLine.prefix(47)) + "…" : oneLine
                let item = NSMenuItem(title: title, action: #selector(copyRecent(_:)), keyEquivalent: "")
                item.target = self
                item.representedObject = entry.text
                item.toolTip = "Click to copy"
                submenu.addItem(item)
            }
            submenu.addItem(.separator())
            let all = NSMenuItem(title: "Show History…", action: #selector(openHistory), keyEquivalent: "")
            all.target = self
            submenu.addItem(all)
            let clear = NSMenuItem(title: "Clear This List", action: #selector(clearRecents), keyEquivalent: "")
            clear.target = self
            submenu.addItem(clear)
        }
        recents.submenu = submenu
        menu.addItem(recents)
        menu.addItem(.separator())
        notes.addMenuItems(to: menu)
        meetings.addMenuItems(to: menu)
        menu.addItem(.separator())

        let account = NSMenuItem(title: "Account…", action: #selector(openAccount), keyEquivalent: "")
        account.target = self
        menu.addItem(account)
        #if FNSPEAK_TESTER
        let report = NSMenuItem(title: "Report a Problem…", action: #selector(reportProblem), keyEquivalent: "")
        report.target = self
        report.image = NSImage(systemSymbolName: "ladybug", accessibilityDescription: nil)
        menu.addItem(report)
        #endif
        let settings = NSMenuItem(title: "Settings…", action: #selector(openSettings), keyEquivalent: ",")
        settings.target = self
        menu.addItem(settings)
        let quit = NSMenuItem(title: "Quit FnSpeak", action: #selector(quit), keyEquivalent: "q")
        quit.target = self
        menu.addItem(quit)
    }

    #if FNSPEAK_TESTER
    @objc private func reportProblem() {
        ProblemReportWindow.show()
    }
    #endif
}

extension AppDelegate: NSMenuItemValidation {
    /// The app menu's Meetings… does nothing while meetings are off (it's
    /// hidden then too, by `meetingsSwitched`).
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        guard item.action == #selector(showMeetings(_:)) else { return true }
        return meetings.gate.showsMeetingsPage
    }
}

/// A meeting carried by a menu item, which can only hold objects.
private final class MeetingBox: NSObject {
    let value: UpcomingMeeting
    init(_ value: UpcomingMeeting) { self.value = value }
}
