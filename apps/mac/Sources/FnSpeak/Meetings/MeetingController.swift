// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import AppKit
import Combine
import UniformTypeIdentifiers

/// Runs meetings: starts and stops recording, collects live segments for the
/// window, and wraps the core's meeting calls so none of them block the main
/// thread. Everything published here changes on the main queue.
final class MeetingController: NSObject, ObservableObject {
    enum Phase: Equatable {
        case idle
        /// Showing the title and participants before recording.
        case setup
        case starting
        case recording
        /// Stopped; transcribing what's left and writing the summary.
        case processing
    }

    struct Draft: Equatable {
        var title = ""
        var participants: [String] = []
        var calendarEventId: String?
    }

    @Published private(set) var phase = Phase.idle
    @Published var draft = Draft()
    /// The meeting being recorded or processed.
    @Published private(set) var current: Meeting?
    /// Live transcript, sorted by start time.
    @Published private(set) var segments: [Segment] = []
    @Published private(set) var startedAt: Date?
    /// Not published: nothing draws them, and publishing them redrew the
    /// dock and its whole transcript up to 40 times a second.
    private(set) var micLevel: Float = 0
    private(set) var systemLevel: Float = 0
    /// Why the other side isn't being recorded, when it isn't.
    @Published private(set) var systemAudioNote: String?
    /// The meeting the dock shows once recording is over.
    @Published private(set) var finished: Meeting?
    /// A meeting the Meetings page should select when it next appears.
    @Published var focusMeetingId: Int64?
    @Published var error: String?
    /// The meeting's pad: what the user types while it runs. It belongs to
    /// the meeting, is saved as it's typed, and goes into the summary.
    @Published var pad = "" {
        didSet { if pad != oldValue { padChanged() } }
    }
    /// The meeting the pad belongs to, and a save waiting for typing to pause.
    private var padMeetingId: Int64?
    private var padSave: DispatchWorkItem?
    /// Bumped whenever stored meetings change, so lists reload.
    @Published private(set) var revision = 0

    /// Called when recording starts or stops (for the menu bar icon).
    var onRecordingChange: (() -> Void)?
    /// A call was noticed and nothing is recording: the calendar event it's
    /// during, or one made up for a call that isn't on the calendar. Nil
    /// when a call like that ends.
    var onCallDetected: ((MeetingCalendar.Event?) -> Void)?
    /// FnSpeak itself has the microphone open for a dictation.
    var isDictating: (() -> Bool)?

    var isRecording: Bool { phase == .recording }
    /// Nothing under way, so a new meeting can start: not recording, setting
    /// up, or still writing the last one's summary.
    var canStart: Bool { phase == .idle }
    /// The speech model is loaded and the microphone allowed, so a start
    /// goes ahead rather than stopping to say what's missing.
    var readyToRecord: Bool {
        Self.ready(loaded: core != nil, micAllowed: AVCaptureAuthorization.microphone == .authorized, hasLocalSpeech: engine.hasLocalSpeech)
    }
    /// Whether meetings are on (the opt-in) and what that allows right now.
    var gate: MeetingsGate {
        MeetingsGate(enabled: prefs.meetingsEnabled, hasLocalSpeech: engine.hasLocalSpeech, autoDetect: prefs.meetingAutoDetect)
    }
    /// Meetings are only transcribed on this Mac, so recording isn't offered
    /// (prompts, call notifications, Record buttons) without its speech
    /// model, nor at all with meetings switched off.
    var offersRecording: Bool { gate.offersRecording }

    static func ready(loaded: Bool, micAllowed: Bool, hasLocalSpeech: Bool) -> Bool {
        loaded && micAllowed && hasLocalSpeech
    }

    private let engine: EngineController
    private let overlay: Overlay
    private let prefs = Preferences.shared
    private let audio = MeetingAudio()
    private let sink = SegmentSink()
    /// Meeting lifecycle calls, in order. Reads go to a global queue.
    private let queue = DispatchQueue(label: "com.fnspeak.meetings", qos: .userInitiated)
    /// The engine the current meeting was started on.
    private var recordingCore: FnSpeakEngine?
    private var subscriptions: Set<AnyCancellable> = []
    private var began = false

