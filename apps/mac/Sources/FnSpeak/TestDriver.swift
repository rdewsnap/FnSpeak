// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
import AppKit

/// Developer build only: lets a script drive a running FnSpeak from inside,
/// with events sent straight to its windows, so the live checks work with
/// no person at the keyboard, without Accessibility for the script, and
/// even while the screen is locked. A script finds what to click by
/// reading a capture of the window.
///
///   FNSPEAK_DRIVER=/some/dir   on a stand-in run (FNSPEAK_DATA_DIR), read
///                              commands appended to /some/dir/inbox, one a
///                              line, and answer each in /some/dir/outbox,
///                              ending with "ok N" or "error N: why"
///
/// Whoever can write the inbox drives the app, so the folder must be inside
/// the stand-in, this user's and closed to everyone else (0700; the app
/// makes it so when it creates it). Both files are opened once, never
/// through a link, and kept open. If anything fails the check, the driver
/// stays off.
///
/// Commands (a window is picked by a piece of its title or class name):
///   windows                       every window on show, with its frame
///   tree WINDOW                   the window's accessibility tree, as far
///                                 as AppKit gives it (SwiftUI's mostly isn't)
///   press WINDOW TEXT [N]         press the Nth element whose label has TEXT
///   set WINDOW TEXT VALUE         set the value of the field labelled TEXT
///   focus WINDOW TEXT             give the field labelled TEXT the keyboard
///   click WINDOW X Y [N]          click at X, Y points from the window's top left
///   type WINDOW "TEXT"            type into whatever has the keyboard
///   key WINDOW CODE [cmd opt shift ctrl]   one key, by key code
///   action WINDOW SELECTOR        an edit command up the responder chain
///   key-window WINDOW             make the window key
///   move WINDOW X Y               put the window's top left at X, Y (screen points, top-left origin)
///   minimize WINDOW | restore WINDOW
///   close WINDOW
///   look dark|light|system
///   do ACTION                     an app action, see `AppDelegate`
///   state                         the pill and anything else the app reports
///   quit
///
/// Never compiled into the customer or tester builds.
enum TestDriver {
    static let variable = "FNSPEAK_DRIVER"

    static func folder(environment: [String: String] = ProcessInfo.processInfo.environment,
                       mode: TestData.Mode = TestData.current) -> URL? {
        guard case .standIn = mode, let path = environment[variable], !path.isEmpty else { return nil }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        guard let standIn = mode.standIn, let dir = TestData.resolvedIfPossible(url),
              dir != TestData.resolved(standIn), TestData.isSameOrInside(dir, TestData.resolved(standIn)),
              TestData.isSafeSnapshotFolder(dir) else { return nil }
        return dir
    }

    /// The open inbox and outbox.
    struct Channel {
        let inbox: Int32
        let outbox: Int32
        func close() {
            Darwin.close(inbox)
            Darwin.close(outbox)
        }
    }

    /// Make or check the folder (a real directory, not a link, this
    /// user's, mode 0700), then open the inbox and a fresh outbox. Nil
    /// when any of it fails: then nothing is read and nothing written.
    static func open(_ dir: URL) -> Channel? {
        if mkdir(dir.path, 0o700) != 0, errno != EEXIST { return nil }
        var info = stat()
        guard lstat(dir.path, &info) == 0, (info.st_mode & S_IFMT) == S_IFDIR,
              info.st_uid == getuid(), info.st_mode & 0o777 == 0o700 else { return nil }
        guard let inbox = try? SnapshotFile.open("inbox", in: dir, flags: O_RDONLY | O_CREAT) else { return nil }
        guard let outbox = try? SnapshotFile.open("outbox", in: dir, flags: O_WRONLY | O_CREAT | O_APPEND),
              ftruncate(outbox, 0) == 0 else {
            Darwin.close(inbox)
            return nil
        }
        return Channel(inbox: inbox, outbox: outbox)
    }

    /// What `do` can run, and what `state` reports, set by the app.
    static var actions: [String: ([String]) -> String?] = [:]
    static var report: [String: () -> String] = [:]

    private static var timer: Timer?
    private static var read = 0
    private static var count = 0

