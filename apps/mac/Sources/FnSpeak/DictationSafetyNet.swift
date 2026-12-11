// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Makes sure a dictation is never lost. Its audio is kept from the moment
/// the recording stops until there's text for it; when that goes wrong, or
/// the app quits or crashes first, the user is asked whether to try again.
/// Meetings and voice notes aren't covered, nor is anything said around a
/// password, in an excluded app or during a meeting: see `Surroundings`.
///
/// One that's tried again is never typed. By then the user is somewhere
/// else, so its text goes on the card for them to paste. It leaves the live
/// dictation alone: all it knows of that is `isFree`.
///
/// Main thread only. Files are written and read on a queue of their own, so
/// nothing waits for the disk.
final class DictationSafetyNet: NSObject {
    static let shared = DictationSafetyNet()

    /// A dictation being worked on.
    struct Kept {
        let id: String
        let audio: [Float]
        let origin: KeptAudio.Origin
        /// The user asked for this one to be tried again.
        var isRetry = false
    }

    /// What's around a dictation that could make its audio sensitive. Looked
    /// at when it starts and again when it ends. Passwords aren't looked for
    /// here: the app decides that once for the whole dictation
    /// (`Context.secure`, see `PrivateDictation`) and says so.
    struct Surroundings: Equatable {
        /// An app is keeping what's typed to itself, as password boxes do.
        var secureInput = false
        var passwordField = false
        var excludedApp = false
        /// A meeting has the microphone, and other people are in the room.
        var meetingMic = false

        var isPrivate: Bool { secureInput || passwordField || excludedApp || meetingMic }

        static func now() -> Surroundings {
            let front = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
            return Surroundings(excludedApp: front.map(Preferences.shared.excludedApps.contains) ?? false,
                                meetingMic: AudioRecorder.lender != nil)
        }
    }

    /// What the engine made of one tried again.
    struct Heard {
        let raw: String
        let soundCheck: String
        /// The finished text, and as it would have been typed.
        let text: String
        let insert: String
    }

    enum Failure: Equatable {
        /// The engine hadn't loaded.
        case notReady
        case failed
        /// `FnSpeakError.NeedsSpeechModel` and its code.
        case needsModel(String)
        /// Talking was heard, and no words came of it.
        case nothingBack
    }

    enum Offer: Equatable {
        case tryAgain
        /// Only the models or the account can fix it; the code says which.
        case models(String)
        case keptInMenu
        case noWords
    }

    enum Outcome { case cameThrough, nothingBack, silent }

    enum Words {
        static let failed = "That one didn't come through"
        static let lastTime = "Your last dictation didn't come through"
        static let useMenu = "That one didn't come through. Try again from the FnSpeak menu."
        static let stillFailed = "Still didn't come through. It's in the FnSpeak menu."
        static let noWords = "No words in that one. It's still in the FnSpeak menu."
        static let silent = "Didn't hear anything. Is your microphone on?"
        static let gone = "That one isn't there any more"
        static let nothingToPaste = "Nothing to paste yet"
        /// Over the text of one tried again, on the card.
        static let card = "Copied. Paste it where you want it."
        static let all = [failed, lastTime, useMenu, stillFailed, noWords, silent, gone, nothingToPaste, card]
    }

    // Set by the app.
    /// Ask whether to try again: the heading, and what Try again does.
    var ask: (String, @escaping () -> Void) -> Void = { _, _ in }
    var say: (Overlay.State) -> Void = { _ in }
    var showModels: (String) -> Void = { _ in }
    /// Run a kept dictation through the engine again.
    var run: (Kept) -> Void = { _ in }
    /// Put the text of one tried again on the card.
    var showText: (String) -> Void = { _ in }
    /// Add it to the recent dictations.
    var remember: (String) -> Void = { _ in }
    var surroundings: () -> Surroundings = Surroundings.now
    /// Nobody is dictating, so a question won't be in the way.
    var isFree: () -> Bool = { true }

    /// Dictations that can be tried again, newest first.
    private(set) var waiting: [KeptAudio.Item] = []
    var askAgainAfter: TimeInterval = 1

    /// An empty result from less than this is a slip of the finger.
    private static let shortestLost: Double = 1
    /// Under this many samples (0.3 s) there's nothing to transcribe.
    private static let shortest = 4_800

    private var inProgress: Set<String> = []
    /// The user has been asked about these, and isn't asked again.
    private var asked: Set<String> = []
    /// The recording going on now: whether it may be kept, and how it's made.
    private var recording: (isPrivate: Bool, origin: KeptAudio.Origin)?
    /// Not on disk yet, so success can call it off.
    private var writes: [String: DispatchWorkItem] = [:]
    private let store: KeptAudio
    private let queue: DispatchQueue
    /// Audio that couldn't be written to disk. Only touched on `queue`.
    private var unsaved: [String: Kept] = [:]
    private var sweeper: Timer?

