// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Owns the Rust engine. Loading models and dictating both block, so they
/// run on a serial background queue; results come back on the main queue.
final class EngineController: ObservableObject {
    enum Status: Equatable {
        case loading
        case ready
        case failed(String)
    }

    @Published private(set) var status: Status = .loading
    @Published private(set) var lastDictation: Dictation?
    /// Why AI cleanup isn't running though it's wanted, and so what fixes
    /// it. Dictation goes on with the built-in rules.
    @Published private(set) var cleanupProblem: CleanupProblem?
    /// What the core said about it, for the log and problem reports only.
    @Published private(set) var cleanupError: String?
    /// Cleanup is being started again after a problem.
    @Published private(set) var restartingCleanup = false
    /// FnSpeak Cloud is chosen but isn't taking dictations, and why.
    @Published private(set) var cloudWarning: String?
    /// Goes up whenever the dictation history changes, so lists can reload.
    @Published private(set) var historyRevision = 0
    /// The bundled word packs for this Mac and whether each is on.
    @Published private(set) var wordPacks: [WordPackInfo] = []
    /// Every bundled pack with its cell for each platform, for the Vocabulary tab.
    @Published private(set) var wordPackRows: [WordPackRow] = []
    /// A speech model is loaded on this Mac. False for FnSpeak Cloud with
    /// nothing downloaded: dictation then only works through Cloud.
    @Published private(set) var hasLocalSpeech = true
    /// The Whisper file on disk wouldn't load. Dictation runs through
    /// FnSpeak Cloud if it can, and the app offers to download it again.
    @Published private(set) var speechModelBroken = false

    private var engine: FnSpeakEngine?
    private let queue = DispatchQueue(label: "com.fnspeak.engine", qos: .userInitiated)
    private let prefs = Preferences.shared

    var isReady: Bool { status == .ready }

    /// The core keeps the first log sink it's given and leaks every one
    /// passed after it, so it gets exactly one.
    private static let logSinkInstalled: Void = setLogSink(sink: CoreLogSink())

    func load() {
        _ = Self.logSinkInstalled
        status = .loading
        noteCleanup(nil)
        let config = makeConfig()
        let cloud = cloudDictation()
        cloudRevision += 1
        let place = placeLabel
        let offline = offlineCleanup()
        queue.async {
            // Whatever starts, starts here: the speech engine that's running
            // decides `hasLocalSpeech`, and a broken Whisper file is noted.
            let ready = { (engine: FnSpeakEngine, speech: SpeechEngine, broken: Bool, failure: CleanupFailure?) in
                _ = try? engine.purgeHistory(olderThanDays: UInt32(max(self.prefs.historyDays, 1)))
                Self.setCloud(cloud, on: engine)
                Self.setOfflineCleanup(offline, on: engine)
                let local: Bool
                if case .cloudOnly = speech { local = false } else { local = true }
                Log.info("Engine ready (\(Self.label(speech)), \(place))")
                let packs = Self.loadWordPacks(into: engine, matrix: self.wordPackMatrix)
                let rows = Self.wordPackRows(self.wordPackMatrix)
                DispatchQueue.main.async {
                    self.engine = engine
                    self.hasLocalSpeech = local
                    self.speechModelBroken = broken
                    self.prefs.speechEngine = OfflineModels.storedEngine(after: speech, stored: self.prefs.speechEngine)
                    self.wordPacks = packs
                    self.wordPackRows = rows
                    self.status = .ready
                    self.savePendingTerms()
                    self.noteCleanup(failure)
                    self.cloudWarning = self.signedOutWarning
                }
            }
            switch Self.start(config) {
            case .success(let started):
                ready(started.engine, started.speech, started.speechBroken, started.cleanupFailure)
            case .failure(let error):
                var whisper = false
                if case .whisper = config.speech { whisper = true }
                let message = MeetingController.message(for: error)
                Log.error("Engine failed to load: \(message)")
                DispatchQueue.main.async {
                    self.speechModelBroken = whisper
                    self.status = .failed(message)
                }
            }
        }
    }

    private static func label(_ speech: SpeechEngine) -> String {
        switch speech {
        case .whisper: return "whisper"
        case .parakeet: return "parakeet, until Whisper is downloaded"
        case .cloudOnly: return "no speech model"
        }
    }

    /// The cleanup model on this Mac, loaded beside FnSpeak Cloud as its
    /// offline backup, when there is one. Nil off Cloud, where it's the
    /// main cleanup model anyway.
    private func offlineCleanup() -> LocalModel? {
        prefs.usesCloud ? localModel() : nil
    }

    private static func setOfflineCleanup(_ local: LocalModel?, on engine: FnSpeakEngine) {
        do {
            try engine.setOfflineCleanup(local: local)
        } catch {
            Log.error("The offline cleanup model didn't start: \(MeetingController.message(for: error))")
        }
    }

    /// FnSpeak Cloud is chosen but there's no account to use it with.
    private var signedOutWarning: String? {
        guard prefs.usesCloud, cloudDictation() == nil else { return nil }
        return hasLocalSpeech
            ? "Sign in to use FnSpeak Cloud. Dictating on this Mac until then."
            : "Sign in to use FnSpeak Cloud, or download the models to dictate on this Mac."
    }

