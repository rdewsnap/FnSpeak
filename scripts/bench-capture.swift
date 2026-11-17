// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

// bench-capture: run a dictation app over the bench clips and record what it typed.
//
// For each audio clip in a manifest it opens a small text window, holds the
// app's hotkey, plays the clip through the speakers, lets go, waits for the
// text to land and writes it into the clip's `external` map under --name.
// fnspeak-bench then scores that column next to its own rows.
//
//   swiftc -O scripts/bench-capture.swift -o bench/data/bin/bench-capture
//   bench/data/bin/bench-capture --manifest bench/data/tts/manifest.jsonl --name some-app
//
//   --key fn|rightoption|rightcommand|rightcontrol   the app's hotkey (default fn)
//   --mode hold|toggle     hold the key while the clip plays, or tap to start and tap to stop (default hold)
//   --limit N              stop after N new captures
//   --lead S, --tail S     silence before the clip and after it, key still down (default 0.5, 0.7)
//   --timeout S            how long to wait for text after letting go (default 20)
//   --redo                 capture clips that already have this name
//   --selftest             check focus and key posting without sound, then quit
//
// Rules for a fair run:
//   - Only the app under test may be listening on the hotkey. Quit the others.
//   - The clip goes speaker to microphone, so the room is part of the test.
//     Run every app, FnSpeak included, through this tool in the same sitting
//     and compare those columns with each other, not with the direct rows.
//   - No headphones, and hands off the keyboard while it runs. Ctrl-C stops it.
//   - The terminal running this needs Accessibility permission to press keys.
//
// It resumes: a clip that already has the name is skipped, and the manifest is
// saved after every clip. A clip that times out is left without an entry, so
// run it again to retry.

import AVFoundation
import AppKit
import ApplicationServices

// MARK: options

var manifestPath = ""
var name = ""
var keyName = "fn"
var toggle = false
var limit = Int.max
var lead = 0.5
var tail = 0.7
var timeout = 20.0
var redo = false
var selftest = false

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

var argv = Array(CommandLine.arguments.dropFirst())
func value(_ flag: String) -> String {
    guard !argv.isEmpty else { fail("\(flag) needs a value") }
    return argv.removeFirst()
}
while !argv.isEmpty {
    let flag = argv.removeFirst()
    switch flag {
    case "--manifest": manifestPath = value(flag)
    case "--name": name = value(flag)
    case "--key": keyName = value(flag)
    case "--mode": toggle = value(flag) == "toggle"
    case "--limit": limit = Int(value(flag)) ?? limit
    case "--lead": lead = Double(value(flag)) ?? lead
    case "--tail": tail = Double(value(flag)) ?? tail
    case "--timeout": timeout = Double(value(flag)) ?? timeout
    case "--redo": redo = true
    case "--selftest": selftest = true
    default: fail("unknown option \(flag)")
    }
}

let keys: [String: (CGKeyCode, CGEventFlags)] = [
    "fn": (63, .maskSecondaryFn),
    "rightoption": (61, .maskAlternate),
    "rightcommand": (54, .maskCommand),
    "rightcontrol": (62, .maskControl),
]
guard let (keyCode, keyFlag) = keys[keyName] else { fail("--key must be one of \(keys.keys.sorted().joined(separator: ", "))") }
if !selftest && (manifestPath.isEmpty || name.isEmpty) { fail("usage: bench-capture --manifest <file> --name <app> [options]") }

guard AXIsProcessTrusted() else {
    fail("This needs Accessibility permission to press the hotkey. Allow the terminal you ran it from in System Settings, Privacy & Security, Accessibility, then run it again.")
}

// MARK: the hotkey

var keyIsDown = false

func setKey(_ down: Bool) {
    let source = CGEventSource(stateID: .hidSystemState)
    guard let event = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: down) else { return }
    event.type = .flagsChanged
    event.flags = down ? keyFlag : []
    event.post(tap: .cghidEventTap)
    keyIsDown = down
}

@MainActor func tapKey() async {
    setKey(true)
    await pause(0.08)
    setKey(false)
}

func pause(_ seconds: Double) async {
    try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
}

// Never leave the key held if the run is interrupted.
signal(SIGINT, SIG_IGN)
let interrupt = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
interrupt.setEventHandler {
    if keyIsDown { setKey(false) }
    exit(130)
}
interrupt.resume()

// MARK: the window the app types into

let app = NSApplication.shared
app.setActivationPolicy(.regular)

// Paste only works with an Edit menu to carry the shortcut.
let mainMenu = NSMenu()
let appItem = NSMenuItem()
appItem.submenu = NSMenu()
appItem.submenu?.addItem(withTitle: "Quit", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
mainMenu.addItem(appItem)
let editItem = NSMenuItem()
let editMenu = NSMenu(title: "Edit")
editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
editItem.submenu = editMenu
mainMenu.addItem(editItem)
app.mainMenu = mainMenu

let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 720, height: 220), styleMask: [.titled], backing: .buffered, defer: false)
window.title = "bench capture: hands off the keyboard"
let scroll = NSScrollView(frame: window.contentView!.bounds)
scroll.autoresizingMask = [.width, .height]
scroll.hasVerticalScroller = true
let field = NSTextView(frame: scroll.bounds)
field.autoresizingMask = [.width]
field.isRichText = false
field.font = .systemFont(ofSize: 17)
field.textContainerInset = NSSize(width: 12, height: 12)
// Nothing in the field may change what the app typed.
field.isAutomaticSpellingCorrectionEnabled = false
field.isAutomaticTextReplacementEnabled = false
field.isAutomaticQuoteSubstitutionEnabled = false
field.isAutomaticDashSubstitutionEnabled = false
field.isAutomaticTextCompletionEnabled = false
field.isContinuousSpellCheckingEnabled = false
field.isGrammarCheckingEnabled = false
scroll.documentView = field
window.contentView = scroll
window.center()