    init(store: KeptAudio = KeptAudio(), queue: DispatchQueue = DispatchQueue(label: "com.fnspeak.safetynet", qos: .utility)) {
        self.store = store
        self.queue = queue
    }

    // MARK: - Rules

    static func failure(for error: Error) -> Failure {
        if case FnSpeakError.NeedsSpeechModel(let code) = error { return .needsModel(code) }
        return .failed
    }

    static func offer(after failure: Failure, wasRetry: Bool) -> Offer {
        switch failure {
        case .needsModel(let code) where wasRetry || OfflineModels.lasts(code) || code == OfflineModels.noCloudCode: return .models(code)
        case .nothingBack where wasRetry: return .noWords
        default: return wasRetry ? .keptInMenu : .tryAgain
        }
    }

    /// What a dictation the engine finished came to. `soundCheck` is the
    /// core's, which ends by saying whether there was anything to hear.
    static func outcome(raw: String, soundCheck: String, seconds: Double) -> Outcome {
        guard raw.allSatisfy(\.isWhitespace), seconds >= shortestLost else { return .cameThrough }
        guard soundCheck.hasSuffix("silent") else { return .nothingBack }
        // A short silence isn't worth a word about the microphone.
        return seconds >= 3 ? .silent : .cameThrough
    }

    /// Where one tried again is transcribed for: nowhere in particular, in
    /// the style of the app it was made in. Nothing of what's on screen now.
    static func neutralContext(_ origin: KeptAudio.Origin) -> Context {
        let appId = origin.appId ?? ""
        return Context(appId: appId, appName: "", windowTitle: "", url: nil, textBefore: "",
                       style: Preferences.shared.writingStyle(forApp: appId))
    }

    // MARK: - A dictation

    /// A recording has begun. `secure`: it's near a password.
    func dictationStarted(_ origin: KeptAudio.Origin, secure: Bool = false) {
        recording = (secure || surroundings().isPrivate, origin)
    }

    /// The recording going on turned out to be near a password.
    func dictationIsPrivate() {
        recording?.isPrivate = true
    }

    /// A recording thought private at the start (an app slow to answer)
    /// turned out not to be: kept like any other, unless what's around it is
    /// private.
    func dictationIsOrdinary() {
        recording?.isPrivate = surroundings().isPrivate
    }

    /// Keep the recording that's just ended until its text is there. Nil
    /// when it mustn't be kept. Looks at what has focus, so call it once the
    /// transcription is under way.
    func keep(_ audio: [Float]) -> Kept? {
        guard let recording else { return nil }
        self.recording = nil
        guard !recording.isPrivate, !surroundings().isPrivate else { return nil }
        let kept = Kept(id: KeptAudio.newId(), audio: audio, origin: recording.origin)
        inProgress.insert(kept.id)
        let write = DispatchWorkItem {
            do {
                try self.store.keep(audio, id: kept.id, origin: kept.origin)
            } catch {
                Log.error("Couldn't keep a dictation's audio on disk: \(error.localizedDescription)")
                self.unsaved[kept.id] = kept
            }
        }
        writes[kept.id] = write
        queue.async(execute: write)
        return kept
    }

    /// The engine finished. False when there's no text because something
    /// went wrong, which the user has then been told.
    func finished(_ kept: Kept, raw: String, soundCheck: String) -> Bool {
        switch Self.outcome(raw: raw, soundCheck: soundCheck, seconds: Double(kept.audio.count) / 16_000) {
        case .cameThrough:
            cameThrough(kept)
            return true
        case .silent:
            cameThrough(kept)
            say(.message(Words.silent))
            return false
        case .nothingBack:
            failed(kept, .nothingBack)
            return false
        }
    }

    func cameThrough(_ kept: Kept) {
        inProgress.remove(kept.id)
        // Too late if it's begun, but then the delete comes after it.
        writes.removeValue(forKey: kept.id)?.cancel()
        delete([kept.id])
    }

    func failed(_ kept: Kept, _ failure: Failure) {
        putBack(kept)
        guard let item = waiting.first(where: { $0.id == kept.id }) else {
            // Its day is up.
            return whenFree { [weak self] in self?.say(.error(Words.failed)) }
        }
        Log.info("Kept a dictation that didn't come through (\(Int(item.seconds)) s)")
        if kept.isRetry { noteAsked(item.id) }
        switch Self.offer(after: failure, wasRetry: kept.isRetry) {
        case .tryAgain: askWhenFree(item.id, Words.failed)
        case .models(let code): whenFree { [weak self] in self?.showModels(code) }
        case .keptInMenu: whenFree { [weak self] in self?.say(.error(Words.stillFailed)) }
        case .noWords: whenFree { [weak self] in self?.say(.message(Words.noWords)) }
        }
    }