    /// Why a dictation can't start right now, as a `NeedsSpeechModel`
    /// reason, or nil to go ahead. Only a Mac with no speech model and no
    /// FnSpeak Cloud account is stopped at key down.
    var blockedReason: String? {
        guard lacksLocalSpeech else { return nil }
        return OfflineModels.blocked(hasLocalSpeech: false, cloudSignedIn: cloudDictation() != nil,
                                     usesCloud: prefs.usesCloud)
    }

    /// No speech model to dictate with: none loaded, or, while the engine
    /// is still starting, none on disk to load. Cheap (no Keychain), so
    /// it's asked first at key down.
    var lacksLocalSpeech: Bool {
        let onDisk = { OfflineModels.speechOnDisk(whisper: ModelLocator.whisperModel, parakeet: ModelLocator.parakeetModel,
                                                  stored: self.prefs.speechEngine) }
        return Self.lacksLocalSpeech(status: status, loaded: hasLocalSpeech, onDisk: onDisk)
    }

    static func lacksLocalSpeech(status: Status, loaded: Bool, onDisk: () -> Bool) -> Bool {
        switch status {
        case .ready: return !loaded
        case .loading: return !onDisk()
        case .failed: return false
        }
    }

    /// Running, but can't dictate until the models are downloaded.
    var needsModels: Bool {
        isReady && OfflineModels.needsModels(hasLocalSpeech: hasLocalSpeech, usesCloud: prefs.usesCloud)
    }

    /// Whisper landed on a Mac that had none: use it from the next
    /// dictation, without reloading anything else.
    func adoptLocalSpeech() {
        guard let engine, !hasLocalSpeech || speechModelBroken || prefs.speechEngine == "parakeet",
              let whisper = ModelLocator.whisperModel else { return }
        queue.async {
            do {
                try engine.setSpeechEngine(speech: .whisper(modelPath: whisper.path))
                Log.info("Speech model loaded; dictation now works without a connection")
                DispatchQueue.main.async {
                    self.hasLocalSpeech = true
                    self.speechModelBroken = false
                    self.prefs.speechEngine = "whisper"
                    self.cloudWarning = self.signedOutWarning
                }
            } catch {
                Log.error("The speech model didn't load: \(MeetingController.message(for: error))")
                DispatchQueue.main.async { self.speechModelBroken = true }
            }
        }
    }

    /// Whether the pill can show words while the user talks. FnSpeak Cloud
    /// can't: the audio is streamed to the host, which sends back one
    /// answer at release and no words before it (see the core's
    /// `hosted/stream.rs`), so a Cloud dictation has nothing to show until
    /// it's done. Settings shouldn't offer live words while this is false.
    var showsLiveWords: Bool { cloudDictation() == nil }

    /// Where dictation runs, for the log.
    private var placeLabel: String {
        if prefs.usesCloud { return cloudDictation() == nil ? "FnSpeak Cloud, signed out" : "FnSpeak Cloud" }
        return "on this Mac, \(prefs.mode)"
    }

    private static func setCloud(_ cloud: CloudDictation?, on engine: FnSpeakEngine) {
        do {
            try engine.setCloudDictation(cloud: cloud)
        } catch {
            Log.error("FnSpeak Cloud isn't set up: \(MeetingController.message(for: error))")
        }
    }

    private struct CleanupFailure {
        let problem: CleanupProblem
        let error: String
    }

    /// Cleanup didn't start. Try once more if that could help, without the
    /// optional fast model, so a bad one of those never costs the user
    /// cleanup. Nil when that worked; otherwise `engine` is left on the
    /// built-in rules. Blocks, so only on `queue`.
    private static func startAgain(_ engine: FnSpeakEngine, after error: Error, mode: Mode, local: LocalModel?, cloud: CloudConfig?,
                                   triedAgain: Bool = false) -> CleanupFailure? {
        var message = MeetingController.message(for: error)
        Log.error("Cleanup didn't start: \(message)")
        if mode == .local, var main = local, CleanupProblem.worthRetrying(message) {
            main.lightModelPath = nil
            do {
                try engine.configureCleanup(mode: mode, local: main, cloud: cloud)
                Log.info("Cleanup started on the second try")
                return nil
            } catch {
                message = MeetingController.message(for: error)
                Log.error("Cleanup didn't start on the second try: \(message)")
            }
        }
        try? engine.configureCleanup(mode: .filterOnly, local: nil, cloud: nil)
        // Only the app's own server counts: Homebrew's may have been tried
        // in its place, and that one failing says nothing about the model.
        let problem = CleanupProblem.find(error: message, mode: mode, hasServer: ModelLocator.bundledLlamaServer.map(CleanupProblem.runs) ?? false,
                                          model: ModelLocator.cleanupModel, downloaded: ModelLocator.downloadedCleanupModel, triedAgain: triedAgain)
        Log.info("AI cleanup is off: \(problem)")
        return CleanupFailure(problem: problem, error: message)
    }