/// Bring the field to the front. False if something else kept the keyboard.
@MainActor func focus() async -> Bool {
    for _ in 0..<20 {
        app.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(field)
        await pause(0.15)
        if app.isActive && window.isKeyWindow { return true }
    }
    return false
}

/// Wait until the field holds text that has stopped changing.
@MainActor func landedText() async -> String? {
    let deadline = Date().addingTimeInterval(timeout)
    var last = ""
    var steadySince = Date()
    while Date() < deadline {
        await pause(0.1)
        let now = field.string
        if now != last {
            last = now
            steadySince = Date()
        } else if !now.isEmpty && Date().timeIntervalSince(steadySince) >= 1.2 {
            return now.trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }
    return nil
}

func log(_ message: String) {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
}

// MARK: self-test

/// Types a line into the field with plain key events. Proves the window can
/// take focus and that this process may post keys, without sound or a hotkey.
@MainActor func runSelftest() async -> Bool {
    guard await focus() else {
        log("selftest: could not take keyboard focus")
        return false
    }
    let expected = "bench capture ok"
    let source = CGEventSource(stateID: .hidSystemState)
    for down in [true, false] {
        guard let event = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: down) else { return false }
        if down {
            let units = Array(expected.utf16)
            event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
        } else {
            event.keyboardSetUnicodeString(stringLength: 0, unicodeString: [])
        }
        event.post(tap: .cghidEventTap)
    }
    await pause(0.6)
    let got = field.string
    log(got == expected ? "selftest: ok, focus and key posting work" : "selftest: expected \"\(expected)\", field has \"\(got)\"")
    return got == expected
}

// MARK: the run

func save(_ lines: [Any], to url: URL) {
    let text = lines.map { line -> String in
        if let raw = line as? String { return raw }
        let data = try! JSONSerialization.data(withJSONObject: line, options: [.sortedKeys, .withoutEscapingSlashes])
        return String(data: data, encoding: .utf8)!
    }.joined(separator: "\n") + "\n"
    try! text.write(to: url, atomically: true, encoding: .utf8)
}

@MainActor func runCapture() async -> Bool {
    let url = URL(fileURLWithPath: manifestPath)
    guard let content = try? String(contentsOf: url, encoding: .utf8) else { fail("can't read \(manifestPath)") }
    // Comment and blank lines are kept as they are.
    var lines: [Any] = content.split(separator: "\n", omittingEmptySubsequences: true).map { line -> Any in
        let raw = String(line)
        if raw.trimmingCharacters(in: .whitespaces).hasPrefix("//") { return raw }
        guard let object = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any] else { fail("bad manifest line: \(raw.prefix(80))") }
        return object
    }
    let todo = lines.indices.filter { index in
        guard let clip = lines[index] as? [String: Any], clip["audio"] is String else { return false }
        return redo || (clip["external"] as? [String: Any])?[name] == nil
    }
    log("\(todo.count) clips to capture as \"\(name)\". Starting in 3 seconds, hands off the keyboard.")
    await pause(3)

    var done = 0, missed = 0, streak = 0
    for index in todo where done < limit {
        var clip = lines[index] as! [String: Any]
        let id = clip["id"] as? String ?? "?"
        let audio = url.deletingLastPathComponent().appendingPathComponent(clip["audio"] as! String)
        guard let player = try? AVAudioPlayer(contentsOf: audio) else {
            log("\(id): can't play \(audio.path), skipped")
            continue
        }
        player.prepareToPlay()
        field.string = ""
        guard await focus() else {
            log("stopped: another app is holding the keyboard")
            return false
        }

        if toggle { await tapKey() } else { setKey(true) }
        await pause(lead)
        player.play()
        await pause(player.duration + tail)
        if toggle { await tapKey() } else { setKey(false) }

        if let text = await landedText() {
            var external = clip["external"] as? [String: Any] ?? [:]
            external[name] = text
            clip["external"] = external
            lines[index] = clip
            save(lines, to: url)
            done += 1
            streak = 0
            log("\(id): \(text)")
        } else {
            missed += 1
            log("\(id): nothing typed within \(Int(timeout)) s" + (window.isKeyWindow ? "" : " (the window lost focus)"))
            streak += 1
            // A run of clips with nothing means the app stopped listening (not running, wrong key, or a usage cap); stop rather than play the whole set.
            if streak >= (done == 0 ? 3 : 6) {
                log("stopped: no text from the last \(streak) clips. Is the app running, and is \(keyName) its hotkey?")
                log("captured \(done), missed \(missed)")
                return false
            }
        }
        await pause(0.8)
    }
    log("captured \(done), missed \(missed)")
    return true
}

Task { @MainActor in
    let ok = selftest ? await runSelftest() : await runCapture()
    if keyIsDown { setKey(false) }
    exit(ok ? 0 : 1)
}
app.run()