    /// Do this now, or once a dictation that's going on is over and done with.
    private func whenFree(_ work: @escaping () -> Void) {
        guard !isFree() else { return work() }
        // Free twice in a row: one that's just been typed may still be
        // using the clipboard.
        after { [weak self] in
            guard let self else { return }
            guard self.isFree() else { return self.whenFree(work) }
            self.after { [weak self] in self?.whenFree(work) }
        }
    }

    private func after(_ work: @escaping () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + askAgainAfter, execute: work)
    }

    /// Ask about this one, once ever.
    private func askWhenFree(_ id: String, _ heading: String) {
        whenFree { [weak self] in
            guard let self, !self.asked.contains(id), let item = self.waiting.first(where: { $0.id == id }) else { return }
            self.noteAsked(id)
            self.ask(heading) { [weak self] in self?.tryAgain(item) }
        }
    }

    private func noteAsked(_ id: String) {
        asked.insert(id)
        queue.async { self.store.markOffered(id) }
    }

    /// Does nothing while a dictation is going on; it can be asked for again.
    func tryAgain(_ item: KeptAudio.Item) {
        tidy()
        guard isFree(), let at = waiting.firstIndex(where: { $0.id == item.id }) else { return }
        waiting.remove(at: at)
        inProgress.insert(item.id)
        queue.async {
            var kept = self.unsaved[item.id] ?? self.store.read(item.id).map { Kept(id: item.id, audio: $0.audio, origin: $0.origin) }
            kept?.isRetry = true
            if kept == nil { self.store.remove(item.id) }
            DispatchQueue.main.async { [kept] in
                guard let kept else {
                    self.inProgress.remove(item.id)
                    return self.whenFree { [weak self] in self?.say(.message(Words.gone)) }
                }
                guard self.isFree() else { return self.putBack(kept) }
                self.run(kept)
            }
        }
    }

    /// The engine is done with one tried again.
    func retried(_ kept: Kept, _ result: Result<Heard, Error>) {
        switch result {
        case .failure(let error):
            failed(kept, Self.failure(for: error))
        case .success(let heard):
            switch Self.outcome(raw: heard.raw, soundCheck: heard.soundCheck, seconds: Double(kept.audio.count) / 16_000) {
            case .nothingBack:
                failed(kept, .nothingBack)
            case .silent:
                cameThrough(kept)
                whenFree { [weak self] in self?.say(.message(Words.silent)) }
            case .cameThrough:
                cameThrough(kept)
                let text = heard.insert.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { return whenFree { [weak self] in self?.say(.hidden) } }
                remember(heard.text)
                whenFree { [weak self] in self?.showText(text) }
            }
        }
    }

    /// The speech model is here now, so one that needed it can go ahead.
    func modelsArrived() {
        if let item = waiting.first(where: { !asked.contains($0.id) }) { askWhenFree(item.id, Words.lastTime) }
    }

    /// No longer being worked on, and there's still no text for it: it waits
    /// to be tried again, unless its day is up.
    func putBack(_ kept: Kept) {
        inProgress.remove(kept.id)
        writes[kept.id] = nil
        waiting.append(.init(id: kept.id, date: KeptAudio.date(of: kept.id) ?? Date(), seconds: Double(kept.audio.count) / 16_000))
        tidy()
    }

    func discardAll() {
        waiting = []
        let busy = inProgress
        queue.async {
            for item in self.store.items() where !busy.contains(item.id) { self.store.remove(item.id) }
            self.unsaved = self.unsaved.filter { busy.contains($0.key) }
        }
    }

    // MARK: - The app's life

    /// At launch: clear out what's too old, and ask about one left over from
    /// a crash or a quit.
    func start() {
        let busy = inProgress
        queue.async {
            self.store.sweep(sparing: busy)
            let left = self.store.items()
            let fresh = self.store.takeUnoffered()
            DispatchQueue.main.async {
                self.waiting += left.filter { item in !self.inProgress.contains(item.id) && !self.waiting.contains { $0.id == item.id } }
                self.asked.formUnion(left.map(\.id).filter { $0 != fresh?.id })
                self.tidy()
                if let fresh { self.askWhenFree(fresh.id, Words.lastTime) }
            }
        }
        // The app can run for weeks; a day is still a day.
        let timer = Timer(timeInterval: 15 * 60, repeats: true) { [weak self] _ in self?.sweep() }
        timer.tolerance = 60
        RunLoop.main.add(timer, forMode: .common)
        sweeper = timer
    }

    /// The app is quitting, with `audio` recorded so far if a dictation was going.
    /// Waits until it's on disk.
    func quitting(with audio: [Float]) {
        if audio.count > Self.shortest { _ = keep(audio) }
        flush()
    }

    func flush() {
        queue.sync {}
    }

    /// `tidy`, and whatever is on disk that the app doesn't know about.
    private func sweep() {
        tidy()
        let busy = inProgress
        queue.async { self.store.sweep(sparing: busy) }
    }

    private func tidy() {
        let allowed = KeptAudio.allowed(waiting)
        let gone = waiting.map(\.id).filter { id in !allowed.contains { $0.id == id } }
        waiting = allowed
        delete(gone)
    }

    private func delete(_ ids: [String]) {
        guard !ids.isEmpty else { return }
        queue.async {
            for id in ids {
                self.store.remove(id)
                self.unsaved[id] = nil
            }
        }
    }

    // MARK: - Menu

    func addMenuItems(to menu: NSMenu) {
        tidy()
        guard !waiting.isEmpty else { return }
        let parent = NSMenuItem(title: "Didn't come through", action: nil, keyEquivalent: "")
        parent.image = NSImage(systemSymbolName: "arrow.clockwise", accessibilityDescription: nil)
        let submenu = NSMenu()
        // Greyed out while a dictation is going on.
        let action = isFree() ? #selector(tryFromMenu(_:)) : nil
        for item in waiting {
            let time = item.date.formatted(date: .omitted, time: .shortened)
            let entry = NSMenuItem(title: "Try again: \(time), \(max(1, Int(item.seconds))) seconds", action: action, keyEquivalent: "")
            entry.target = self
            entry.representedObject = item.id
            submenu.addItem(entry)
        }
        submenu.addItem(.separator())
        let discard = NSMenuItem(title: "Discard", action: #selector(discardFromMenu), keyEquivalent: "")
        discard.target = self
        submenu.addItem(discard)
        parent.submenu = submenu
        menu.addItem(parent)
    }

    @objc private func tryFromMenu(_ sender: NSMenuItem) {
        guard let item = waiting.first(where: { $0.id == sender.representedObject as? String }) else { return }
        tryAgain(item)
    }

    @objc private func discardFromMenu() {
        discardAll()
    }
}

