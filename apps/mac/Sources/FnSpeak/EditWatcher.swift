// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import ApplicationServices

/// After a dictation is inserted, keeps an eye on the field it went into. If
/// the user fixes a word, the inserted text and the edited version of that
/// region go to `onEdit` so the engine can learn the spelling.
///
/// Only the dictated region is compared, nothing is stored or logged, and
/// each dictation is reported at most once. Password fields and excluded
/// apps are never watched.
///
/// A chat box empties the moment the user presses Return, often within a
/// few seconds of fixing a word. So small fields are looked at twice a second,
/// and when the dictation vanishes the last edit that held still is taken
/// as the fix (see `EditTracker`).
///
/// Which field to watch is settled once, on the main thread, together with
/// whose it is. The looks at it ask another app, which may be busy or hung,
/// so they are made off the main thread and only ever at that field;
/// everything else here is main thread only.
final class EditWatcher {
    struct Edit {
        let inserted: String
        let edited: String
        /// From inserting the dictation to first seeing the fix.
        let secondsAfter: TimeInterval
        /// The dictation went in raw, with no cleanup.
        let raw: Bool
    }

    var onEdit: ((Edit) -> Void)?
    #if FNSPEAK_CAPTURE
    /// The watch ended with no fix reported. `gone`: the dictation left the
    /// field as it was (sent or deleted). For the developer build's capture.
    var onNoEdit: ((_ gone: Bool) -> Void)?
    #endif

    /// First settled look after the user has had a moment to fix things.
    private let firstCheck: TimeInterval = 8
    private let checkEvery: TimeInterval = 4
    private let giveUpAfter: TimeInterval = 120
    /// Fields up to this many UTF-16 units are read at every tick; bigger
    /// ones (documents) only at the settled looks.
    private let quickLookLimit = 20_000
    private let tickEvery: TimeInterval = 0.5

    /// How the field is read. Replaced in tests.
    struct Reader {
        var focused: () -> AXUIElement? = ContextReader.focusedTextElement
        var value: (AXUIElement) -> String? = ContextReader.value(of:)
        var caret: (AXUIElement) -> Int? = ContextReader.caret(in:)
        /// The element with the focus inside one app; no other is asked.
        var focusedIn: (pid_t) -> AXUIElement? = ContextReader.focusedElement(in:)
        /// The app in front.
        var front: () -> App? = { NSWorkspace.shared.frontmostApplication.map(App.init) }
        /// The app a process is. Nil for one that's gone, or only part of
        /// an app (a browser's page process).
        var app: (pid_t) -> App? = { pid in
            NSRunningApplication(processIdentifier: pid).flatMap { $0.activationPolicy == .prohibited ? nil : App($0) }
        }
        var isExcluded: (String) -> Bool = { Preferences.shared.excludedApps.contains($0) }
    }

    /// One run of an app: process ids are reused, so when it started counts.
    struct App: Equatable {
        let pid: pid_t
        let bundleId: String?
        var launched: Date?
    }

    /// The field a dictation went into.
    struct Target {
        let element: AXUIElement
        /// The app it belongs to.
        let owner: App
        /// The app in front, nearly always the same one; not when the field
        /// is in a panel that floats over it.
        let front: App
    }

    private let reader: Reader
    /// One look at a time, in the order asked for.
    private let looks = DispatchQueue(label: "com.fnspeak.edit-watcher", qos: .utility)

    private struct Watch {
        /// Tells a look that comes back whether it's still for this field.
        let id: Int
        let target: Target
        var tracker: EditTracker
        let insertedAt: Date
        let raw: Bool
        var lastCheck: Date
        var away = false
        /// A tick's look hasn't come back yet.
        var looking = false
        /// The last look is being made; nothing starts another.
        var closing = false
    }

    private struct Glance {
        let away: Bool
        /// The field's text, when it was wanted and small enough.
        let value: String?
        let at: Date
    }

    /// The last look counts only if the field was read this soon after it
    /// was asked for: later, the next dictation may already be in it.
    static let lastLookWithin: TimeInterval = 1

    private var watch: Watch?
    private var timer: Timer?
    /// Bumped by every `watch`, so a snapshot still pending for an earlier
    /// dictation stands down instead of starting a second timer.
    private var generation = 0
    private var activation: NSObjectProtocol?

