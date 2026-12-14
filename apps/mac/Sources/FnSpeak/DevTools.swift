// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// Developer hooks, switched on by environment variables and never by anything
/// in the UI. They let the build be checked without a person at the keyboard.
///
///   FNSPEAK_SNAPSHOTS=/some/dir   draw every page of the main window to PNGs
///                                 there (light and dark), then quit; always
///                                 needs FNSPEAK_DATA_DIR, and a folder outside
///                                 the real FnSpeak, FnSpeak and log folders
///   FNSPEAK_SELFTEST=clip.wav     with the above: also run that 16 kHz mono
///                                 WAV through the loaded engine and write the
///                                 result to selftest.txt
///   FNSPEAK_DOWNLOAD=whisper      with the above: download that model first,
///                                 the way the Download button would
///   FNSPEAK_PREVIEW_PERMISSIONS=off   draw everything as if the microphone
///                                 and Accessibility were switched off
///   FNSPEAK_PREVIEW_MEETING=1     draw the app with a meeting about to start
///   FNSPEAK_PREVIEW_PLAN=1        draw the account page signed in, on a made-up plan
///   FNSPEAK_PREVIEW_PLAN=team     the same, owning a made-up team with its panel open
///   FNSPEAK_SNAPSHOT_ONLY=pill    with FNSPEAK_SNAPSHOTS: only the pill and card
///                                 previews, without loading the engine
///   FNSPEAK_SNAPSHOT_HEIGHT=1800  with FNSPEAK_SNAPSHOTS: draw settings pages that tall
///   FNSPEAK_PREVIEW_SIGNIN=1      draw the account page signed out, with Google on offer
///   FNSPEAK_PREVIEW_CALENDARS=1   draw Connectors with a made-up Google account
///                                 ("refused": as if calendars were switched off)
///   FNSPEAK_KIT_GALLERY=/some/dir draw the design kit's gallery sheets there
///                                 (light and dark) and quit, without loading anything
///   FNSPEAK_FOCUS_MEETING=12      with FNSPEAK_SNAPSHOTS: open that meeting on the Meetings page
///   FNSPEAK_NOTES_QUERY=word     with FNSPEAK_SNAPSHOTS: draw the Notes page searching for that
///   FNSPEAK_FIX_CLEANUP=1         with FNSPEAK_SNAPSHOTS: press the button that fixes AI cleanup
///   FNSPEAK_DATA_DIR=/some/dir    use this instead of Application Support
///                                 (see ModelLocator), to leave real data alone;
///                                 also keeps its own Keychain items and log,
///                                 and skips the FnSpeak migration; doesn't
///                                 read Contacts or Calendar for vocabulary
///   FNSPEAK_STANDIN_PERSONAL_DATA=1  with FNSPEAK_DATA_DIR: read them anyway
enum DevTools {
    static var snapshotDirectory: URL? {
        TestData.snapshotFolder(ProcessInfo.processInfo.environment)
    }

    /// Why these snapshots won't be drawn, or nil to go ahead. Every page
    /// but the pill's reads stored notes, meetings and dictations, and those
    /// must never come from the real data folder into a picture.
    /// `main.swift` has already stopped such a launch; this is the second lock.
    static func snapshotRefusal(environment: [String: String]) -> String? {
        TestData.launchRefusal(environment: environment, mode: TestData.mode(environment: environment))
    }