    private func noteCleanup(_ failure: CleanupFailure?) {
        cleanupProblem = failure?.problem
        cleanupError = failure?.error
        restartingCleanup = false
    }

    /// Free the models and stop the cleanup servers. Called once, as the app
    /// quits; blocks until it's done so nothing is left running.
    func shutdown() {
        guard let engine else { return }
        self.engine = nil
        engine.shutdown()
    }

    /// Re-apply cleanup settings without reloading the speech model.
    /// `triedAgain`: the user pressed Try Again, so if it still doesn't
    /// start they're offered something else.
    func reconfigureCleanup(triedAgain: Bool = false) {
        guard let engine else { return load() }
        let mode = engineMode()
        let local = localModel()
        let cloud = cloudConfig()
        let dictation = cloudDictation()
        cloudRevision += 1
        let warning = signedOutWarning
        let offline = offlineCleanup()
        if cleanupProblem != nil { restartingCleanup = true }
        Log.info("Dictation runs \(placeLabel)")
        queue.async {
            Self.setCloud(dictation, on: engine)
            Self.setOfflineCleanup(offline, on: engine)
            var failure: CleanupFailure?
            do {
                try engine.configureCleanup(mode: mode, local: local, cloud: cloud)
            } catch {
                failure = Self.startAgain(engine, after: error, mode: mode, local: local, cloud: cloud, triedAgain: triedAgain)
            }
            DispatchQueue.main.async {
                self.noteCleanup(failure)
                self.cloudWarning = warning
            }
        }
    }

    /// `sendCommand` overrides the "send it" setting, for dictations that
    /// can't press Return (the phone link).
    func dictate(_ audio: [Float], context: Context, sendCommand: Bool? = nil, completion: @escaping (Result<Dictation, Error>) -> Void) {
        guard let engine else {
            completion(.failure(FnSpeakError.Setup("Speech model is still loading")))
            return
        }
        // Read per dictation so the setting applies without a reload.
        let send = sendCommand ?? prefs.allowSendCommand
        queue.async {
            engine.setSendCommand(enabled: send)
            let result = Result { try engine.dictate(audio: audio, context: context) }
            self.deliver(result, secure: context.secure, completion)
        }
    }

    // MARK: - Dictations tried again

    /// Where a dictation started now is turned into text.
    var place: KeptAudio.Place {
        if prefs.usesCloud { return cloudDictation() == nil ? .onThisMac : .cloud }
        return prefs.mode == "ownModel" ? .ownModel : .onThisMac
    }

    /// Whether the audio of a dictation being tried again may be uploaded.
    static func mayUseCloud(recorded: KeptAudio.Place) -> Bool {
        recorded == .cloud
    }

    /// Whether one is cleaned up by the rules alone, because the cleanup
    /// chosen now would send its words somewhere they weren't going.
    static func rulesOnly(recorded: KeptAudio.Place, now: KeptAudio.Place) -> Bool {
        now != .onThisMac && now != recorded
    }

    enum RetryRoute: Equatable {
        /// As a new dictation would go now.
        case dictate
        /// Only on this Mac, Cloud off.
        case onThisMac
        /// Can't: this `NeedsSpeechModel` reason says why and what to download.
        case refuse(String)
    }

    /// Where a dictation tried again goes. One recorded for Cloud goes as
    /// a new one would; if that's no longer Cloud it needs a model here, and
    /// with none it asks for the download this setup needs (not a sign-in).
    static func retryRoute(recorded: KeptAudio.Place, now: KeptAudio.Place, noModel: Bool, usesCloud: Bool) -> RetryRoute {
        if mayUseCloud(recorded: recorded), !rulesOnly(recorded: recorded, now: now) {
            if now == .cloud || !noModel { return .dictate }
            return .refuse(usesCloud ? OfflineModels.noCloudCode : OfflineModels.noModelCode)
        }
        return noModel ? .refuse(OfflineModels.keptHereCode) : .onThisMac
    }

    /// Dictate a recording again. One made on this Mac is only done on this
    /// Mac, whatever is chosen now.
    func dictateAgain(_ audio: [Float], context: Context, recorded: KeptAudio.Place, completion: @escaping (Result<Dictation, Error>) -> Void) {
        let now = place
        let rulesOnly = Self.rulesOnly(recorded: recorded, now: now)
        let noModel = engine == nil ? ModelLocator.whisperModel == nil || speechModelBroken : !hasLocalSpeech
        switch Self.retryRoute(recorded: recorded, now: now, noModel: noModel, usesCloud: prefs.usesCloud) {
        case .dictate: return dictate(audio, context: context, completion: completion)
        case .refuse(let code): return completion(.failure(FnSpeakError.NeedsSpeechModel(code)))
        case .onThisMac: break
        }
        guard let engine else { return completion(.failure(FnSpeakError.Setup("Speech model is still loading"))) }
        let send = prefs.allowSendCommand
        let setup = (mode: engineMode(), local: localModel(), cleanup: cloudConfig(), cloud: cloudDictation())
        queue.async {
            let result = Result {
                try Self.onThisMac(engine, rulesOnly: rulesOnly, backTo: setup) {
                    engine.setSendCommand(enabled: send)
                    return try engine.dictate(audio: audio, context: context)
                }
            }
            self.deliver(result, viaCloud: false, completion)
        }
    }