    /// The title the app made up for the draft (no event, no title given),
    /// so a typed one can be told from it.
    private var madeUpTitle: String?
    /// The meeting being recorded still has the title the app made up, and
    /// this is it: a calendar event found later may replace it.
    private var placeholderTitle: String?
    /// What the look for a calendar event found when the meeting started,
    /// logged once it has an id.
    private var startLookup: MeetingCalendar.Outcome?
    /// While a meeting records without its calendar event: look again
    /// about once a minute and whenever the calendar changes.
    private var inviteTimer: Timer?
    private var inviteObserver: NSObjectProtocol?
    private var lookingForInvite = false
    /// When the calendar event the meeting belongs to ends, if it has one:
    /// supporting evidence for the automatic end, never a reason on its own.
    private var meetingCalendarEnd: Date?
    /// Watches the recording meeting for its end (see `MeetingEndWatcher`).
    private var endWatcher: MeetingEndWatcher?

    /// Where a meeting is shown: docked to the side of the screen.
    private lazy var dock = MeetingDock(controller: self)
    /// Set by the app: put the main window away while the meeting is docked.
    var hideApp: (() -> Void)?
    private lazy var listWindow = MeetingsListWindowController(controller: self)
    /// Set by the app: show the Meetings page in the main window.
    var showLibrary: (() -> Void)?
    private lazy var detector = MeetingDetector(controller: self)