    static func run(engine: EngineController, indexer: PersonalIndexer, into directory: URL) {
        if let refusal = snapshotRefusal(environment: ProcessInfo.processInfo.environment) {
            if TestData.refusalNoteFolder(environment: ProcessInfo.processInfo.environment) != nil {
                try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                try? refusal.write(to: directory.appendingPathComponent("refused.txt"), atomically: true, encoding: .utf8)
            }
            FileHandle.standardError.write(Data(refusal.utf8))
            return NSApp.terminate(nil)
        }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        // What a normal launch with these settings would open (AppDelegate:
        // onboarding until it's been finished once), and which build this is.
        let opens = Preferences.shared.onboarded ? "home" : "onboarding"
        try? "build \(BuildFlavor.name)\nonboarded \(Preferences.shared.onboarded)\nlaunch opens \(opens)\ndata \(ModelLocator.supportDirectory.path)\n"
            .write(to: directory.appendingPathComponent("launch.txt"), atomically: true, encoding: .utf8)
        NSApp.setActivationPolicy(.regular)
        // Just the pill and its card: no engine, no windows, done in seconds.
        if ProcessInfo.processInfo.environment["FNSPEAK_SNAPSHOT_ONLY"] == "pill" {
            return pill(directory: directory) { NSApp.terminate(nil) }
        }
        download(into: directory) {
          let loadStarted = Date()
          engine.load()
          waitForEngine(engine) {
            let loadMs = Int(Date().timeIntervalSince(loadStarted) * 1000)
            try? "engine \(engine.status) after \(loadMs) ms\n".write(to: directory.appendingPathComponent("load.txt"), atomically: true, encoding: .utf8)
            fixCleanup(engine: engine, directory: directory) {
             selfTest(engine: engine, directory: directory) {
                // With a meeting controller, so the Meetings page draws what's stored.
                var actions = MainWindowActions()
                actions.meetings = MeetingController(engine: engine, overlay: Overlay())
                actions.meetings?.focusMeetingId = ProcessInfo.processInfo.environment["FNSPEAK_FOCUS_MEETING"].flatMap { Int64($0) }
                // So the Notes page reads the stored notes, as it would after launch.
                NotesStore.shared.engine = engine
                if let query = ProcessInfo.processInfo.environment["FNSPEAK_NOTES_QUERY"] {
                    NotesController.shared.libraryModel.query = query
                }
                let controller = MainWindowController(engine: engine, indexer: indexer, actions: actions)
                controller.window?.setContentSize(NSSize(width: 1000, height: 700))
                controller.show(tab: .home)
                let settings = SettingsWindowController(engine: engine, indexer: indexer)
                settings.show()
                // A taller settings window, for pages longer than one screen.
                if let tall = ProcessInfo.processInfo.environment["FNSPEAK_SNAPSHOT_HEIGHT"].flatMap(Double.init),
                   let window = settings.window {
                    window.setContentSize(NSSize(width: window.contentLayoutRect.width, height: tall))
                }
                var shots: [(SettingsTab, NSAppearance.Name)] = []
                for appearance in [NSAppearance.Name.aqua, .darkAqua] {
                    for tab in SettingsTab.allCases { shots.append((tab, appearance)) }
                }
                capture(shots[...], windows: (controller, settings), directory: directory) {
                    dock(engine: engine, directory: directory) {
                        pill(directory: directory) {
                            onboarding(engine: engine, directory: directory) { NSApp.terminate(nil) }
                        }
                    }
                }
            }
            }
          }
        }
    }

    /// With FNSPEAK_FIX_CLEANUP=1: press the button for whatever keeps AI
    /// cleanup off, up to four times, and write down what came of each.
    private static func fixCleanup(engine: EngineController, directory: URL, then work: @escaping () -> Void) {
        guard ProcessInfo.processInfo.environment["FNSPEAK_FIX_CLEANUP"] == "1", engine.isReady else { return work() }
        ModelDownloader.shared.onReady = { item in
            guard item == .cleanup else { return }
            ModelLocator.useDownloadedCleanupModel()
            engine.reconfigureCleanup()
        }
        var lines: [String] = []
        func step(_ pressed: Int) {
            let downloading: Bool
            if case .downloading = ModelDownloader.shared.state(.cleanup) { downloading = true } else { downloading = false }
            if engine.restartingCleanup || downloading {
                return DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { step(pressed) }
            }
            lines.append(engine.cleanupProblem.map { "\($0) [\($0.button() ?? "no button")] \(engine.cleanupError ?? "")" } ?? "cleanup is on")
            if case .failed(let message) = ModelDownloader.shared.state(.cleanup) { lines.append("download failed: \(message)") }
            // The other buttons open a web page or a window.
            guard pressed < 4, let problem = engine.cleanupProblem, problem != .appIncomplete, problem != .notSetUp else {
                try? (lines.joined(separator: "\n") + "\n").write(to: directory.appendingPathComponent("cleanup.txt"), atomically: true, encoding: .utf8)
                return work()
            }
            problem.fix(engine)
            step(pressed + 1)
        }
        step(0)
    }