    /// Run `work` with FnSpeak Cloud off and, for `rulesOnly`, no cleanup
    /// model, then put `setup` back. Only on `queue`: nothing else dictates
    /// meanwhile.
    static func onThisMac<T>(_ engine: FnSpeakEngine, rulesOnly: Bool,
                             backTo setup: (mode: Mode, local: LocalModel?, cleanup: CloudConfig?, cloud: CloudDictation?), _ work: () throws -> T) throws -> T {
        defer {
            if rulesOnly {
                do {
                    try engine.configureCleanup(mode: setup.mode, local: setup.local, cloud: setup.cleanup)
                } catch {
                    Log.error("Cleanup didn't come back on: \(MeetingController.message(for: error))")
                }
            }
            setCloud(setup.cloud, on: engine)
        }
        // If either of these fails, `work` doesn't happen.
        try engine.setCloudDictation(cloud: nil)
        if rulesOnly { try engine.configureCleanup(mode: .filterOnly, local: nil, cloud: nil) }
        return try work()
    }

    /// Whether the core has a dictation session running. Only touched on `queue`.
    private var sessionRunning = false

    /// The words the running dictation had heard, last time they were sent
    /// on. Only touched on `queue`.
    private var lastLive: LiveText?

    /// Start a dictation that's transcribed while it's recorded. Returns where
    /// to send the audio as it arrives (from the recording thread, in order),
    /// or nil when the engine isn't loaded yet. `onLive`, if given, gets the
    /// words heard so far on the main thread whenever they change.
    func beginDictation(context: Context, onLive: ((LiveText) -> Void)? = nil) -> (([Float]) -> Void)? {
        guard let engine else { return nil }
        let onLive = showsLiveWords ? onLive : nil
        // Read per dictation so the setting applies without a reload.
        let inParts = prefs.cleanWhileTalking
        let send = prefs.allowSendCommand
        queue.async {
            self.lastLive = nil
            engine.setCleanWhileTalking(enabled: inParts)
            // Words between pauses only matter when they're shown.
            engine.setShowWhileTalking(enabled: onLive != nil)
            // Parts cleaned along the way need to know what "send it" means.
            engine.setSendCommand(enabled: send)
            do {
                try engine.beginDictation(context: context)
                self.sessionRunning = true
            } catch {
                Log.error("Couldn't start live transcription: \(error.localizedDescription)")
                self.sessionRunning = false
            }
        }
        // Where each piece starts in the recording. The recorder calls the
        // sink from one thread at a time, in order.
        var heard: UInt64 = 0
        return { [queue] samples in
            // Heard straight away, not behind a pass at a pause that's still
            // running on the queue: if this is more speech, that pass stops.
            engine.hearAudio(offset: heard, samples: samples)
            heard += UInt64(samples.count)
            queue.async {
                do {
                    try engine.pushAudio(samples: samples)
                } catch {
                    // The audio stays in the session; finishing tries it again.
                    Log.error("Live transcription failed: \(error.localizedDescription)")
                }
                guard let onLive, let live = engine.liveText(), live != self.lastLive else { return }
                self.lastLive = live
                DispatchQueue.main.async { onLive(live) }
            }
        }
    }

    /// Finish the dictation started with `beginDictation`. `audio` is the
    /// whole recording, used if the session couldn't be started.
    func finishDictation(_ audio: [Float], context: Context, completion: @escaping (Result<Dictation, Error>) -> Void) {
        guard let engine else {
            completion(.failure(FnSpeakError.Setup("Speech model is still loading")))
            return
        }
        // Not behind the queue: a pass for show still running on it stops.
        engine.letGoDictation()
        let send = prefs.allowSendCommand
        queue.async {
            engine.setSendCommand(enabled: send)
            let live = self.sessionRunning
            self.sessionRunning = false
            // Found near a password only at the end: the session began without knowing.
            // As decided at the end: a password stays private, and a
            // suspicion the app answered goes back to ordinary.
            if live { engine.setDictationPrivacy(privacy: PrivateDictation.engine(PrivateDictation.of(context))) }
            let result = Result { try live ? engine.finishDictation() : engine.dictate(audio: audio, context: context) }
            self.deliver(result, secure: context.secure, completion)
        }
    }

    /// After the Mac wakes, for FnSpeak Cloud: a fresh client, as the old
    /// one's connections died in the sleep. The host isn't woken here: that
    /// starts a machine whether or not anyone dictates. `wanted`: asked
    /// along the way, and the rest is dropped once it says no.
    ///
    /// The cleanup model on this Mac isn't warmed. A call into the core
    /// can't be taken back and holds up any dictation that starts meanwhile.
    func warmAfterWake(wanted: @escaping () -> Bool) {
        guard let engine, isReady, prefs.usesCloud, let server = ServerClient.normalize(prefs.serverURL) else { return }
        let revision = cloudRevision
        Self.readToken({ Keychain.read(account: Preferences.accountKeychainAccount) }, wanted: wanted) { [weak self] token in
            // The account or the settings changed while it was read.
            guard let self, revision == self.cloudRevision else { return }
            self.queue.async {
                guard wanted() else { return }
                Self.setCloud(CloudDictation(serverUrl: server.absoluteString, token: token), on: engine)
            }
        }
    }