    static func start() {
        guard let dir = folder() else { return }
        guard let channel = open(dir) else {
            Log.error("Test driver: off, its folder or files failed the check")
            return
        }
        read = Int(lseek(channel.inbox, 0, SEEK_END))
        Log.info("Test driver: reading commands")
        timer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in poll(channel) }
    }

    /// The inbox from `offset` on, read from the descriptor opened at start.
    static func unread(_ fd: Int32, from offset: Int) -> Data {
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 64 * 1024)
        var at = off_t(offset)
        while true {
            let got = pread(fd, &buffer, buffer.count, at)
            guard got > 0 else { break }
            data.append(buffer, count: got)
            at += off_t(got)
        }
        return data
    }

    private static func poll(_ channel: Channel) {
        let data = unread(channel.inbox, from: read)
        guard !data.isEmpty, let text = String(data: data, encoding: .utf8), let end = text.lastIndex(of: "\n") else { return }
        read += text[...end].utf8.count
        for line in text[..<end].split(separator: "\n") where !line.trimmingCharacters(in: .whitespaces).isEmpty {
            count += 1
            let answer: String
            do { answer = try run(String(line)) } catch { answer = "error \(count): \(error)" }
            let out = (answer.isEmpty ? "" : answer + "\n") + (answer.hasPrefix("error") ? "" : "ok \(count)\n")
            let bytes = Array(out.utf8)
            _ = bytes.withUnsafeBufferPointer { Darwin.write(channel.outbox, $0.baseAddress, $0.count) }
        }
    }

    struct Failure: Error, CustomStringConvertible { let description: String }

    private static func words(_ line: String) -> [String] {
        // Quoted pieces stay whole: press Settings "Sign in"
        var out: [String] = [], current = "", quoted = false
        for ch in line {
            if ch == "\"" { quoted.toggle(); continue }
            if ch == " " && !quoted { if !current.isEmpty { out.append(current); current = "" }; continue }
            current.append(ch)
        }
        if !current.isEmpty { out.append(current) }
        return out
    }

    static func window(_ name: String) throws -> NSWindow {
        let all = NSApp.windows.filter { $0.isVisible || $0.isMiniaturized }
        if let w = all.first(where: { $0.title == name }) ?? all.first(where: { $0.title.localizedCaseInsensitiveContains(name) })
            ?? all.first(where: { String(describing: type(of: $0)).localizedCaseInsensitiveContains(name) }) { return w }
        throw Failure(description: "no window \(name); have \(all.map { "\($0.title)/\(type(of: $0))" })")
    }

    /// Screen points with the top left of the main screen at 0, 0, as
    /// AppleScript and the window server count them.
    static func topLeft(_ frame: NSRect) -> NSPoint {
        let height = NSScreen.screens.first?.frame.height ?? 0
        return NSPoint(x: frame.minX, y: height - frame.maxY)
    }

    private static func describe(_ w: NSWindow) -> String {
        let p = topLeft(w.frame)
        let parent = w.parent.map { " parent=\($0.title.isEmpty ? String(describing: type(of: $0)) : $0.title)" } ?? ""
        let kids = (w.childWindows ?? []).map { $0.title.isEmpty ? String(describing: type(of: $0)) : $0.title }
        return "\(w.title.isEmpty ? "-" : w.title)\t\(type(of: w))\t\(Int(p.x)),\(Int(p.y)) \(Int(w.frame.width))x\(Int(w.frame.height))\tvisible=\(w.isVisible) key=\(w.isKeyWindow) min=\(w.isMiniaturized)\(parent) children=\(kids)"
    }

    // MARK: - The accessibility tree, from inside

    /// SwiftUI's nodes answer the attribute-based calls, not the
    /// NSAccessibility protocol's methods, so everything goes through these.
    typealias Node = NSObject

    private static func value(_ e: Node, _ name: String) -> Any? {
        e.accessibilityAttributeValue(NSAccessibility.Attribute(rawValue: name))
    }
    private static func text(_ e: Node, _ name: String) -> String? {
        if let s = value(e, name) as? String { return s }
        if let s = value(e, name) as? NSAttributedString { return s.string }
        return nil
    }
    private static func children(_ e: Node) -> [Node] {
        (value(e, "AXChildren") as? [Any] ?? []).compactMap { $0 as? Node }
    }
    static func role(_ e: Node) -> String { text(e, "AXRole") ?? "?" }
    static func frame(_ e: Node) -> NSRect {
        let origin = (value(e, "AXPosition") as? NSValue)?.pointValue ?? .zero
        let size = (value(e, "AXSize") as? NSValue)?.sizeValue ?? .zero
        return NSRect(origin: origin, size: size)
    }

    static func label(_ e: Node) -> String {
        var parts: [String] = []
        for name in ["AXTitle", "AXDescription", "AXLabel", "AXIdentifier", "AXHelp", "AXPlaceholderValue"] {
            if let s = text(e, name), !s.isEmpty, !parts.contains(s) { parts.append(s) }
        }
        if let v = text(e, "AXValue"), !v.isEmpty { parts.append("= " + v.replacingOccurrences(of: "\n", with: "⏎")) }
        else if let n = value(e, "AXValue") as? NSNumber { parts.append("= \(n)") }
        return parts.joined(separator: " | ")
    }

    private static func walk(_ e: Node, depth: Int = 0, _ visit: (Node, Int) -> Bool) {
        guard depth < 60, visit(e, depth) else { return }
        for k in children(e) { walk(k, depth: depth + 1, visit) }
    }

    private static func find(_ w: NSWindow, _ text: String, nth: Int = 1, roles: Set<String>? = nil) throws -> Node {
        var hits: [Node] = []
        walk(w) { e, _ in
            if label(e).localizedCaseInsensitiveContains(text), roles == nil || roles!.contains(role(e)) { hits.append(e) }
            return true
        }
        guard let hit = pick(hits, nth: nth) else {
            throw Failure(description: "no \(text) number \(nth) in \(w.title) (found \(hits.count))")
        }
        return hit
    }

    /// The Nth of these, counting from 1; nil for 0, a negative N or one
    /// past the end.
    static func pick<T>(_ hits: [T], nth: Int) -> T? {
        nth >= 1 && nth <= hits.count ? hits[nth - 1] : nil
    }

    private static let fields: Set<String> = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"]

    // MARK: - Commands

    private static func run(_ line: String) throws -> String {
        let a = words(line)
        guard let cmd = a.first else { return "" }
        func arg(_ i: Int) throws -> String {
            guard a.count > i else { throw Failure(description: "\(cmd) needs more") }
            return a[i]
        }
        switch cmd {
        case "windows":
            return NSApp.windows.filter { $0.isVisible || $0.isMiniaturized }.map(describe).joined(separator: "\n")
        case "tree":
            let w = try window(try arg(1))
            var lines: [String] = []
            walk(w) { e, d in
                let f = frame(e)
                let p = topLeft(f)
                lines.append(String(repeating: "  ", count: d) + "\(role(e)) \(label(e)) [\(Int(p.x)),\(Int(p.y)) \(Int(f.width))x\(Int(f.height))]")
                return true
            }
            return lines.joined(separator: "\n")
        case "press":
            let w = try window(try arg(1))
            let e = try find(w, try arg(2), nth: a.count > 3 ? Int(a[3]) ?? 0 : 1)
            e.accessibilityPerformAction(.press)
            return "pressed \(label(e))"
        case "set":
            let w = try window(try arg(1))
            let e = try find(w, try arg(2), roles: fields)
            e.accessibilitySetValue(true, forAttribute: .focused)
            e.accessibilitySetValue(try arg(3), forAttribute: .value)
            return "set \(label(e))"
        case "focus":
            let w = try window(try arg(1))
            let e = try find(w, try arg(2), roles: fields)
            e.accessibilitySetValue(true, forAttribute: .focused)
            return "focused \(label(e))"
        case "click":
            // X, Y: points from the window's top left, title bar included.
            let w = try window(try arg(1))
            guard let x = Double(try arg(2)), let y = Double(try arg(3)) else { throw Failure(description: "click needs numbers") }
            let at = NSPoint(x: x, y: w.frame.height - y)
            let times = a.count > 4 ? Int(a[4]) ?? 1 : 1
            // A window that can't become key (the app isn't active, say the
            // screen is locked) still gets its field focused.
            if let content = w.contentView, let hit = content.hitTest(content.convert(at, from: nil)) {
                var view: NSView? = hit
                while let v = view, !v.acceptsFirstResponder { view = v.superview }
                if let view { w.makeFirstResponder(view) }
            }
            func mouse(_ type: NSEvent.EventType, _ n: Int) -> NSEvent? {
                NSEvent.mouseEvent(with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: n, pressure: type == .leftMouseDown ? 1 : 0)
            }
            for n in 1...max(1, times) {
                guard let down = mouse(.leftMouseDown, n), let up = mouse(.leftMouseUp, n) else { continue }
                // A control tracks the mouse until it comes up, waiting in
                // the event queue: the release has to be there already.
                if n == 1, let moved = NSEvent.mouseEvent(with: .mouseMoved, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                          windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 0, pressure: 0) {
                    w.sendEvent(moved)
                }
                NSApp.postEvent(up, atStart: false)
                w.sendEvent(down)
            }
            return "clicked \(Int(x)),\(Int(y))"
        case "hit":
            // hit WINDOW X Y: the views a click there lands on, innermost
            // first. "+first" marks a view that says it takes the click that
            // brings its window forward (asked without an event).
            let w = try window(try arg(1))
            guard let x = Double(try arg(2)), let y = Double(try arg(3)) else { throw Failure(description: "hit needs numbers") }
            guard let frameView = w.contentView?.superview ?? w.contentView else { throw Failure(description: "no views") }
            let at = NSPoint(x: x, y: w.frame.height - y)
            var chain: [String] = []
            var view = frameView.hitTest(frameView.superview?.convert(at, from: nil) ?? at)
            while let v = view {
                chain.append("\(type(of: v))\(v.acceptsFirstMouse(for: nil) ? "+first" : "")")
                view = v.superview
            }
            return chain.joined(separator: " < ")
        case "type":
            let w = try window(try arg(1))
            for ch in try arg(2) {
                for type in [NSEvent.EventType.keyDown, .keyUp] {
                    if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                windowNumber: w.windowNumber, context: nil, characters: String(ch),
                                                charactersIgnoringModifiers: String(ch), isARepeat: false, keyCode: ch == " " ? 49 : 0) {
                        w.sendEvent(e)
                    }
                }
            }
            return ""
        case "key":
            // key WINDOW CODE [cmd|opt|shift|ctrl...]: return 36, esc 53, delete 51, tab 48, down 125
            let w = try window(try arg(1))
            guard let code = UInt16(try arg(2)) else { throw Failure(description: "key needs a key code") }
            var flags: NSEvent.ModifierFlags = []
            for m in a.dropFirst(3) {
                switch m { case "cmd": flags.insert(.command); case "opt": flags.insert(.option); case "shift": flags.insert(.shift); case "ctrl": flags.insert(.control); default: break }
            }
            let chars: [UInt16: String] = [36: "\r", 53: "\u{1b}", 51: "\u{7f}", 48: "\t", 125: "\u{F701}", 126: "\u{F700}", 0: "a", 8: "c", 9: "v", 45: "n", 49: " "]
            let c = chars[code] ?? ""
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                                            windowNumber: w.windowNumber, context: nil, characters: c, charactersIgnoringModifiers: c,
                                            isARepeat: false, keyCode: code) {
                    if type == .keyDown, !flags.isEmpty, NSApp.mainMenu?.performKeyEquivalent(with: e) == true { break }
                    w.sendEvent(e)
                }
            }
            return ""
        case "action":
            // action WINDOW SELECTOR: send an edit command (delete:, selectAll:)
            // up the window's responder chain, as its menu item would.
            let w = try window(try arg(1))
            let selector = Selector(try arg(2))
            var responder: NSResponder? = w.firstResponder
            while let r = responder {
                if r.tryToPerform(selector, with: nil) { return "handled by \(type(of: r))" }
                responder = r.nextResponder
            }
            throw Failure(description: "nothing took \(selector)")
        case "key-window":
            let w = try window(try arg(1))
            w.makeKeyAndOrderFront(nil)
            return ""
        case "move":
            let w = try window(try arg(1))
            guard let x = Double(try arg(2)), let y = Double(try arg(3)) else { throw Failure(description: "move needs numbers") }
            let height = NSScreen.screens.first?.frame.height ?? 0
            w.setFrameTopLeftPoint(NSPoint(x: x, y: height - y))
            return describe(w)
        case "minimize":
            try window(try arg(1)).miniaturize(nil)
            return ""
        case "restore":
            try window(try arg(1)).deminiaturize(nil)
            return ""
        case "close":
            try window(try arg(1)).performClose(nil)
            return ""
        case "look":
            switch try arg(1) {
            case "dark": NSApp.appearance = NSAppearance(named: .darkAqua)
            case "light": NSApp.appearance = NSAppearance(named: .aqua)
            default: NSApp.appearance = nil
            }
            return ""
        case "do":
            let name = try arg(1)
            guard let action = actions[name] else { throw Failure(description: "no action \(name); have \(actions.keys.sorted())") }
            return action(Array(a.dropFirst(2))) ?? ""
        case "state":
            return report.keys.sorted().map { "\($0): \(report[$0]!())" }.joined(separator: "\n")
        case "quit":
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { NSApp.terminate(nil) }
            return ""
        default:
            throw Failure(description: "unknown command \(cmd)")
        }
    }
}
#endif