    private static func waitForEngine(_ engine: EngineController, then work: @escaping () -> Void) {
        if engine.status != .loading { return work() }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { waitForEngine(engine, then: work) }
    }

    private static func capture(_ shots: ArraySlice<(SettingsTab, NSAppearance.Name)>,
                                windows: (main: MainWindowController, settings: SettingsWindowController),
                                directory: URL, done: @escaping () -> Void) {
        guard let (tab, appearance) = shots.first else { return done() }
        let inSettings = SettingsTab.settings.contains(tab)
        // The frame around the content, so the title bar and its buttons are in the picture.
        guard let window = inSettings ? windows.settings.window : windows.main.window,
              let view = window.contentView?.superview ?? window.contentView else { return done() }
        window.appearance = NSAppearance(named: appearance)
        SettingsRouter.shared.tab = tab
        // Give SwiftUI a moment to lay the page out and load its data.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) {
            if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                view.cacheDisplay(in: view.bounds, to: rep)
                let suffix = appearance == .darkAqua ? "-dark" : ""
                let file = directory.appendingPathComponent("\(tab.rawValue)\(suffix).png")
                try? rep.representation(using: .png, properties: [:])?.write(to: file)
            }
            capture(shots.dropFirst(), windows: windows, directory: directory, done: done)
        }
    }

    /// Download the model named in FNSPEAK_DOWNLOAD, if any, then carry on.
    private static func download(into directory: URL, then work: @escaping () -> Void) {
        guard let name = ProcessInfo.processInfo.environment["FNSPEAK_DOWNLOAD"],
              let item = ModelDownloader.Item(rawValue: name) else { return work() }
        let started = Date()
        ModelDownloader.shared.download(item)
        func poll() {
            let state = ModelDownloader.shared.state(item)
            let waiting: Bool
            switch state {
            case .downloading, .unpacking: waiting = true
            case .idle, .failed: waiting = false
            }
            if waiting { return DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: poll) }
            let seconds = Int(Date().timeIntervalSince(started))
            try? "\(name): \(state), present \(item.isPresent), \(seconds) s\n"
                .write(to: directory.appendingPathComponent("download.txt"), atomically: true, encoding: .utf8)
            work()
        }
        poll()
    }

    /// The idle pill open on each edge, with a hover label up.
    private static func pill(directory: URL, done: @escaping () -> Void) {
        let sample = [
            Overlay.AgendaItem(id: "a", title: "Weekly product sync", when: "in 12 min", hasLink: true,
                               icon: JoinLink.icon(for: URL(string: "https://meet.google.com/abc-defg-hij")!), service: "Google Meet") { _ in },
            Overlay.AgendaItem(id: "b", title: "Design review with a long title that runs on", when: "2:30 PM", hasLink: false) { _ in },
            Overlay.AgendaItem(id: "w", title: "Standup on Whereby", when: "3:15 PM", hasLink: true,
                               icon: JoinLink.icon(for: URL(string: "https://whereby.com/team-room")!), service: "Whereby") { _ in },
            Overlay.AgendaItem(id: "c", title: "1:1 with Sam", when: "4:00 PM", hasLink: true,
                               icon: JoinLink.icon(for: URL(string: "https://zoom.us/j/1234567890")!), service: "Zoom") { _ in },
        ]
        let later = Overlay.AgendaItem(id: "d", title: "Quarterly planning", when: "9:30 AM", hasLink: true,
                                       icon: JoinLink.icon(for: URL(string: "https://zoom.us/j/1234567890")!), day: "Tomorrow", service: "Zoom") { _ in }
        let shots: [(Alignment, String, String, [Overlay.AgendaItem]?, Overlay.AgendaItem?, (row: String, button: String?)?)] = [
            (.bottom, "bottom", "meeting", [], later, nil), (.top, "top", "dictate", nil, nil, nil),
            (.leading, "left", "dictate", nil, nil, nil), (.trailing, "right", "meeting", sample, later, nil),
            // The first meeting's Join and Transcribe buttons out, with Transcribe under the pointer.
            (.bottom, "agenda-buttons", "meeting", sample, later, ("a", "transcribe")),
        ]
        /// The pill mid-dictation and the card, on a clear background,
        /// for artwork (the site's renders are made from these).
        let sampleCard = "Can you ask Brian to review the pgvector migration and book it for Tuesday? I'll send the notes over once the benchmarks finish running."
        var overlays: [(String, () -> NSView)] = [
            ("pill-listening", { Overlay.previewView(state: .listening(handsFree: false), level: 0.62, scale: 4) }),
            ("pill-listening-quiet", { Overlay.previewView(state: .listening(handsFree: false), level: 0.2, scale: 4) }),
            ("pill-live-words", { Overlay.previewView(state: .listening(handsFree: false), level: 0.55, live: Overlay.LiveWords(
                settled: "Can you ask Brian to review the pgvector migration and book it for Tuesday?",
                pending: "I'll send the notes over once the benchmarks finish"), scale: 4) }),
            ("pill-live-words-long", { Overlay.previewView(state: .listening(handsFree: false), level: 0.4, live: Overlay.LiveWords(
                settled: String(repeating: "We went through the launch checklist and the pricing page copy. ", count: 4),
                pending: "Next we should look at onboarding"), scale: 2) }),
            ("pill-handsfree", { Overlay.previewView(state: .listening(handsFree: true), level: 0.8, scale: 4) }),
            ("pill-working", { Overlay.previewView(state: .working, scale: 4) }),
            ("pill-pasted", { Overlay.previewView(state: .pasted, scale: 4) }),
            ("pill-learned", { Overlay.previewView(state: .learned("Learned \u{201C}pgvector\u{201D}"), scale: 4) }),
            ("pill-meeting", { Overlay.previewView(state: .meeting(since: Date().addingTimeInterval(-754)), alignment: .trailing, scale: 4) }),
            ("pill-call-prompt", { Overlay.previewView(prompt: Overlay.MeetingPrompt(
                id: "call", title: "Google Meet call", when: "", action: "Record", detected: true,
                icon: JoinLink.icon(forService: "Google Meet")), scale: 2) }),
            ("pill-meeting-prompt", { Overlay.previewView(prompt: Overlay.MeetingPrompt(
                id: "next", title: "Weekly product sync", when: "in 5 min", action: "Join and Record", detected: false,
                icon: JoinLink.icon(for: URL(string: "https://zoom.us/j/1234567890")!), service: "Zoom"), scale: 2) }),
            // A Zoom call in the Zoom app, named after the app; and a call on a service FnSpeak has no icon for.
            ("pill-call-prompt-zoom", { Overlay.previewView(prompt: Overlay.MeetingPrompt(
                id: "call-zoom", title: "zoom.us call", when: "", action: "Record", detected: true,
                icon: JoinLink.icon(forService: "zoom.us")), scale: 2) }),
            ("pill-call-prompt-unknown", { Overlay.previewView(prompt: Overlay.MeetingPrompt(
                id: "call-whereby", title: "Whereby call", when: "", action: "Record", detected: true,
                icon: JoinLink.icon(forService: "Whereby")), scale: 2) }),
            ("pill-meeting-prompt-unknown", { Overlay.previewView(prompt: Overlay.MeetingPrompt(
                id: "next-whereby", title: "Standup on Whereby", when: "in 5 min", action: "Join and Record", detected: false,
                icon: JoinLink.icon(for: URL(string: "https://whereby.com/team-room")!), service: "Whereby"), scale: 2) }),
            ("pill-confirm-start", { Overlay.previewView(confirmation: Overlay.Confirmation(
                heading: "No call detected", question: "Transcribe anyway?", action: "Transcribe"), scale: 2) }),
            ("pill-pasted-copy", { Overlay.previewView(state: .pasted, pastedCopy: true, scale: 4) }),
            ("pill-pasted-copied", { Overlay.previewView(state: .pasted, pastedCopy: true, copied: true, scale: 4) }),
            ("card-clear", { Overlay.previewView(card: sampleCard, alignment: .bottom, scale: 2) }),
            ("card-added", { Overlay.previewView(card: sampleCard, alignment: .bottom, scale: 2, note: .added) }),
            ("card-copied", { Overlay.previewView(card: sampleCard, alignment: .bottom, scale: 2, copied: true) }),
        ]
        // The card in the pill's window on each edge, at the smallest and
        // largest sizes, over a stand-in screen so its place shows.
        for (alignment, edge) in [(Alignment.bottom, "bottom"), (.top, "top"), (.leading, "left"), (.trailing, "right")] {
            for size in ["small", "large"] {
                overlays.append(("card-\(edge)-\(size)", {
                    Overlay.previewView(card: sampleCard, alignment: alignment, scale: Overlay.scale(size), backdrop: true)
                }))
            }
        }
        overlays.append(("card-long-large", {
            Overlay.previewView(card: String(repeating: sampleCard + " ", count: 4), alignment: .trailing,
                                scale: Overlay.scale("large"), backdrop: true)
        }))
        // The same, scrolled to the last line: the fade is gone.
        overlays.append(("card-long-large-end", {
            Overlay.previewView(card: String(repeating: sampleCard + " ", count: 4), alignment: .trailing,
                                scale: Overlay.scale("large"), backdrop: true)
        }))
        func overlay(_ index: Int) {
            guard index < overlays.count else { return done() }
            let (name, make) = overlays[index]
            let view = make()
            let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.isOpaque = false
            window.backgroundColor = .clear
            window.contentView = view
            window.orderFront(nil)
            if name.hasSuffix("-end") {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { scrollToEnd(view) }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                    view.cacheDisplay(in: view.bounds, to: rep)
                    try? rep.representation(using: .png, properties: [:])?
                        .write(to: directory.appendingPathComponent("\(name).png"))
                }
                window.close()
                overlay(index + 1)
            }
        }
        func shoot(_ index: Int) {
            guard index < shots.count else { return overlay(0) }
            let (alignment, name, hovering, agenda, later, agendaHover) = shots[index]
            let view = Overlay.previewView(alignment: alignment, hovering: hovering, agenda: agenda, later: later,
                                           agendaHover: agendaHover)
            let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = view
            window.orderFront(nil)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                    view.cacheDisplay(in: view.bounds, to: rep)
                    try? rep.representation(using: .png, properties: [:])?
                        .write(to: directory.appendingPathComponent("pill-\(name).png"))
                }
                window.close()
                shoot(index + 1)
            }
        }
        shoot(0)
    }

    /// The meeting dock in each of its phases, light and dark.
    private static func dock(engine: EngineController, directory: URL, done: @escaping () -> Void) {
        let controller = MeetingController(engine: engine, overlay: Overlay())
        var shots: [(MeetingController.Phase, String, NSAppearance.Name)] = []
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            shots.append((.setup, "setup", appearance))
            shots.append((.recording, "recording", appearance))
            shots.append((.processing, "processing", appearance))
            shots.append((.recording, "notes", appearance))
        }
        func shoot(_ index: Int) {
            guard index < shots.count else { return done() }
            let (phase, name, appearance) = shots[index]
            controller.preview(phase)
            controller.pad = name == "notes" ? "Ship date moved to the 14th\n\nAsk Priya about pricing before Friday" : ""
            let view = MeetingDock.previewView(controller: controller, onLeft: false, tab: name == "notes" ? .notes : .transcript)
            let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.backgroundColor = .clear
            window.isOpaque = false
            window.appearance = NSAppearance(named: appearance)
            window.contentView = view
            window.orderFront(nil)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
                if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                    view.cacheDisplay(in: view.bounds, to: rep)
                    let suffix = appearance == .darkAqua ? "-dark" : ""
                    try? rep.representation(using: .png, properties: [:])?
                        .write(to: directory.appendingPathComponent("dock-\(name)\(suffix).png"))
                }
                window.close()
                shoot(index + 1)
            }
        }
        shoot(0)
    }

    /// Each onboarding step, in its own window.
    private static func onboarding(engine: EngineController, directory: URL, done: @escaping () -> Void) {
        func shoot(_ step: Int) {
            guard step < OnboardingStep.allCases.count else { return done() }
            let view = OnboardingView(engine: engine, hardware: detectHardware(), prepare: { _ in }, onDone: {}, startAt: step)
            let window = NSWindow(contentViewController: NSHostingController(rootView: view))
            window.styleMask = [.titled, .closable]
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: .aqua)
            window.backgroundColor = Theme.pageNSColor
            window.makeKeyAndOrderFront(nil)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                if let content = window.contentView, let rep = content.bitmapImageRepForCachingDisplay(in: content.bounds) {
                    content.cacheDisplay(in: content.bounds, to: rep)
                    try? rep.representation(using: .png, properties: [:])?
                        .write(to: directory.appendingPathComponent("onboarding-\(step).png"))
                }
                window.close()
                shoot(step + 1)
            }
        }
        shoot(0)
    }

    private static func selfTest(engine: EngineController, directory: URL, done: @escaping () -> Void) {
        guard let path = ProcessInfo.processInfo.environment["FNSPEAK_SELFTEST"], !path.isEmpty else { return done() }
        let out = directory.appendingPathComponent("selftest.txt")
        func finish(_ text: String) {
            try? text.write(to: out, atomically: true, encoding: .utf8)
            done()
        }
        guard engine.isReady else { return finish("engine: \(engine.status)\n") }
        if let code = engine.blockedReason { return finish("blocked: \(code)\n") }
        guard let samples = wavSamples(URL(fileURLWithPath: path)) else { return finish("could not read \(path)\n") }
        let context = Context(appId: "com.apple.TextEdit", appName: "TextEdit", windowTitle: "Untitled", url: nil, textBefore: "", style: nil)
        let started = Date()
        engine.dictate(samples, context: context) { result in
            let ms = Int(Date().timeIntervalSince(started) * 1000)
            switch result {
            case .success(let d):
                // Leave no trace of the test in the user's history.
                engine.history(limit: 1) { entries in
                    if let last = entries.first, last.text == d.text, last.appId == context.appId { engine.deleteHistoryEntry(last.id) }
                }
                finish("ok in \(ms) ms (stt \(d.sttMs) ms, cleanup \(d.cleanupMs) ms, \(d.cleanerLabel))\nraw: \(d.raw)\ntext: \(d.text)\nwarning: \(engine.cleanupProblem.map { "\($0): \(engine.cleanupError ?? "")" } ?? engine.cloudWarning ?? "none")\n")
            case .failure(let error):
                finish("failed in \(ms) ms: \(error.localizedDescription)\n")
            }
        }
    }

    /// The samples of a 16-bit PCM WAV, as the engine wants them.
    private static func wavSamples(_ url: URL) -> [Float]? {
        guard let data = try? Data(contentsOf: url), data.count > 44 else { return nil }
        let bytes = [UInt8](data)
        var offset = 12
        while offset + 8 <= bytes.count {
            let id = String(bytes: bytes[offset..<offset + 4], encoding: .ascii)
            let size = Int(bytes[offset + 4]) | Int(bytes[offset + 5]) << 8 | Int(bytes[offset + 6]) << 16 | Int(bytes[offset + 7]) << 24
            if id == "data" {
                let end = min(offset + 8 + size, bytes.count)
                return stride(from: offset + 8, to: end - 1, by: 2).map { i in
                    Float(Int16(bitPattern: UInt16(bytes[i]) | UInt16(bytes[i + 1]) << 8)) / 32768
                }
            }
            offset += 8 + size + (size & 1)
        }
        return nil
    }
}

/// Scroll every scroll view inside `view` to its bottom, for snapshots.
private func scrollToEnd(_ view: NSView) {
    if let scroll = view as? NSScrollView, let doc = scroll.documentView {
        let bottom = doc.isFlipped ? max(0, doc.bounds.height - scroll.contentView.bounds.height) : 0
        scroll.contentView.scroll(to: NSPoint(x: 0, y: bottom))
        scroll.reflectScrolledClipView(scroll.contentView)
    }
    view.subviews.forEach(scrollToEnd)
}