    /// Bumped whenever FnSpeak Cloud is set up again. Main thread.
    private var cloudRevision = 0

    /// `read` can block for a while (the Keychain just after a wake), so it
    /// runs off the main thread; `use` runs on it, unless there's no token
    /// or it's no longer wanted.
    static func readToken(_ read: @escaping () -> String?, wanted: @escaping () -> Bool, use: @escaping (String) -> Void) {
        DispatchQueue.global(qos: .utility).async {
            guard wanted(), let token = read(), !token.isEmpty else { return }
            DispatchQueue.main.async { if wanted() { use(token) } }
        }
    }

    /// The running dictation turned out near a password (or not): the engine
    /// stops any stream to FnSpeak Cloud at once. After the session began,
    /// in order.
    func setDictationPrivacy(_ privacy: PrivateDictation.Privacy) {
        guard let engine else { return }
        queue.async {
            guard self.sessionRunning else { return }
            engine.setDictationPrivacy(privacy: PrivateDictation.engine(privacy))
        }
    }

    /// Drop the dictation started with `beginDictation`, if any.
    func cancelDictation() {
        guard let engine else { return }
        queue.async {
            self.sessionRunning = false
            engine.cancelDictation()
        }
    }

    /// `secure`: near a password, so not kept as the last dictation.
    private func deliver(_ result: Result<Dictation, Error>, viaCloud: Bool = true, secure: Bool = false,
                         _ completion: @escaping (Result<Dictation, Error>) -> Void) {
        DispatchQueue.main.async {
            switch result {
            case .success where secure:
                break
            case .success(let d):
                self.lastDictation = d
                self.historyRevision += 1
                if viaCloud { self.noteCloudOutcome(d) }
            case .failure(FnSpeakError.NeedsSpeechModel(let code)):
                Log.info("No speech model on this Mac and FnSpeak Cloud couldn't take the dictation: \(code)")
                // Reasons about the account stay on Home until one goes through.
                if OfflineModels.lasts(code) { self.cloudWarning = OfflineModels.message(for: code) }
            case .failure:
                break
            }
            completion(result)
        }
    }

    /// After a dictation set up for FnSpeak Cloud: say so when it had to be
    /// done here for a reason that will last, and clear that once the cloud
    /// answers again. Passing trouble (offline, a timeout) is only logged:
    /// the text was inserted either way.
    private func noteCloudOutcome(_ d: Dictation) {
        guard prefs.usesCloud, cloudDictation() != nil else { return }
        guard let reason = d.cloudFallback else {
            let shown = cloudWarning ?? ""
            if Self.cloudWarnings.values.contains(shown) || OfflineModels.lastingMessages.contains(shown) { cloudWarning = nil }
            return
        }
        Log.info("Dictated on this Mac instead of FnSpeak Cloud: \(reason)")
        if let warning = Self.cloudWarnings[reason] { cloudWarning = warning }
    }

    /// What lasting cloud fallbacks look like on Home and in the menu.
    private static let cloudWarnings: [String: String] = [
        "not_on_plan": "Your plan doesn't include FnSpeak Cloud dictation. Dictating on this Mac.",
        "sign_in_expired": "Sign in again under Account to use FnSpeak Cloud. Dictating on this Mac.",
        "no_host": "FnSpeak Cloud dictation isn't available right now. Dictating on this Mac.",
    ]

    func addTerms(_ terms: [String], source: TermSource, replacing: Bool = true) {
        // `engine` is only safe to read on the main thread, and the indexers
        // call this from background queues.
        guard Thread.isMainThread else {
            return DispatchQueue.main.async { self.addTerms(terms, source: source, replacing: replacing) }
        }
        guard let engine, !terms.isEmpty else { return }
        queue.async {
            _ = replacing ? try? engine.replaceTerms(source: source, terms: terms) : try? engine.addTerms(source: source, terms: terms)
        }
    }

    /// Words typed before the engine is running (onboarding's "Your words"),
    /// saved the moment it is. Main thread only.
    private(set) var pendingTerms: [(text: String, source: TermSource)] = []

    /// `addTerms` without replacing, for a caller that may run before the
    /// engine has loaded: a word is saved now if it can be, else on load.
    func addTermsWhenReady(_ terms: [String], source: TermSource) {
        if isReady { return addTerms(terms, source: source, replacing: false) }
        pendingTerms.append(contentsOf: terms.map { ($0, source) })
    }

    private func savePendingTerms() {
        let waiting = pendingTerms
        pendingTerms = []
        for source in Set(waiting.map { String(describing: $0.source) }) {
            let group = waiting.filter { String(describing: $0.source) == source }
            addTerms(group.map(\.text), source: group[0].source, replacing: false)
        }
    }

    func terms(completion: @escaping ([Term]) -> Void) {
        guard let engine else { return completion([]) }
        queue.async {
            let terms = Self.logged("reading the vocabulary") { try engine.terms() } ?? []
            DispatchQueue.main.async { completion(terms) }
        }
    }

