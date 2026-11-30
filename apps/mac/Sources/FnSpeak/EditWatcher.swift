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

    private struct Watch {
        let element: AXUIElement
        var tracker: EditTracker
        let insertedAt: Date
        let raw: Bool
        var lastCheck: Date
        var away = false
    }

    private var watch: Watch?
    private var timer: Timer?
    /// Bumped by every `watch`, so a snapshot still pending for an earlier
    /// dictation stands down instead of starting a second timer.
    private var generation = 0
    private var activation: NSObjectProtocol?

    init() {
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
        stop()
        generation += 1
        let current = generation
        let needle = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return }
        let prefs = Preferences.shared
        let rawMode = raw || (prefs.runsOn != "cloud" && prefs.mode == "raw")
        // Pasting lands asynchronously; look once the app has caught up.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in
            guard let self, self.generation == current else { return }
            self.snapshot(needle, raw: rawMode)
        }
    }

    /// The user moved on (e.g. started another dictation): look one last time.
    func finish() {
        check(final: true, force: true)
    }

    private func snapshot(_ needle: String, raw: Bool) {
        if let app = NSWorkspace.shared.frontmostApplication?.bundleIdentifier, Preferences.shared.excludedApps.contains(app) { return }
        guard let element = ContextReader.focusedTextElement(), let value = ContextReader.value(of: element) else { return }
        let field = value as NSString
        guard field.length < 200_000 else { return }
        // The occurrence ending nearest the caret is the one just inserted.
        let caret = min(ContextReader.caret(in: element) ?? field.length, field.length)
        let found = field.range(of: needle, options: .backwards, range: NSRange(location: 0, length: caret))
        guard found.location != NSNotFound else { return }

        let now = Date()
        watch = Watch(
            element: element,
            tracker: EditTracker(original: Array(value.utf16), start: found.location, end: found.location + found.length),
            insertedAt: now,
            raw: raw,
            lastCheck: now
        )
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: tickEvery, repeats: true) { [weak self] _ in self?.tick() }
    }

    private func tick() {
        guard var w = watch else { return stop() }
        let age = Date().timeIntervalSince(w.insertedAt)
        if age >= giveUpAfter { return check(final: true, force: true) }
        let focused = ContextReader.focusedTextElement()
        let away = focused.map { !CFEqual($0, w.element) } ?? true
        if away != w.away {
            watch?.away = away
            // Leaving the field is the natural end of a fix-up.
            if away { check(final: false, force: true) }
            return
        }
        guard !away else { return }
        if w.tracker.original.count <= quickLookLimit, let value = ContextReader.value(of: w.element) {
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
    private func check(final: Bool, force: Bool) {
        guard var w = watch else { return }
        defer { if final { stop() } }
        guard let value = ContextReader.value(of: w.element) else {
            // The field went away (a sent message's box can be replaced):
            // the last edit that held still is still the fix.
            if let edit = w.tracker.lastStableEdit { report(edit, raw: w.raw) } else { stop() }
            return
        }
        w.lastCheck = Date()
        let now = Array(value.utf16)
        let age = Date().timeIntervalSince(w.insertedAt)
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
