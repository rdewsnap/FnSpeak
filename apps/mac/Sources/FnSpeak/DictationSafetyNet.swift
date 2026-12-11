// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// Makes sure a dictation is never lost. Its audio is kept from the moment
/// the recording stops until there's text for it; when that goes wrong, or
/// the app quits or crashes first, the user is asked whether to try again.
/// Meetings and voice notes aren't covered.
///
/// Main thread only. Files are written and read on a queue of their own, so
/// nothing waits for the disk.
final class DictationSafetyNet: NSObject {
    static let shared = DictationSafetyNet()

    /// A dictation being worked on.
    struct Kept {
        let id: String
        let audio: [Float]
        /// The user asked for this one to be tried again.
        var isRetry = false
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
        static let stillFailed = "Still didn't come through. It's in the FnSpeak menu for a day."
        static let noWords = "No words in that one"
        static let silent = "Didn't hear anything. Is your microphone on?"
        static let gone = "That one isn't there any more"
        static let nothingToPaste = "Nothing to paste yet"
        static let all = [failed, lastTime, useMenu, stillFailed, noWords, silent, gone, nothingToPaste]
    }

    // Set by the app.
    /// Ask whether to try again: the heading, and what Try again does.
    var ask: (String, @escaping () -> Void) -> Void = { _, _ in }
    var say: (Overlay.State) -> Void = { _ in }
    var showModels: (String) -> Void = { _ in }
    /// Run a kept dictation through the engine again.
    var run: (Kept) -> Void = { _ in }
    /// Nobody is dictating, so a question won't be in the way.
    var isFree: () -> Bool = { true }

    /// Dictations that can be tried again, newest first.
    private(set) var waiting: [KeptAudio.Item] = []
    var askAgainAfter: TimeInterval = 1

    /// Under this many samples (0.3 s) there's nothing to transcribe.
    private static let shortest = 4_800

    private var inProgress: Set<String> = []
    private let store: KeptAudio
    private let queue = DispatchQueue(label: "com.fnspeak.safetynet", qos: .utility)
    /// Audio that couldn't be written to disk. Only touched on `queue`.
    private var unsaved: [String: [Float]] = [:]
    private var sweeper: Timer?

    init(store: KeptAudio = KeptAudio()) {
        self.store = store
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
        // A short press with nothing in it is a slip of the finger.
        guard raw.allSatisfy(\.isWhitespace), seconds >= 3 else { return .cameThrough }
        return soundCheck.hasSuffix("silent") ? .silent : .nothingBack
    }

    // MARK: - A dictation

    /// Keep this recording until its text is there. Returns at once.
    func keep(_ audio: [Float]) -> Kept {
        let kept = Kept(id: KeptAudio.newId(), audio: audio)
        inProgress.insert(kept.id)
        queue.async {
            do {
                try self.store.keep(audio, id: kept.id)
            } catch {
                Log.error("Couldn't keep a dictation's audio on disk: \(error.localizedDescription)")
                self.unsaved[kept.id] = audio
            }
        }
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
        delete([kept.id])
    }

    func failed(_ kept: Kept, _ failure: Failure) {
        inProgress.remove(kept.id)
        let offer = Self.offer(after: failure, wasRetry: kept.isRetry)
        if offer == .noWords {
            delete([kept.id])
            return say(.message(Words.noWords))
        }
        let item = KeptAudio.Item(id: kept.id, date: KeptAudio.date(of: kept.id) ?? Date(), seconds: Double(kept.audio.count) / 16_000)
        waiting.insert(item, at: 0)
        tidy()
        Log.info("Kept a dictation that didn't come through (\(Int(item.seconds)) s)")
        switch offer {
        case .tryAgain: askWhenFree(item.id, Words.failed)
        case .models(let code): showModels(code)
        case .keptInMenu, .noWords: say(.error(Words.stillFailed))
        }
    }

    private func askWhenFree(_ id: String, _ heading: String) {
        guard let item = waiting.first(where: { $0.id == id }) else { return }
        guard isFree() else {
            DispatchQueue.main.asyncAfter(deadline: .now() + askAgainAfter) { [weak self] in self?.askWhenFree(id, heading) }
            return
        }
        ask(heading) { [weak self] in self?.tryAgain(item) }
    }

    func tryAgain(_ item: KeptAudio.Item) {
        guard let at = waiting.firstIndex(where: { $0.id == item.id }) else { return }
        guard isFree() else { return }
        waiting.remove(at: at)
        inProgress.insert(item.id)
        queue.async {
            let audio = self.unsaved[item.id] ?? self.store.audio(item.id)
            DispatchQueue.main.async {
                guard let audio else {
                    self.inProgress.remove(item.id)
                    return self.say(.message(Words.gone))
                }
                self.run(Kept(id: item.id, audio: audio, isRetry: true))
            }
        }
    }

    /// The speech model is here now, so one that needed it can go ahead.
    func modelsArrived() {
        if let item = waiting.first { askWhenFree(item.id, Words.lastTime) }
    }

    /// A retry that couldn't start after all.
    func putBack(_ kept: Kept) {
        inProgress.remove(kept.id)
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
        queue.async {
            self.store.sweep()
            let left = self.store.items()
            let fresh = self.store.takeUnoffered()
            DispatchQueue.main.async {
                self.waiting += left.filter { item in !self.waiting.contains { $0.id == item.id } }
                self.tidy()
                if let fresh { self.askWhenFree(fresh.id, Words.lastTime) }
            }
        }
        // The app can run for weeks; a day is still a day.
        let timer = Timer(timeInterval: 15 * 60, repeats: true) { [weak self] _ in self?.tidy() }
        timer.tolerance = 60
        RunLoop.main.add(timer, forMode: .common)
        sweeper = timer
    }

    /// The app is quitting, `audio` into a dictation if one was going.
    /// Waits until it's on disk.
    func quitting(with audio: [Float]) {
        if audio.count > Self.shortest { _ = keep(audio) }
        flush()
    }

    func flush() {
        queue.sync {}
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
        for item in waiting {
            let time = item.date.formatted(date: .omitted, time: .shortened)
            let entry = NSMenuItem(title: "Try again: \(time), \(max(1, Int(item.seconds))) seconds", action: #selector(tryFromMenu(_:)), keyEquivalent: "")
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
    static func run(engine: EngineController, overlay: Overlay, copyBar: CopyBar) {
        if let last = RecentDictations.shared.items.first { return paste(last.text, overlay, copyBar) }
        // Nothing since the app started: the history has the one before.
        engine.history(limit: 1) { entries in
            guard let text = entries.first?.text, !text.isEmpty else { return overlay.show(.message(DictationSafetyNet.Words.nothingToPaste)) }
            paste(text, overlay, copyBar)
        }
    }

    private static func paste(_ text: String, _ overlay: Overlay, _ copyBar: CopyBar) {
        // A menu that's just closed takes a moment to give the keys back.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
            let target = TextInserter.target()
            let delivery = TextInserter.delivery(started: .unknown, now: target, sameApp: false)
            guard delivery != .card else { return copyBar.show(text) }
            InsertionMemory.forget()
            TextInserter.insert(text, bundleId: NSWorkspace.shared.frontmostApplication?.bundleIdentifier)
            overlay.showPasted(copying: delivery == .pasteOfferingCopy ? text : nil)
        }
    }
}