    func removeTerm(_ term: String) {
        pendingTerms.removeAll { $0.text.caseInsensitiveCompare(term) == .orderedSame }
        guard let engine else { return }
        queue.async { _ = try? engine.removeTerm(term: term) }
    }

    // MARK: - Word packs

    /// Pack id → on, as chosen on this Mac before choices were kept per
    /// platform. Read once, to bring them into the matrix; no longer written.
    private static let wordPackChoicesKey = "wordPackChoices"

    /// Which packs are on for each platform: a pack and platform per cell,
    /// synced through the account (SyncEngine). This Mac applies its own
    /// column. The same file and rules as the Windows app's.
    let wordPackMatrix = WordPackMatrix(path: ModelLocator.supportDirectory.appendingPathComponent("word-packs.json").path)
    /// This Mac's column in the matrix: `macos`.
    let ownPlatform = wordPackPlatform()

    /// Runs on `queue` while the engine loads, and when this Mac's column changes.
    private static func loadWordPacks(into engine: FnSpeakEngine, matrix: WordPackMatrix) -> [WordPackInfo] {
        guard let dir = ModelLocator.wordPacksDirectory else {
            Log.error("No word packs found in the app bundle")
            return []
        }
        let old = UserDefaults.standard.dictionary(forKey: wordPackChoicesKey) as? [String: Bool] ?? [:]
        _ = logged("bringing over word pack choices") { try matrix.migrate(old: old) }
        return logged("loading word packs") { try engine.loadWordPacks(dir: dir.path, overrides: matrix.overrides()) } ?? []
    }

    /// Every bundled pack, whichever platforms it's for, with its cells.
    private static func wordPackRows(_ matrix: WordPackMatrix) -> [WordPackRow] {
        guard let dir = ModelLocator.wordPacksDirectory else { return [] }
        return logged("reading word pack choices") { try matrix.rows(dir: dir.path) } ?? []
    }

    /// Turn a pack on or off for a platform: this Mac's or another's.
    func setWordPack(_ id: String, platform: String, enabled: Bool) {
        let matrix = wordPackMatrix
        _ = Self.logged("saving a word pack choice") { try matrix.set(packId: id, platform: platform, enabled: enabled) }
        if platform == ownPlatform {
            reloadWordPacks()
        } else {
            refreshWordPackRows()
        }
        NotificationCenter.default.post(name: .wordPacksChanged, object: nil)
    }

    /// Apply this Mac's column again, after a change here or from another device.
    func reloadWordPacks() {
        guard let engine else { return refreshWordPackRows() }
        let matrix = wordPackMatrix
        queue.async {
            let packs = Self.loadWordPacks(into: engine, matrix: matrix)
            let rows = Self.wordPackRows(matrix)
            DispatchQueue.main.async {
                self.wordPacks = packs
                self.wordPackRows = rows
            }
        }
    }

    /// Read the matrix again for the Vocabulary tab, after sync changed
    /// another platform's column.
    func refreshWordPackRows() {
        let matrix = wordPackMatrix
        DispatchQueue.global(qos: .userInitiated).async {
            let rows = Self.wordPackRows(matrix)
            DispatchQueue.main.async { self.wordPackRows = rows }
        }
    }

    // MARK: - Snippets

    func snippets(completion: @escaping ([Snippet]) -> Void) {
        guard let engine else { return completion([]) }
        queue.async {
            let all = Self.logged("reading snippets") { try engine.snippets() } ?? []
            DispatchQueue.main.async { completion(all) }
        }
    }

    /// Add a personal snippet, or change the one with `id`. Completes with
    /// the problem to show, or nil when it was saved.
    func saveSnippet(id: String?, trigger: String, text: String, completion: @escaping (String?) -> Void) {
        guard let engine else { return completion("FnSpeak is still loading.") }
        queue.async {
            var problem: String?
            do {
                if let id {
                    _ = try engine.updateSnippet(id: id, trigger: trigger, text: text)
                } else {
                    _ = try engine.addSnippet(trigger: trigger, text: text)
                }
            } catch {
                problem = MeetingController.message(for: error)
            }
            DispatchQueue.main.async { completion(problem) }
        }
    }

    func removeSnippet(id: String, completion: @escaping () -> Void) {
        guard let engine else { return completion() }
        queue.async {
            _ = try? engine.removeSnippet(id: id)
            DispatchQueue.main.async { completion() }
        }
    }

    /// Why `trigger` can't be used for a personal snippet, or nil if it can.
    func snippetTriggerProblem(_ trigger: String, ignoring id: String?, completion: @escaping (String?) -> Void) {
        guard let engine else { return completion(nil) }
        queue.async {
            let problem = engine.validateSnippetTrigger(trigger: trigger, ignoringId: id)
            DispatchQueue.main.async { completion(problem) }
        }
    }