/// Types the last dictation again, for when it went somewhere it shouldn't have.
enum PasteLast {
    /// Where the text may go.
    enum Destination: Equatable {
        /// Whatever app is in front: the menu bar item, which leaves it there.
        case frontmost
        /// Only this app, and only into a text field it has focused. Nil:
        /// no app to go back to, so the text goes on the card.
        case only(pid_t?)
    }

    static func run(engine: EngineController, overlay: Overlay, copyBar: CopyBar, into destination: Destination = .frontmost) {
        if let last = RecentDictations.shared.items.first { return paste(last.text, overlay, copyBar, destination) }
        // Nothing since the app started: the history has the one before.
        engine.history(limit: 1) { entries in
            guard let text = entries.first?.text, !text.isEmpty else { return overlay.show(.message(DictationSafetyNet.Words.nothingToPaste)) }
            paste(text, overlay, copyBar, destination)
        }
    }

    /// How to deliver it, decided at the moment of pasting. With `.only`,
    /// anything but that app in front with a text field focused (FnSpeak
    /// itself, another app the user switched to) gets the card instead.
    static func delivery(to destination: Destination, target: TextInserter.Target, frontmost: pid_t?, own: pid_t) -> TextInserter.Delivery {
        switch destination {
        case .frontmost:
            return TextInserter.delivery(started: .unknown, now: target, sameApp: false)
        case .only(let pid):
            guard let pid, pid != own, frontmost == pid, target == .field else { return .card }
            return .paste
        }
    }

    private static func paste(_ text: String, _ overlay: Overlay, _ copyBar: CopyBar, _ destination: Destination) {
        // A menu that's just closed takes a moment to give the keys back.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
            let target = TextInserter.target()
            let delivery = Self.delivery(to: destination, target: target,
                                         frontmost: NSWorkspace.shared.frontmostApplication?.processIdentifier,
                                         own: ProcessInfo.processInfo.processIdentifier)
            guard delivery != .card else { return copyBar.show(text) }
            InsertionMemory.forget()
            TextInserter.insert(text, bundleId: NSWorkspace.shared.frontmostApplication?.bundleIdentifier)
            overlay.showPasted(copying: delivery == .pasteOfferingCopy ? text : nil)
        }
    }
}