    init(reader: Reader = Reader()) {
        self.reader = reader
        activation = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.check(final: false, force: true) }
    }

    deinit {
        if let activation { NSWorkspace.shared.notificationCenter.removeObserver(activation) }
    }

    /// Start watching `text`, which was just inserted into the focused field.
    /// `raw` says it went in without cleanup, so the swap to raw passes true.
    func watch(_ text: String, raw: Bool = false) {
        // A last look still out would report on the wrong dictation by now.
        if watch?.closing == true { watch = nil }
        stop()
        generation += 1
        let current = generation
        let needle = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return }
        let prefs = Preferences.shared
        let app = reader.front()
        let rawMode = raw || (prefs.runsOn != "cloud" && prefs.mode == "raw")
        // Pasting lands asynchronously; look once the app has caught up.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in
            guard let self, self.generation == current else { return }
            self.snapshot(needle, raw: rawMode, in: app)
        }
    }

    /// The user moved on (e.g. started another dictation): look one last
    /// time. `done` runs on the main thread once that look is over, at once
    /// if there's nothing to look at.
    func finish(_ done: (() -> Void)? = nil) {
        check(final: true, force: true, done: done)
    }

    /// The focused field and whose it is, if it's in `app`, where the
    /// dictation went, and may be read.
    private func target(in app: App?) -> Target? {
        guard let app, let front = reader.front(), front == app, !isExcluded(front) else { return nil }
        guard let element = reader.focused() else { return nil }
        let target = Target(element: element, owner: AXCalls.pid(of: element).flatMap(reader.app) ?? front, front: front)
        return mayRead(target) ? target : nil
    }

    /// Asked again whenever an answer comes back, since the list can change.
    private func mayRead(_ target: Target) -> Bool { !isExcluded(target.owner) && !isExcluded(target.front) }

    private func isExcluded(_ app: App) -> Bool { app.bundleId.map(reader.isExcluded) ?? false }

    /// The app the field is in hasn't quit, its process id reused.
    private func stillRunning(_ target: Target) -> Bool { reader.app(target.owner.pid) == target.owner }

    /// Run `read` where it can't hold up the main thread, then `use` what it
    /// found on the main thread. Accessibility answers for FnSpeak's own
    /// fields on the thread that asked, inside AppKit, so those are looked
    /// at on the main one. They can't hang.
    private func look<T>(at element: AXUIElement, _ read: @escaping (Reader) -> T, then use: @escaping (T) -> Void) {
        let reader = reader
        if AXCalls.pid(of: element) == getpid() { return use(read(reader)) }
        looks.async {
            let found = read(reader)
            DispatchQueue.main.async { use(found) }
        }
    }

    /// `app` is the one the dictation went into.
    func snapshot(_ needle: String, raw: Bool, in app: App?) {
        guard let target = target(in: app) else { return }
        let current = generation
        look(at: target.element) { reader -> Watch? in
            guard let value = reader.value(target.element) else { return nil }
            let field = value as NSString
            guard field.length < 200_000 else { return nil }
            // The occurrence ending nearest the caret is the one just inserted.
            let caret = min(reader.caret(target.element) ?? field.length, field.length)
            let found = field.range(of: needle, options: .backwards, range: NSRange(location: 0, length: caret))
            guard found.location != NSNotFound else { return nil }
            let now = Date()
            return Watch(
                id: current,
                target: target,
                tracker: EditTracker(original: Array(value.utf16), start: found.location, end: found.location + found.length),
                insertedAt: now,
                raw: raw,
                lastCheck: now
            )
        } then: { [weak self] found in
            guard let self, let found, self.generation == current else { return }
            // The app in front is checked too: a switch as the field was
            // being settled may have made it another app's.
            guard self.mayRead(target), self.stillRunning(target), self.reader.front() == target.front else { return }
            self.watch = found
            self.timer?.invalidate()
            self.timer = Timer.scheduledTimer(withTimeInterval: self.tickEvery, repeats: true) { [weak self] _ in self?.tick() }
        }
    }

    private func tick() {
        guard let w = watch else { return stop() }
        if Date().timeIntervalSince(w.insertedAt) >= giveUpAfter { return check(final: true, force: true) }
        // Still waiting on a slow app: one look at a time is enough.
        guard !w.looking, !w.closing else { return }
        guard mayRead(w.target) else { return stop() }
        let inFront = reader.front() == w.target.front
        watch?.looking = true
        let small = w.tracker.original.count <= quickLookLimit
        look(at: w.target.element) { reader -> Glance in
            let away = !inFront || reader.focusedIn(w.target.owner.pid).map { !CFEqual($0, w.target.element) } ?? true
            return Glance(away: away, value: !away && !w.away && small ? reader.value(w.target.element) : nil, at: Date())
        } then: { [weak self] seen in
            guard let self, self.watch?.id == w.id, self.watch?.closing == false else { return }
            self.watch?.looking = false
            guard self.mayRead(w.target) else { return self.stop() }
            guard self.stillRunning(w.target) else { return self.checked(nil, at: seen.at, force: true) }
            self.ticked(seen)
        }
    }

    private func ticked(_ seen: Glance) {
        guard var w = watch else { return }
        if seen.away != w.away {
            watch?.away = seen.away
            // Leaving the field is the natural end of a fix-up.
            if seen.away { check(final: false, force: true) }
            return
        }
        guard !seen.away else { return }
        let age = seen.at.timeIntervalSince(w.insertedAt)
        if let value = seen.value {
            let units = Array(value.utf16)
            if units.count <= quickLookLimit * 2 {
                let edit = w.tracker.look(units, at: age)
                watch = w
                if let edit { return report(edit, raw: w.raw) }
                if w.tracker.done { return stop() }
            }
        }
        if age >= firstCheck && Date().timeIntervalSince(w.lastCheck) >= checkEvery {
            check(final: false, force: false)
        }
    }

    /// Compare the field with what was inserted. Without `force`, only report
    /// an edit once it has held still between two looks, so a half-typed fix
    /// isn't mistaken for the finished one.
    private func check(final: Bool, force: Bool, done: (() -> Void)? = nil) {
        guard let w = watch, !w.closing else {
            done?()
            return
        }
        guard mayRead(w.target) else {
            stop()
            done?()
            return
        }
        if final {
            watch?.closing = true
            timer?.invalidate()
            timer = nil
        }
        let asked = Date()
        look(at: w.target.element) { reader -> (value: String?, at: Date) in
            func late() -> Bool { final && Date().timeIntervalSince(asked) > Self.lastLookWithin }
            let value = late() ? nil : reader.value(w.target.element)
            return (late() ? nil : value, Date())
        } then: { [weak self] seen in
            defer { done?() }
            // Anything but the last look gives way to it.
            guard let self, let now = self.watch, now.id == w.id, now.closing == final else { return }
            guard self.mayRead(w.target) else { return self.stop() }
            self.checked(self.stillRunning(w.target) ? seen.value : nil, at: seen.at, force: force)
            if final { self.stop() }
        }
    }

    private func checked(_ value: String?, at: Date, force: Bool) {
        guard var w = watch else { return }
        guard let value else {
            // The field went away (a sent message's box can be replaced):
            // the last edit that held still is still the fix.
            if let edit = w.tracker.lastStableEdit { report(edit, raw: w.raw) } else { stop() }
            return
        }
        w.lastCheck = Date()
        let now = Array(value.utf16)
        let age = at.timeIntervalSince(w.insertedAt)
        let edit = force ? w.tracker.final(now, at: age) : w.tracker.settled(now, at: age)
        watch = w
        if let edit { report(edit, raw: w.raw) } else if w.tracker.done { stop() }
    }

    private func report(_ edit: EditTracker.Edit, raw: Bool) {
        #if FNSPEAK_CAPTURE
        watch = nil
        #endif
        stop()
        onEdit?(Edit(inserted: edit.inserted, edited: edit.edited, secondsAfter: edit.secondsAfter, raw: raw))
    }

    private func stop() {
        #if FNSPEAK_CAPTURE
        if let w = watch { onNoEdit?(w.tracker.done) }
        #endif
        timer?.invalidate()
        timer = nil
        watch = nil
    }
}

extension EditWatcher.App {
    init(_ running: NSRunningApplication) {
        self.init(pid: running.processIdentifier, bundleId: running.bundleIdentifier, launched: running.launchDate)
    }
}