    /// Learn from the user editing a dictation; completes with what was learned.
    func learnFromEdit(_ edit: EditWatcher.Edit, completion: @escaping ([LearnedCorrection]) -> Void) {
        guard let engine else { return }
        queue.async {
            let learned = (try? engine.learnFromEditIn(inserted: edit.inserted, finalText: edit.edited, secondsAfter: edit.secondsAfter, raw: edit.raw)) ?? []
            DispatchQueue.main.async { completion(learned) }
        }
    }

    func forget(_ corrections: [LearnedCorrection]) {
        guard let engine else { return }
        queue.async {
            for c in corrections { _ = try? engine.forgetCorrection(heard: c.heard, corrected: c.corrected) }
        }
    }

    /// Run a call into the core; a failure is logged and comes back as nil,
    /// so an empty list in the UI always has an explanation in the log.
    private static func logged<T>(_ what: String, _ work: () throws -> T) -> T? {
        do {
            return try work()
        } catch {
            Log.error("Failed \(what): \(MeetingController.message(for: error))")
            return nil
        }
    }

    // MARK: - History

    /// Past dictations, newest first; only those containing `query` if given.
    func history(matching query: String = "", limit: Int, completion: @escaping ([HistoryEntry]) -> Void) {
        guard let engine else { return completion([]) }
        let query = query.trimmingCharacters(in: .whitespaces)
        queue.async {
            let entries = Self.logged("reading history") { try engine.history(query: query.isEmpty ? nil : query, limit: UInt32(limit)) } ?? []
            DispatchQueue.main.async { completion(entries) }
        }
    }

    /// Totals over the kept history, and over the last `days` days.
    func historyStats(recentDays days: Int, completion: @escaping (HistoryStats?) -> Void) {
        guard let engine else { return completion(nil) }
        let since = Int64(Date().timeIntervalSince1970) - Int64(days) * 86_400
        queue.async {
            let stats = Self.logged("reading history totals") { try engine.historyStats(since: since) }
            DispatchQueue.main.async { completion(stats) }
        }
    }

    func deleteHistoryEntry(_ id: Int64) {
        guard let engine else { return }
        queue.async {
            _ = try? engine.deleteHistoryEntry(id: id)
            DispatchQueue.main.async { self.historyRevision += 1 }
        }
    }

    /// Delete history older than `days` (0 deletes everything). Returns how many were removed.
    func purgeHistory(olderThanDays days: Int, completion: @escaping (Int?) -> Void) {
        guard let engine else { return completion(nil) }
        queue.async {
            let removed = try? engine.purgeHistory(olderThanDays: UInt32(max(days, 0)))
            DispatchQueue.main.async {
                self.historyRevision += 1
                completion(removed.map(Int.init))
            }
        }
    }

    func clearVocabulary(completion: @escaping (Int) -> Void) {
        guard let engine else { return completion(0) }
        queue.async {
            let all = (try? engine.terms()) ?? []
            for term in all { _ = try? engine.removeTerm(term: term.text) }
            DispatchQueue.main.async { completion(all.count) }
        }
    }

    func lastRaw() -> String? { engine?.lastRaw() }

    /// The loaded engine, for callers that run on their own queue (notes).
    var core: FnSpeakEngine? { engine }

    // MARK: - Config

    private func makeConfig() -> EngineConfig {
        // Local speech is Whisper; FnSpeak Cloud needs no model at all, and
        // with none here the engine starts without one (see `blockedReason`).
        let speech = OfflineModels.speech(whisper: ModelLocator.whisperModel, parakeet: ModelLocator.parakeetModel,
                                          stored: prefs.speechEngine, usesCloud: prefs.usesCloud)
        return EngineConfig(
            dataDir: ModelLocator.supportDirectory.path,
            speech: speech,
            mode: engineMode(),
            local: localModel(),
            cloud: cloudConfig(),
            // Looked for when each meeting starts, so a model downloaded
            // later is picked up without reloading the engine.
            speakerModel: (ModelLocator.speakerModel ?? ModelLocator.defaultSpeakerModel).path
        )
    }

    private func localModel() -> LocalModel? {
        guard let server = ModelLocator.llamaServer, let model = ModelLocator.cleanupModel else { return nil }
        return LocalModel(serverBinary: server.path, modelPath: model.path, lightModelPath: ModelLocator.fastCleanupModel?.path,
                          summaryModelPath: ModelLocator.summaryModel?.path,
                          cleanupOnly: ModelLocator.isFineTune(model))
    }

    /// What the core runs. FnSpeak Cloud is the core's cloud mode with a
    /// speech host set (see `cloudDictation`); without an account it runs
    /// here with the filter. `ownModel` is cloud mode with no speech host:
    /// speech here, cleanup by the user's own model.
    private func engineMode() -> Mode {
        if prefs.usesCloud { return cloudDictation() == nil ? .filterOnly : .cloud }
        return Self.mode(prefs.mode == "ownModel" ? "cloud" : prefs.mode)
    }

    /// The account FnSpeak Cloud dictations go through, when signed in.
    private func cloudDictation() -> CloudDictation? {
        guard prefs.usesCloud,
              let token = Keychain.read(account: Preferences.accountKeychainAccount), !token.isEmpty,
              let server = ServerClient.normalize(prefs.serverURL) else { return nil }
        return CloudDictation(serverUrl: server.absoluteString, token: token)
    }