    init(engine: EngineController, overlay: Overlay) {
        self.engine = engine
        self.overlay = overlay
        super.init()
        sink.controller = self
        audio.onLevel = { [weak self] source, level in
            self?.endWatcher?.noteLevel(source, level)
            switch source {
            case .mic: self?.micLevel = level
            case .system: self?.systemLevel = level
            }
        }
        NotificationCenter.default.publisher(for: MeetingAudio.systemAudioStopped)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self, self.isRecording else { return }
                self.systemAudioNote = "System audio stopped; only your microphone is being recorded now."
            }
            .store(in: &subscriptions)
        NotificationCenter.default.publisher(for: MeetingAudio.systemAudioSilent)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self, self.isRecording, self.systemAudioNote == nil else { return }
                self.systemAudioNote = Self.silentSystemAudioNote
            }
            .store(in: &subscriptions)
        NotificationCenter.default.publisher(for: MeetingAudio.systemAudioHeard)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self, self.systemAudioNote == Self.silentSystemAudioNote else { return }
                self.systemAudioNote = nil
            }
            .store(in: &subscriptions)
    }

    /// Shown when the system audio tap has heard only silence for a while,
    /// which is what a denied System Audio Recording permission looks like.
    private static let silentSystemAudioNote =
        "No sound from the Mac yet. If the other side is talking, allow FnSpeak under System Audio Recording in System Settings."

    /// Starts the call detector and clears out old transcripts once the engine is up.
    func begin() {
        guard !began else { return }
        began = true
        engine.$status
            .filter { $0 == .ready }
            .first()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                self?.migrateActionItemsDone()
                self?.purgeOld()
            }
            .store(in: &subscriptions)
        // The detector asks for notification permission, so it only runs
        // once meetings are on.
        if prefs.meetingsEnabled { detector.start() }
    }

    /// Meetings were switched on or off: start or stop noticing calls. A
    /// meeting already recording carries on until it's stopped.
    func meetingsSwitched(on: Bool) {
        guard began else { return }
        if on { detector.start() } else { detector.stop() }
    }

    private var core: FnSpeakEngine? { engine.isReady ? engine.core : nil }

    // MARK: - Starting

    /// Start a meeting, or show the one in progress. Prefills the title and
    /// participants from the calendar event happening now.
    /// With a title (from a link or Shortcut) recording starts straight
    /// away, without asking.
    func requestStart(title: String? = nil) {
        guard phase == .idle else { return dock.show() }
        // Only a direct ask gets here with meetings off (a Shortcut, a link):
        // say where to turn them on, and start or download nothing.
        guard gate.start != .off else {
            Log.info("Meeting start ignored: meetings are switched off")
            return overlay.show(.message("Meetings are off. Turn them on in Settings → Meetings."))
        }
        guard core != nil else {
            if case .failed(let message) = engine.status { return overlay.show(.error(Overlay.reason(message))) }
            return overlay.show(.message("Still loading the speech model"))
        }
        // Meetings are transcribed on this Mac, never by FnSpeak Cloud.
        guard engine.hasLocalSpeech else {
            let code = OfflineModels.meetingCode
            return overlay.showOffline(OfflineModels.message(for: code)) {
                ModelInstallWindow.show(OfflineModels.toInstall(after: code, isPresent: \.isPresent))
            }
        }
        switch AVCaptureAuthorization.microphone {
        case .notDetermined:
            return AudioRecorder.requestPermission { [weak self] granted in
                if granted { self?.requestStart(title: title) } else { self?.overlay.show(.error("Microphone access is off")) }
            }
        case .denied:
            return overlay.show(.error("Microphone access is off"))
        case .authorized:
            break
        }
        MeetingCalendar.requestAccessIfNeeded { [weak self] in
            guard let self, self.phase == .idle else { return }
            self.findInvite { [weak self] found in
                guard let self, self.phase == .idle else { return }
                self.prepareDraft(found, title: title)
            }
        }
    }

    /// The draft from the calendar event found, then recording or setup.
    private func prepareDraft(_ found: (event: MeetingCalendar.Event?, outcome: MeetingCalendar.Outcome), title: String?) {
        draft = Self.draft(from: found.event)
        meetingCalendarEnd = found.event?.end
        madeUpTitle = found.event == nil ? draft.title : nil
        startLookup = found.outcome
        if let title {
            draft.title = title
            madeUpTitle = nil
        }
        if prefs.meetingAskTitle && title == nil {
            finished = nil
            error = nil
            phase = .setup
            hideApp?()
            dock.show()
        } else {
            beginRecording()
        }
    }

    func cancelSetup() {
        guard phase == .setup else { return }
        phase = .idle
    }

    /// Start recording with the current draft.
    func beginRecording() {
        guard phase == .idle || phase == .setup, let core else { return }
        phase = .starting
        segments = []
        error = nil
        systemAudioNote = nil
        finished = nil
        padMeetingId = nil
        pad = ""
        var draft = self.draft
        draft.title = draft.title.trimmingCharacters(in: .whitespacesAndNewlines)
        if draft.title.isEmpty {
            draft.title = Self.defaultTitle()
            placeholderTitle = draft.title
        } else {
            placeholderTitle = Self.placeholderTitle(typed: draft.title, madeUp: madeUpTitle)
        }
        self.draft = draft

        core.setMeetingListener(listener: sink)
        queue.async {
            let result = Result {
                try core.startMeeting(title: draft.title, calendarEventId: draft.calendarEventId, participants: draft.participants)
            }
            DispatchQueue.main.async { self.didStart(result, core: core) }
        }
    }

    private func didStart(_ result: Result<Meeting, Error>, core: FnSpeakEngine) {
        let meeting: Meeting
        switch result {
        case .success(let m): meeting = m
        case .failure(let error):
            core.setMeetingListener(listener: nil)
            phase = .idle
            self.error = Self.message(for: error)
            Log.error("Meeting failed to start: \(error.localizedDescription)")
            return dock.show()
        }

        // Weak: `audio` outlives the meeting, and `recordingCore` holds the core while it records.
        audio.onSamples = { [weak core] source, samples in core?.feedMeetingAudio(source: source, samples: samples) }
        do {
            try audio.startMic()
        } catch {
            Log.error("Meeting: microphone failed to start (\(error.localizedDescription))")
            self.error = "Couldn't start the microphone: \(error.localizedDescription)"
            phase = .idle
            queue.async {
                _ = try? core.finishMeeting()
                _ = try? core.deleteMeeting(id: meeting.id)
                core.setMeetingListener(listener: nil)
            }
            return dock.show()
        }

        recordingCore = core
        current = meeting
        padMeetingId = meeting.id
        startedAt = Date()
        phase = .recording
        Log.info("Meeting \(meeting.id) started")
        if let lookup = startLookup { Log.info("Meeting \(meeting.id): \(MeetingCalendar.describe(lookup))") }
        startLookup = nil
        if meeting.calendarEventId == nil { watchForInvite(meeting.id) }
        // The pill shows it's recording; clicking it folds the dock in and out.
        overlay.showMeeting(since: startedAt!) { [weak self] in self?.dock.toggle() }
        startWatchingForEnd(since: startedAt!)
        onRecordingChange?()
        hideApp?()
        dock.show(tab: .transcript)

        if prefs.meetingSystemAudio {
            Task { [audio] in
                do {
                    try await audio.startSystemAudio()
                } catch {
                    Log.info("Meeting: \(error.localizedDescription)")
                    await MainActor.run { self.systemAudioNote = error.localizedDescription }
                }
            }
        } else {
            systemAudioNote = "System audio is off in Settings, so only your microphone is recorded."
        }
    }

    // MARK: - Stopping

    /// Stop recording, then transcribe the rest and summarize.
    func stop() {
        guard phase == .recording, let core = recordingCore else { return }
        stopWatchingForEnd()
        stopWatchingForInvite()
        audio.stop()
        micLevel = 0
        systemLevel = 0
        phase = .processing
        overlay.endMeeting()
        onRecordingChange?()
        // Stopped from anywhere, the summary turns up in the dock.
        dock.show(tab: .summary)
        let id = current?.id
        // The pad has to be on the meeting before the summary is written.
        padSave?.cancel()
        let pad = self.pad
        queue.async {
            if let id { try? core.setMeetingNotes(id: id, notes: pad) }
            let result = Result { try core.finishMeeting() }
            // On failure the transcript is still saved; show what there is.
            let fallback = (try? result.get()) == nil ? id.flatMap { try? core.meeting(id: $0) } : nil
            DispatchQueue.main.async {
                core.setMeetingListener(listener: nil)
                self.recordingCore = nil
                switch result {
                case .success(let meeting):
                    self.finished = meeting
                    // Speakers were sorted out and named at the end: show that.
                    if !meeting.segments.isEmpty { self.segments = meeting.segments }
                    Log.info("Meeting \(meeting.id) summarized")
                    Integrations.meetingFinished(meeting, core: core)
                case .failure(let error):
                    self.error = Self.message(for: error)
                    self.finished = fallback ?? nil
                    Log.error("Meeting finish failed: \(error.localizedDescription)")
                    if let fallback = fallback ?? nil { Integrations.meetingFinished(fallback, core: core) }
                }
                self.current = nil
                self.startedAt = nil
                self.phase = .idle
                self.revision += 1
            }
        }
    }

    // MARK: - The meeting ending by itself

    /// Start looking for the meeting's end. The signals and what they add up
    /// to are in `MeetingEndMonitor`; this connects them to the audio, the
    /// call check, the calendar and the pill.
    private func startWatchingForEnd(since start: Date) {
        endWatcher?.stop()
        var hooks = MeetingEndWatcher.Hooks(
            now: { Date() },
            probeCall: { done in
                // App windows are read on the main thread's list but their titles can block: off it.
                let apps = NSWorkspace.shared.runningApplications.compactMap(MeetingDetector.app)
                DispatchQueue.global(qos: .utility).async {
                    let up = MeetingDetector.callStillUpOrUnknown(apps: apps, audioUsers: MeetingAudio.bundleIdsUsingAudio())
                    DispatchQueue.main.async { done(up) }
                }
            },
            isEnabled: { [weak self] in self?.prefs.meetingAutoEnd ?? false },
            isDictating: { [weak self] in self?.isDictating?() ?? false },
            farCaptured: { [weak self] in self?.audio.farSideCanBeHeard ?? false },
            calendarEnd: { [weak self] in self?.meetingCalendarEnd },
            showAsk: { [weak self] in
                guard let self else { return false }
                return self.overlay.showMeetingEndAsk(.init(heading: "Quiet for a while. Ends in a minute."),
                                               keepGoing: { [weak self] in self?.endWatcher?.answer(.keepGoing) },
                                               end: { [weak self] in self?.endWatcher?.answer(.end) })
            },
            hideAsk: { [weak self] in self?.overlay.clearMeetingEndAsk() },
            finish: { [weak self] report in self?.endAutomatically(report) })
        hooks.askVisible = { [weak self] in self?.overlay.meetingEndAskVisible ?? false }
        let watcher = MeetingEndWatcher(start: start, hooks: hooks)
        endWatcher = watcher
        watcher.start()
    }

    private func stopWatchingForEnd() {
        endWatcher?.stop()
        endWatcher = nil
    }

    /// The meeting is over by the watcher's reckoning, or the user answered
    /// End. Stops it the way the Stop button does, so the summary and
    /// exports run as they always do.
    private func endAutomatically(_ report: MeetingEndMonitor.Report) {
        guard phase == .recording else { return }
        Log.info("Meeting \(current?.id ?? 0): \(report.logLine)")
        stop()
        switch report.why {
        case .callEnded: overlay.show(.message("The call ended, so the meeting was stopped."))
        case .askTimedOut: overlay.show(.message("No answer, so the meeting was stopped."))
        case .answeredEnd: break
        }
    }

    /// The app is quitting: stop a meeting that's recording and call `done`
    /// once it's transcribed and summarized, or after `timeout`, whichever
    /// comes first. Without this a quit drops the audio still queued and
    /// leaves the meeting unfinished. Returns false when there's nothing to
    /// wait for, and `done` isn't called.
    func finishBeforeQuit(timeout: TimeInterval = 20, done: @escaping () -> Void) -> Bool {
        guard phase == .recording || phase == .processing else { return false }
        if phase == .recording {
            Log.info("Meeting \(current?.id ?? 0): finishing before the app quits")
            stop()
        }
        var called = false
        var watch: AnyCancellable?
        let finish = {
            guard !called else { return }
            called = true
            watch?.cancel()
            done()
        }
        watch = $phase.dropFirst().filter { $0 == .idle }.receive(on: DispatchQueue.main).sink { _ in finish() }
        DispatchQueue.main.asyncAfter(deadline: .now() + timeout) {
            if !called { Log.info("Meeting: still finishing after \(Int(timeout)) s, quitting anyway") }
            finish()
        }
        return true
    }

    /// Meetings changed outside this controller (a sync pulled some); reload lists.
    func reloadAfterSync() { revision += 1 }

    @objc func toggleMeeting() {
        isRecording ? stop() : requestStart()
    }

    fileprivate func receive(_ segment: Segment) {
        guard segment.meetingId == current?.id else { return }
        // Segments from the two streams can land slightly out of order.
        let index = segments.firstIndex { $0.startedMs > segment.startedMs } ?? segments.endIndex
        segments.insert(segment, at: index)
    }

    // MARK: - Stored meetings

    func meetings(limit: UInt32 = 500, completion: @escaping ([Meeting]) -> Void) {
        read(completion, fallback: []) { try $0.meetings(limit: limit) }
    }

    func meeting(id: Int64, completion: @escaping (Meeting?) -> Void) {
        read(completion, fallback: nil) { try $0.meeting(id: id) }
    }

    func search(_ query: String, completion: @escaping ([SearchHit]) -> Void) {
        read(completion, fallback: []) { try $0.search(query: query) }
    }

    func resummarize(_ id: Int64, completion: @escaping (Result<Meeting, Error>) -> Void) {
        guard let core else { return completion(.failure(FnSpeakError.Meeting("Speech model is still loading"))) }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try core.summarizeMeeting(id: id) }
            DispatchQueue.main.async {
                self.revision += 1
                completion(result)
            }
        }
    }

    func delete(_ id: Int64, completion: @escaping (Bool) -> Void) {
        guard let core else { return completion(false) }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try core.deleteMeeting(id: id) }
            DispatchQueue.main.async {
                if case .failure(let error) = result { self.error = Self.message(for: error) }
                let deleted = (try? result.get()) ?? false
                if deleted {
                    if self.finished?.id == id { self.finished = nil }
                    self.revision += 1
                }
                completion(deleted)
            }
        }
    }

    /// Save a stored meeting's pad, edited after the fact. Calls back once
    /// it's written, so a summary asked for next reads the new text.
    func saveNotes(_ id: Int64, _ text: String, completion: (() -> Void)? = nil) {
        guard let core = engine.core else { completion?(); return }
        // The dock may be showing the same meeting; keep its pad in step.
        if id == padMeetingId, pad != text {
            padSave?.cancel()
            padMeetingId = nil
            pad = text
            padMeetingId = id
        }
        queue.async {
            try? core.setMeetingNotes(id: id, notes: text)
            DispatchQueue.main.async { completion?() }
        }
    }

    /// Save the pad a moment after the typing stops.
    private func padChanged() {
        padSave?.cancel()
        guard let id = padMeetingId, let core = engine.core else { return }
        let text = pad
        let save = DispatchWorkItem { [weak self] in
            self?.queue.async { try? core.setMeetingNotes(id: id, notes: text) }
        }
        padSave = save
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8, execute: save)
    }

    func export(_ meeting: Meeting) {
        guard let core else { return }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try core.exportMeetingMarkdown(id: meeting.id) }
            DispatchQueue.main.async {
                switch result {
                case .success(let markdown): self.save(markdown, for: meeting)
                case .failure(let error): self.error = Self.message(for: error)
                }
            }
        }
    }

    /// The summary and action items (not the transcript) as a new Apple Note.
    func sendToAppleNotes(_ meeting: Meeting, completion: @escaping (Result<Void, Error>) -> Void) {
        guard let core else { return completion(.failure(FnSpeakError.Meeting("FnSpeak is still starting up"))) }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try core.exportMeetingMarkdown(id: meeting.id) }
            DispatchQueue.main.async {
                switch result {
                case .success(let markdown):
                    let summary = markdown.components(separatedBy: "\n## Transcript").first ?? markdown
                    AppleNotes.send(title: meeting.title, markdown: summary, completion: completion)
                case .failure(let error):
                    completion(.failure(error))
                }
            }
        }
    }

    /// Show a stored meeting by id, e.g. from a fnspeak:// link.
    func open(id: Int64) {
        meeting(id: id) { [weak self] found in
            guard let self else { return }
            NSApp.activate(ignoringOtherApps: true)
            if let found { self.showInApp(found.id) } else { self.showList() }
        }
    }

    private func save(_ markdown: String, for meeting: Meeting) {
        let panel = NSSavePanel()
        panel.directoryURL = URL(fileURLWithPath: prefs.meetingExportFolder, isDirectory: true)
        panel.nameFieldStringValue = Self.fileName(for: meeting)
        panel.allowedContentTypes = [UTType(filenameExtension: "md") ?? .plainText]
        panel.canCreateDirectories = true
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try markdown.write(to: url, atomically: true, encoding: .utf8)
        } catch {
            self.error = "Couldn't save: \(error.localizedDescription)"
        }
    }

    private func read<T>(_ completion: @escaping (T) -> Void, fallback: T, _ body: @escaping (FnSpeakEngine) throws -> T) {
        guard let core = engine.core else { return completion(fallback) }
        DispatchQueue.global(qos: .userInitiated).async {
            let value = (try? body(core)) ?? fallback
            DispatchQueue.main.async { completion(value) }
        }
    }

    /// Deletes transcripts older than the retention setting.
    private func purgeOld() {
        let days = prefs.meetingRetentionDays
        guard days > 0, let core else { return }
        let cutoff = Int64(Date().timeIntervalSince1970) - Int64(days) * 86_400
        DispatchQueue.global(qos: .utility).async {
            let old = ((try? core.meetings(limit: 100_000)) ?? []).filter { $0.startedAt < cutoff && $0.status != .recording }
            var removed: [Int64] = []
            for meeting in old where (try? core.deleteMeeting(id: meeting.id)) == true { removed.append(meeting.id) }
            guard !removed.isEmpty else { return }
            DispatchQueue.main.async {
                self.revision += 1
                Log.info("Deleted \(removed.count) meeting transcripts older than \(days) days")
            }
        }
    }

    // MARK: - Editing

    func rename(_ id: Int64, to title: String, completion: @escaping (Result<Meeting, Error>) -> Void) {
        edit(completion) { try $0.renameMeeting(id: id, title: title) }
    }

    func setParticipants(_ id: Int64, _ names: [String], completion: @escaping (Result<Meeting, Error>) -> Void) {
        edit(completion) { try $0.updateMeetingParticipants(id: id, participants: names) }
    }

    func setActionItem(_ index: Int, done: Bool, in id: Int64, completion: @escaping (Result<Meeting, Error>) -> Void) {
        edit(completion) { try $0.setActionItemDone(meetingId: id, index: UInt32(index), done: done) }
    }

    /// Call everyone `from` said `to`, in a finished meeting or the one
    /// being recorded (then what that voice says next arrives named too).
    func renameSpeaker(_ from: String, to: String, in id: Int64, completion: @escaping (Result<Meeting, Error>) -> Void) {
        edit({ result in
            if case .success(let meeting) = result {
                if self.current?.id == id {
                    self.segments = self.segments.map { segment in
                        guard segment.speaker == from else { return segment }
                        var renamed = segment
                        renamed.speaker = to
                        return renamed
                    }
                } else if self.finished?.id == id, !meeting.segments.isEmpty {
                    self.segments = meeting.segments
                }
            }
            completion(result)
        }) { try $0.renameMeetingSpeaker(id: id, from: from, to: to) }
    }

    /// The meeting whose speakers the dock can rename: the one being
    /// recorded, or the one just finished.
    var speakerMeetingId: Int64? { current?.id ?? finished?.id }

    /// Participants of that meeting, for the speaker menu.
    var speakerChoicesSource: [String] { current?.participants ?? finished?.participants ?? draft.participants }

    private func edit(_ completion: @escaping (Result<Meeting, Error>) -> Void, _ body: @escaping (FnSpeakEngine) throws -> Meeting) {
        guard let core = engine.core else { return completion(.failure(FnSpeakError.Meeting("FnSpeak is still starting up"))) }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try body(core) }
            DispatchQueue.main.async {
                if case .success(let meeting) = result {
                    if self.finished?.id == meeting.id { self.finished = meeting }
                    // Edited while it records: the dock shows the change.
                    if self.current?.id == meeting.id {
                        self.current = meeting
                        self.draft.participants = meeting.participants
                    }
                    self.revision += 1
                }
                completion(result)
            }
        }
    }

    /// Action items used to be ticked off in UserDefaults (meeting id → done
    /// tasks). Move them into the meetings once, then forget them.
    private func migrateActionItemsDone() {
        let key = "meetingActionItemsDone"
        guard let legacy = UserDefaults.standard.dictionary(forKey: key) as? [String: [String]], let core else { return }
        DispatchQueue.global(qos: .utility).async {
            for (idText, ticked) in legacy {
                guard let id = Int64(idText), let meeting = try? core.meeting(id: id) else { continue }
                for (index, item) in meeting.actionItems.enumerated() {
                    let done = ticked.contains(item.task)
                    if done != item.done { _ = try? core.setActionItemDone(meetingId: id, index: UInt32(index), done: done) }
                }
            }
            DispatchQueue.main.async {
                UserDefaults.standard.removeObject(forKey: key)
                self.revision += 1
                Log.info("Moved ticked action items for \(legacy.count) meetings into the meetings database")
            }
        }
    }

    // MARK: - Windows and menu

    /// For DevTools: stand in a phase without recording anything, so the dock can be drawn.
    func preview(_ phase: Phase) {
        draft = Draft(title: "Weekly product sync", participants: ["Ana", "Sam", "Priya"])
        startedAt = phase == .recording ? Date().addingTimeInterval(-754) : nil
        self.phase = phase
        // A few lines of talk, so the transcript isn't drawn empty.
        let lines: [(String, String)] = [
            ("me", "So the main question is whether we ship the beta on Friday."),
            ("Priya", "I think Friday works if cleanup runs locally by default."),
            ("me", "Agreed. Cloud stays opt-in, and pricing copy can wait a week."),
            ("Sam", "Then I'll review the pgvector migration Tuesday morning."),
            ("me", "Great. I'll send the release notes Thursday."),
        ]
        segments = phase == .recording ? lines.enumerated().map { index, line in
            Segment(id: Int64(index + 1), meetingId: 0, startedMs: Int64(index) * 9_000, endedMs: Int64(index) * 9_000 + 6_000,
                    speaker: line.0, raw: line.1, text: line.1)
        } : []
    }

    /// The Meetings page of the main window, on this meeting if there is one.
    func showInApp(_ id: Int64?) {
        if let id { focusMeetingId = id }
        showList()
    }

    @objc func showList() {
        // Meetings off: no Meetings page, unless one recorded before the switch is still being shown.
        guard gate.showsMeetingsPage || phase != .idle || finished != nil else { return }
        if let showLibrary { showLibrary() } else { listWindow.show() }
    }

    /// "Start meeting…" or "Stop meeting", and "Meetings…".
    func addMenuItems(to menu: NSMenu) {
        // A meeting started before meetings were switched off keeps its Stop.
        guard gate.showsMenuItems || phase != .idle else { return }
        let toggle: NSMenuItem
        switch phase {
        case .recording:
            toggle = NSMenuItem(title: "Stop meeting", action: #selector(toggleMeeting), keyEquivalent: "")
        case .processing:
            toggle = NSMenuItem(title: "Summarizing meeting…", action: nil, keyEquivalent: "")
        case .setup, .starting:
            toggle = NSMenuItem(title: "Start meeting…", action: #selector(showDock), keyEquivalent: "")
        case .idle:
            toggle = NSMenuItem(title: "Start meeting…", action: #selector(toggleMeeting), keyEquivalent: "")
        }
        toggle.target = self
        menu.addItem(toggle)
        let list = NSMenuItem(title: "Meetings…", action: #selector(showList), keyEquivalent: "")
        list.target = self
        menu.addItem(list)
    }

    @objc private func showDock() {
        dock.show()
    }

    // MARK: - The calendar event

    /// Look for the meeting's calendar event off the main thread: by the
    /// link of a call on screen, else under way or starting within 15
    /// minutes.
    private func findInvite(_ completion: @escaping ((event: MeetingCalendar.Event?, outcome: MeetingCalendar.Outcome)) -> Void) {
        let apps = MeetingDetector.appsThatCanShowACall()
        DispatchQueue.global(qos: .userInitiated).async {
            let found = MeetingCalendar.lookup(open: MeetingDetector.callLinks(in: apps))
            DispatchQueue.main.async { completion(found) }
        }
    }

    /// Recording began without a calendar event: keep looking until one
    /// turns up or the meeting ends.
    private func watchForInvite(_ id: Int64) {
        stopWatchingForInvite()
        let timer = Timer(timeInterval: 60, repeats: true) { [weak self] _ in self?.lookForInvite(id) }
        timer.tolerance = 10
        RunLoop.main.add(timer, forMode: .common)
        inviteTimer = timer
        inviteObserver = NotificationCenter.default.addObserver(forName: MeetingCalendar.changed, object: nil, queue: .main) {
            [weak self] _ in self?.lookForInvite(id)
        }
    }

    private func stopWatchingForInvite() {
        inviteTimer?.invalidate()
        inviteTimer = nil
        if let inviteObserver { NotificationCenter.default.removeObserver(inviteObserver) }
        inviteObserver = nil
    }

    private func lookForInvite(_ id: Int64) {
        guard phase == .recording, let meeting = current, meeting.id == id, let core = recordingCore else { return stopWatchingForInvite() }
        guard meeting.calendarEventId == nil else { return stopWatchingForInvite() }
        guard !lookingForInvite else { return }
        lookingForInvite = true
        findInvite { [weak self] found in
            guard let self else { return }
            guard let event = found.event, self.phase == .recording, self.current?.id == id else {
                self.lookingForInvite = false
                return
            }
            let placeholder = self.placeholderTitle
            self.meetingCalendarEnd = event.end
            // On the meeting queue, so it lands before a finish queued after it.
            self.queue.async {
                let result = Result {
                    try core.attachMeetingCalendarEvent(id: id, calendarEventId: event.id, eventTitle: event.title,
                                                        attendees: event.attendees, placeholderTitle: placeholder)
                }
                DispatchQueue.main.async { self.didAttachInvite(result, id: id, outcome: found.outcome) }
            }
        }
    }

    private func didAttachInvite(_ result: Result<Meeting, Error>, id: Int64, outcome: MeetingCalendar.Outcome) {
        lookingForInvite = false
        switch result {
        case .success(let meeting):
            Log.info("Meeting \(id): \(MeetingCalendar.describe(outcome)), found after it started")
            guard current?.id == id else { return }
            stopWatchingForInvite()
            current = meeting
            if placeholderTitle != meeting.title { placeholderTitle = nil }
            draft.title = meeting.title
            draft.participants = meeting.participants
            draft.calendarEventId = meeting.calendarEventId
            revision += 1
        case .failure(let error):
            Log.error("Meeting \(id): couldn't attach its calendar event (\(error.localizedDescription))")
        }
    }

    // MARK: - Helpers

    private static func draft(from event: MeetingCalendar.Event?) -> Draft {
        guard let event else { return Draft(title: defaultTitle()) }
        return Draft(title: event.title, participants: event.attendees, calendarEventId: event.id)
    }

    /// The title a meeting starts with, if it's one the app made up rather
    /// than one the user typed or a link gave: only that one may be replaced
    /// by a calendar event's title found later.
    static func placeholderTitle(typed: String, madeUp: String?) -> String? {
        if typed.isEmpty { return madeUp }
        return typed == madeUp ? madeUp : nil
    }

    static func defaultTitle(_ date: Date = Date()) -> String {
        "Meeting \(date.formatted(date: .abbreviated, time: .shortened))"
    }

    static func message(for error: Error) -> String {
        if let error = error as? FnSpeakError {
            switch error {
            case .Setup(let text), .Dictation(let text), .Storage(let text), .Meeting(let text):
                return text.prefix(1).uppercased() + text.dropFirst()
            case .NeedsSpeechModel(let code):
                return OfflineModels.message(for: code)
            }
        }
        return error.localizedDescription
    }

    /// "4:05" or "1:02:09".
    static func timestamp(ms: Int64) -> String {
        let total = max(0, ms / 1000)
        let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60)
        return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
    }

    static func speakerName(_ speaker: String) -> String {
        switch speaker.lowercased() {
        case "me": return "Me"
        case "others": return "Others"
        default: return speaker
        }
    }

    static func fileName(for meeting: Meeting) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(meeting.startedAt))
        let day = date.formatted(.iso8601.year().month().day())
        let title = meeting.title.components(separatedBy: CharacterSet(charactersIn: "/:\\?%*|\"<>")).joined(separator: "-")
        return "\(day) \(title).md"
    }

    /// The transcript as plain text, for copying.
    static func transcriptText(_ meeting: Meeting) -> String {
        if let md = meeting.transcriptMd, !md.isEmpty { return md }
        return meeting.segments
            .map { "[\(timestamp(ms: $0.startedMs))] \(speakerName($0.speaker)): \($0.text)" }
            .joined(separator: "\n")
    }
}

/// Receives segments on the core's thread and hands them to the main queue.
private final class SegmentSink: MeetingListener, @unchecked Sendable {
    weak var controller: MeetingController?

    func segment(segment: Segment) {
        DispatchQueue.main.async { [weak self] in self?.controller?.receive(segment) }
    }
}

/// Microphone permission without importing AVFoundation everywhere.
enum AVCaptureAuthorization {
    case notDetermined, denied, authorized

    static var microphone: AVCaptureAuthorization {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return .authorized
        case .notDetermined: return .notDetermined
        default: return .denied
        }
    }
}
