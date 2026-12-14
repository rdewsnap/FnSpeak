// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import AppKit
import ApplicationServices
import Combine

/// The developer build's capture of each dictation: audio, the text at
/// every step, how cleanup went, and what the user changed by hand. Fed by
/// a few hooks in `AppDelegate`; everything is written on a serial queue to
/// `CaptureStore`. See docs/build-flavors.md.
final class CaptureController {
    /// The running controller, for the settings page.
    private(set) static weak var shared: CaptureController?

    /// Shows a short message on the pill.
    private let notify: (String) -> Void
    private let settings: CaptureSettings
    private let store: CaptureStore
    private let queue = DispatchQueue(label: "com.fnspeak.capture", qos: .utility)
    private let hotkeys = CaptureHotkeys()
    /// Its own copy of the correction watcher, which runs whether or not
    /// learning from corrections is on and sees the same looks: a fix that
    /// held still before the dictation left the field (fix, then Return)
    /// counts as the edit.
    private let watcher = EditWatcher()
    private var purgeTimer: Timer?
    private var retentionWatch: AnyCancellable?

    /// What was noted when the dictation being recorded started, if it's captured.
    private struct Pending {
        let field: CaptureRecord.Field
        let styleSource: String
    }
    private var pending: Pending?

    /// The last captured dictation, for flags, notes and the edit.
    private struct Last {
        let id: String
        let day: String
        let appId: String
        /// What was typed into the field.
        var inserted: String
    }
    private var last: Last?
    /// The dictation the watcher is looking at, so what it reports after
    /// the next one has started still lands on the right record.
    private var watched: Last?

    init(store: CaptureStore = CaptureStore(), settings: CaptureSettings = .shared, notify: @escaping (String) -> Void) {
        self.store = store
        self.settings = settings
        self.notify = notify
        watcher.onEdit = { [weak self] edit in self?.noteEdit(before: edit.inserted, after: edit.edited, secondsAfter: edit.secondsAfter) }
        watcher.onNoEdit = { [weak self] gone in self?.noteNoEdit(gone: gone) }
        hotkeys.onPress = { [weak self] key in
            switch key {
            case .good: self?.flag("good")
            case .bad: self?.flag("bad")
            case .note: self?.askForNote()
            }
        }
        Self.shared = self
    }

    func start() {
        // The flag hotkeys are the owner's; a tester's Mac keeps its keys.
        if !BuildFlavor.isTester { hotkeys.register() }
        purge()
        let timer = Timer(timeInterval: 6 * 3600, repeats: true) { [weak self] _ in self?.purge() }
        timer.tolerance = 600
        RunLoop.main.add(timer, forMode: .common)
        purgeTimer = timer
        // A shorter limit applies straight away.
        retentionWatch = settings.$retentionDays.dropFirst().removeDuplicates()
            .debounce(for: .seconds(1), scheduler: RunLoop.main)
            .sink { [weak self] _ in self?.purge() }
        Log.info("\(BuildFlavor.isTester ? "Tester" : "Developer") build \(BuildFlavor.commit): capture is \(settings.paused ? "paused" : "on")")
    }

    private func purge() {
        let days = settings.retentionDays
        queue.async { [store] in
            let removed = store.purge(keepDays: days)
            if removed > 0 { Log.info("Capture: removed \(removed) day(s) past the \(days)-day limit") }
        }
    }

    // MARK: - Hooks from AppDelegate

    /// A dictation is starting with `context`. Decides whether it's captured.
    func dictationStarting(context: Context) {
        let skip = skipNow(appId: context.appId, privateInput: context.secure)
        let before = watched?.id
        // The user moved on from the last one: look at it one more time.
        watcher.finish { [weak self] in
            // Skipping this one: no more field looks land on an older dictation.
            if let self, skip != nil, self.watched?.id == before { self.watched = nil }
        }
        pending = nil
        if let skip {
            if skip != .paused, skip != .secureInput { Log.debug("Capture: skipped (\(skip.rawValue))") }
            // Nor do flags and notes, nor a pass still running from before.
            last = nil
            captureSkip()
            return
        }
        captureReset()
        pending = Pending(field: Self.readField(), styleSource: context.style == nil ? "auto" : "picked")
    }