    private func cloudConfig() -> CloudConfig? {
        if prefs.usesCloud {
            // Not for dictation, which goes to the speech host: this is what
            // writes meeting summaries while FnSpeak Cloud is chosen.
            guard let token = Keychain.read(account: Preferences.accountKeychainAccount), !token.isEmpty else { return nil }
            return CloudConfig(provider: .fnSpeak(baseUrl: prefs.serverAPIBase), apiKey: token, model: "fnspeak", lightModel: nil)
        }
        let provider: CloudProvider
        switch prefs.cloudProvider {
        case .anthropic: provider = .anthropic
        case .groq: provider = .openAiCompatible(baseUrl: "https://api.groq.com/openai/v1")
        case .custom: provider = .openAiCompatible(baseUrl: prefs.customBaseURL)
        case .fnspeak: provider = .fnSpeak(baseUrl: prefs.serverAPIBase)
        }
        let key = prefs.apiKey
        if prefs.cloudProvider != .custom && (key ?? "").isEmpty { return nil }
        let light = prefs.cloudLightModel.trimmingCharacters(in: .whitespaces)
        return CloudConfig(provider: provider, apiKey: key, model: prefs.cloudModel, lightModel: light.isEmpty ? nil : light)
    }

    static func mode(_ value: String) -> Mode {
        switch value {
        case "local": return .local
        case "cloud": return .cloud
        case "raw": return .raw
        default: return .filterOnly
        }
    }

    static func name(of mode: Mode) -> String {
        switch mode {
        case .local: return "local"
        case .cloud: return "cloud"
        case .filterOnly: return "filterOnly"
        case .raw: return "raw"
        }
    }

    /// Where dictation runs, in a few words, for Home, the menu and the sidebar.
    static func placeLabel(_ prefs: Preferences) -> String {
        prefs.usesCloud ? "FnSpeak Cloud" : "On this Mac"
    }

    private struct Started {
        let engine: FnSpeakEngine
        let speech: SpeechEngine
        let speechBroken: Bool
        let cleanupFailure: CleanupFailure?
    }

    /// Start the engine, falling back so it always comes up if it can:
    /// without the cleanup model (the rule-based filter), then without a
    /// Whisper file that won't load, then without both. Notes, history and
    /// settings need the engine even when dictation can't work. Blocks.
    private static func start(_ config: EngineConfig) -> Result<Started, Error> {
        do {
            return .success(Started(engine: try FnSpeakEngine(config: config), speech: config.speech, speechBroken: false, cleanupFailure: nil))
        } catch {
            // Cleanup models are optional: if the configured one won't
            // start, keep dictating with the rule-based filter.
            let cleans = config.mode != .filterOnly && config.mode != .raw
            if cleans, let engine = try? FnSpeakEngine(config: withMode(config, .filterOnly)) {
                let failure = startAgain(engine, after: error, mode: config.mode, local: config.local, cloud: config.cloud)
                return .success(Started(engine: engine, speech: config.speech, speechBroken: false, cleanupFailure: failure))
            }
            guard case .whisper = config.speech else { return .failure(error) }
            // A Whisper file that won't load: start without it, so FnSpeak
            // Cloud (if chosen) dictates and notes still work, and the app
            // offers to download it again.
            Log.error("The speech model didn't load: \(MeetingController.message(for: error))")
            let speechless = withSpeech(config, .cloudOnly)
            do {
                return .success(Started(engine: try FnSpeakEngine(config: speechless), speech: .cloudOnly, speechBroken: true, cleanupFailure: nil))
            } catch let cleanupError {
                // And its cleanup won't start either: the filter.
                guard cleans, let engine = try? FnSpeakEngine(config: withMode(speechless, .filterOnly)) else { return .failure(error) }
                let failure = startAgain(engine, after: cleanupError, mode: config.mode, local: config.local, cloud: config.cloud)
                return .success(Started(engine: engine, speech: .cloudOnly, speechBroken: true, cleanupFailure: failure))
            }
        }
    }

    /// For tests: whether `config` starts, and on what.
    static func startsForTest(_ config: EngineConfig) -> (speech: SpeechEngine, speechBroken: Bool, cleanupOff: Bool)? {
        guard case .success(let started) = start(config) else { return nil }
        return (started.speech, started.speechBroken, started.cleanupFailure != nil)
    }

    private static func withMode(_ config: EngineConfig, _ mode: Mode) -> EngineConfig {
        var copy = config
        copy.mode = mode
        return copy
    }

    private static func withSpeech(_ config: EngineConfig, _ speech: SpeechEngine) -> EngineConfig {
        var copy = config
        copy.speech = speech
        return copy
    }
}

extension Dictation {
    /// What did the cleanup, for the log and the menu.
    var cleanerLabel: String {
        if let cleaner { return cleaner }
        return skippedCleanup ? "nothing to clean up" : "no model"
    }
}

extension Notification.Name {
    /// Posted when a word pack is turned on or off here, so sync sends it to the other devices.
    static let wordPacksChanged = Notification.Name("com.fnspeak.wordPacksChanged")
}