    /// The dictation going on turned private while recording: nothing of
    /// it is captured.
    func dictationTurnedPrivate() {
        pending = nil
        last = nil
        captureSkip()
    }

    /// The dictation finished. `released` is when the key came up.
    func dictationFinished(_ d: Dictation, audio: [Float], context: Context, released: Date) {
        let details = captureTakeDetails()
        guard let pending else { return }
        self.pending = nil
        // Checked again: focus can move into a password field or another app
        // while talking, and capture can be paused meanwhile.
        if let skip = skipNow(appId: context.appId, privateInput: context.secure) ?? skipNow(appId: Self.readFrontmostApp() ?? context.appId) {
            if skip != .paused, skip != .secureInput { Log.debug("Capture: dropped at the end (\(skip.rawValue))") }
            last = nil
            return
        }
        let now = Date()
        let id = CaptureRules.newId(at: now)
        let day = CaptureRules.dayName(now)
        var record = baseRecord(id: id, at: now, audio: audio, context: context, pending: pending)
        let (outcome, reason) = CaptureRules.cleanupOutcome(mode: EngineController.name(of: d.mode), cleaner: d.cleaner,
                                                            skipped: d.skippedCleanup, fallbackReason: d.fallbackReason)
        // Only the details of this dictation: a phone dictation could have come in between.
        let own = details.flatMap { $0.raw == d.raw ? $0 : nil }
        let turns = own?.cleanupTurns.map { CaptureRecord.ModelTurn(cleaner: $0.cleaner, input: $0.input, answer: $0.answer, error: $0.error, ms: Int($0.ms)) } ?? []
        record.app.families = own?.appFamilies ?? []
        record.cleanupMode = EngineController.name(of: d.mode)
        record.text = CaptureRecord.Text(
            raw: d.raw,
            pieces: own?.passes.map { CaptureRecord.Piece(kind: $0.kind, samples: Int($0.samples), text: $0.text, error: $0.error) } ?? [],
            filtered: own?.filtered,
            // Cleaned in parts while talking, each turn has only a piece:
            // none of them is the input or answer for the whole dictation.
            modelInput: d.partsReused == 0 ? turns.last?.input : nil,
            modelAnswer: d.partsReused == 0 ? turns.last(where: { $0.answer != nil })?.answer : nil,
            modelTurns: turns,
            final: d.text,
            inserted: d.insert)
        record.cleanup = CaptureRecord.Cleanup(outcome: outcome, reason: reason, cleaner: d.cleaner, cloudFallback: d.cloudFallback,
                                               partsReused: Int(d.partsReused), expandedSnippets: Int(d.expandedSnippets), skipped: d.skippedCleanup)
        record.timings = CaptureRecord.Timings(sttMs: Int(d.sttMs), sttLiveMs: Int(d.sttLiveMs), cleanupMs: Int(d.cleanupMs),
                                               totalMs: Int(d.totalMs), releaseToTextMs: Int(now.timeIntervalSince(released) * 1000))
        last = Last(id: id, day: day, appId: context.appId, inserted: d.insert)
        save(record, audio: audio, day: day)
    }

    /// Why a dictation into `appId`, with what has focus now, isn't captured.
    private func skipNow(appId: String, privateInput: Bool = false) -> CaptureRules.Skip? {
        let focused = Self.readFocusedRoles()
        return CaptureRules.skip(appId: appId, focusedRole: focused.role, focusedSubrole: focused.subrole,
                                 paused: settings.paused, excludedFromDictation: Preferences.shared.excludedApps,
                                 excludedFromCapture: settings.excludedApps, privateInput: privateInput || Self.readSecureInput())
    }

    func dictationFailed(_ error: Error, audio: [Float], context: Context) {
        _ = captureTakeDetails()
        guard let pending else { return }
        self.pending = nil
        if skipNow(appId: context.appId, privateInput: context.secure) != nil {
            last = nil
            return
        }
        let now = Date()
        let id = CaptureRules.newId(at: now)
        let day = CaptureRules.dayName(now)
        var record = baseRecord(id: id, at: now, audio: audio, context: context, pending: pending)
        record.delivery = "failed"
        record.error = error.localizedDescription
        last = Last(id: id, day: day, appId: context.appId, inserted: "")
        save(record, audio: audio, day: day)
    }

    /// The last captured dictation was typed into the focused field as
    /// `text`, after deleting `deleteBefore` characters (the full stop a
    /// carried-on dictation turns into a comma). `delivery` is `pasted` or
    /// `paste_offering_copy`.
    func dictationTyped(_ text: String, deleteBefore: Int, delivery: String) {
        guard var current = last else { return }
        current.inserted = text
        last = current
        watched = current
        update(current) {
            $0.delivery = delivery
            $0.text.typed = text
            $0.deleteBefore = deleteBefore
            $0.carriedOn = deleteBefore > 0
        }
        watcher.watch(text)
    }

    /// The last captured dictation went somewhere other than a field:
    /// `notes` (the notes bar) or `card` (nowhere to paste: the copy card).
    func dictationDelivered(_ delivery: String) {
        guard let current = last else { return }
        update(current) { $0.delivery = delivery }
    }

    private func baseRecord(id: String, at date: Date, audio: [Float], context: Context, pending: Pending) -> CaptureRecord {
        let prefs = Preferences.shared
        return CaptureRecord(
            id: id, createdAt: date, audio: nil, audioMs: audio.count * 1000 / 16_000,
            app: .init(bundleId: context.appId),
            style: context.style.map(Self.styleName) ?? captureStyleFor(appId: context.appId, url: context.url),
            styleSource: pending.styleSource,
            cleanupMode: prefs.mode,
            runsOn: prefs.usesCloud ? "cloud" : "mac",
            build: .init(version: AppInfo.version, build: AppInfo.build, commit: BuildFlavor.commit, flavor: BuildFlavor.name),
            field: pending.field,
            text: .init(raw: "", final: "", inserted: ""),
            cleanup: .init(outcome: "failed", reason: nil, cleaner: nil, cloudFallback: nil, partsReused: 0, expandedSnippets: 0, skipped: false),
            timings: .init(sttMs: 0, sttLiveMs: 0, cleanupMs: 0, totalMs: 0, releaseToTextMs: 0),
            delivery: "not_typed",
            screenNames: context.screenNames.count)
    }

    private func save(_ record: CaptureRecord, audio: [Float], day: String) {
        queue.async { [store] in
            var record = record
            do {
                record.audio = try store.saveAudio(audio, id: record.id, day: day)
            } catch {
                Log.error("Capture: couldn't save the audio: \(error.localizedDescription)")
            }
            do {
                try store.append(record, day: day)
            } catch {
                Log.error("Capture: couldn't save the dictation: \(error.localizedDescription)")
            }
        }
    }

    private func update(_ target: Last, _ change: @escaping (inout CaptureRecord) -> Void) {
        queue.async { [store] in
            do {
                try store.update(id: target.id, day: target.day, change)
            } catch {
                Log.error("Capture: couldn't update a dictation: \(error.localizedDescription)")
            }
        }
    }

    /// Blocks until everything handed to the store so far is written. For tests.
    func waitForWrites() {
        queue.sync {}
    }

    // MARK: - Manual edits

    /// The watcher's verdict: the dictated region as typed and as fixed.
    /// Internal so tests can feed it.
    func noteEdit(before: String, after: String, secondsAfter: TimeInterval) {
        guard let current = watched, stillWatching(current) else { return }
        watched = nil
        let edit = CaptureRules.edit(inserted: current.inserted, before: before, after: after, secondsAfter: secondsAfter, at: Date())
        update(current) { $0.edit = edit }
    }

    /// The watch ended with no fix. `gone`: the dictation left the field as
    /// typed (sent or deleted). Internal so tests can feed it.
    func noteNoEdit(gone: Bool) {
        guard let current = watched, stillWatching(current) else { return }
        watched = nil
        let edit = CaptureRules.noEdit(inserted: current.inserted, gone: gone, at: Date())
        update(current) { $0.edit = edit }
    }

    /// Paused, or the app excluded, since it was typed: nothing more is noted.
    private func stillWatching(_ target: Last) -> Bool {
        !settings.paused && !settings.excludedApps.contains(target.appId) && !Preferences.shared.excludedApps.contains(target.appId)
    }

    // MARK: - Flags and notes

    func flag(_ value: String) {
        guard let current = last else { return notify("Nothing captured to flag yet") }
        update(current) { $0.flag = value }
        notify(value == "good" ? "Marked the last dictation good" : "Marked the last dictation bad")
    }

    func askForNote() {
        guard let current = last else { return notify("Nothing captured to add a note to") }
        let previous = NSWorkspace.shared.frontmostApplication
        let alert = NSAlert()
        alert.messageText = "Note on the last dictation"
        alert.informativeText = "A few words on what went wrong or right. Saved with the capture on this Mac."
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        field.placeholderString = "e.g. dropped the second sentence"
        alert.accessoryView = field
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")
        alert.window.initialFirstResponder = field
        NSApp.activate(ignoringOtherApps: true)
        let answer = alert.runModal()
        previous?.activate()
        let note = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard answer == .alertFirstButtonReturn, !note.isEmpty else { return }
        update(current) { $0.note = String(note.prefix(500)) }
    }

    func deleteAll(completion: @escaping () -> Void) {
        last = nil
        watched = nil
        pending = nil
        queue.async { [store] in
            do {
                try store.deleteAll()
                Log.info("Capture: deleted all captures")
            } catch {
                Log.error("Capture: couldn't delete the captures: \(error.localizedDescription)")
            }
            DispatchQueue.main.async(execute: completion)
        }
    }

    // MARK: - Menus

    /// The pill's Flag button. Its choices come up in the pill itself: a
    /// menu there was shut by the second click of a double click.
    var pillAction: Overlay.PillAction {
        .init(id: "flag", symbol: "flag", label: "Flag", hint: "Flag the last dictation good or bad, or add a note (developer build).", choices: [
            .init(id: "flag-good", symbol: "hand.thumbsup", label: "Good", hint: "Mark the last dictation good.", key: "⌃⌥⌘G") { [weak self] in self?.flag("good") },
            .init(id: "flag-bad", symbol: "hand.thumbsdown", label: "Bad", hint: "Mark the last dictation bad.", key: "⌃⌥⌘B") { [weak self] in self?.flag("bad") },
            .init(id: "flag-note", symbol: "text.bubble", label: "Add Note", hint: "Write a note on the last dictation.", key: "⌃⌥⌘N") { [weak self] in
                // Its window runs its own loop, so let the click finish first.
                DispatchQueue.main.async { self?.askForNote() }
            },
        ]) {}
    }

    /// The top of the menu bar menu: which build this is, and the Capture submenu.
    func addMenuItems(to menu: NSMenu) {
        let header = NSMenuItem(title: "Developer build \(BuildFlavor.commit) · capture \(settings.paused ? "paused" : "on")", action: nil, keyEquivalent: "")
        header.image = NSImage(systemSymbolName: "hammer.fill", accessibilityDescription: nil)
        menu.addItem(header)
        let item = NSMenuItem(title: "Capture", action: nil, keyEquivalent: "")
        let sub = NSMenu()
        let pause = CaptureMenuAction.item("Pause Capture") { [weak self] in self?.settings.paused.toggle() }
        pause.state = settings.paused ? .on : .off
        sub.addItem(pause)
        sub.addItem(.separator())
        addFlagItems(to: sub)
        sub.addItem(.separator())
        sub.addItem(CaptureMenuAction.item("Show Captures in Finder") {
            let root = CaptureStore.defaultRoot
            NSWorkspace.shared.activateFileViewerSelecting([FileManager.default.fileExists(atPath: root.path) ? root : root.deletingLastPathComponent()])
        })
        sub.addItem(CaptureMenuAction.item("Capture Settings…") { SettingsRouter.shared.tab = .privacy })
        item.submenu = sub
        menu.addItem(item)
        menu.addItem(.separator())
    }

    private func addFlagItems(to menu: NSMenu) {
        let enabled = last != nil
        for (title, run) in [("Mark Last Good  ⌃⌥⌘G", { [weak self] in self?.flag("good") }),
                             ("Mark Last Bad  ⌃⌥⌘B", { [weak self] in self?.flag("bad") }),
                             ("Add Note…  ⌃⌥⌘N", { [weak self] in self?.askForNote() })] as [(String, () -> Void)] {
            let item = CaptureMenuAction.item(title, run)
            item.isEnabled = enabled
            menu.addItem(item)
        }
    }

    // MARK: - Reading the field

    /// The focused element's role and subrole. Replaced in tests.
    static var readFocusedRoles: () -> (role: String?, subrole: String?) = focusedRoles

    private static func focusedRoles() -> (role: String?, subrole: String?) {
        guard AXIsProcessTrusted() else { return (nil, nil) }
        guard let element = ElectronAccessibility.focusedElement().element else { return (nil, nil) }
        func string(_ name: String) -> String? {
            var value: CFTypeRef?
            guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
            return value as? String
        }
        return (string(kAXRoleAttribute), string(kAXSubroleAttribute))
    }

    /// The field around the caret, as classes. Read only when the app may
    /// read the field at all; password fields are never read.
    /// Whether some app holds secure keyboard input (a password field, the
    /// lock screen). Replaced in tests, which mustn't depend on the screen.
    static var readSecureInput: () -> Bool = { SecureInput.isOn }

    /// The bundle id of the app in front. Replaced in tests.
    static var readFrontmostApp: () -> String? = { NSWorkspace.shared.frontmostApplication?.bundleIdentifier }

    /// The field around the caret. Replaced in tests.
    static var readField: () -> CaptureRecord.Field = field

    private static func field() -> CaptureRecord.Field {
        let target: String
        switch TextInserter.target() {
        case .field: target = "field"
        case .nothing: target = "nothing"
        case .unknown: target = "unknown"
        case .unreadable: target = "unreadable"
        }
        guard Preferences.shared.readFocusedField, let element = ContextReader.focusedTextElement(),
              let value = ContextReader.value(of: element) else {
            return .init(before: "unknown", endsWithSpace: nil, textAfter: nil, target: target)
        }
        let text = value as NSString
        let caret = min(ContextReader.caret(in: element) ?? text.length, text.length)
        let before = text.substring(to: caret)
        let after = text.substring(from: caret)
        return .init(before: CaptureRules.before(before), endsWithSpace: before.last.map { $0 == " " } ?? false,
                     textAfter: !after.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, target: target)
    }

    private static func styleName(_ style: WritingStyle) -> String {
        switch style {
        case .casual: return "casual"
        case .professional: return "professional"
        case .email: return "email"
        case .code: return "code"
        case .notes: return "notes"
        }
    }
}

/// A menu item that runs a closure.
private final class CaptureMenuAction: NSObject {
    private let run: () -> Void
    private init(_ run: @escaping () -> Void) { self.run = run }
    @objc private func fire() { run() }

    static func item(_ title: String, _ run: @escaping () -> Void) -> NSMenuItem {
        let action = CaptureMenuAction(run)
        let item = NSMenuItem(title: title, action: #selector(fire), keyEquivalent: "")
        item.target = action
        // The item holds its target weakly; keep it alive with the item.
        item.representedObject = action
        return item
    }
}
#endif
