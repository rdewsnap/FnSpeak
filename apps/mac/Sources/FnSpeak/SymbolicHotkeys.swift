// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit

/// macOS's own keyboard shortcuts (System Settings → Keyboard → Keyboard
/// Shortcuts), read from `com.apple.symbolichotkeys`, to tell whether the
/// dictation hotkey is one macOS also acts on: ⌃Space switches input
/// sources, ⌘Space opens Spotlight.
enum SymbolicHotkeys {
    struct Entry: Equatable {
        let id: Int
        let keyCode: UInt16
        /// Only ⌘ ⌥ ⌃ ⇧.
        let modifiers: NSEvent.ModifierFlags
        let enabled: Bool
        /// Not in the user's settings: what macOS ships with, as far as we know.
        let isDefault: Bool

        var name: String { SymbolicHotkeys.names[id] ?? "a macOS shortcut" }
    }

    /// What a hotkey has to do with macOS's shortcuts.
    enum Conflict: Equatable {
        /// macOS uses the same keys, and that shortcut is on.
        case on(Entry)
        /// macOS has the same keys for something, switched off.
        case off(Entry)
        case none
        /// The settings couldn't be read.
        case unknown
    }

    static let names: [Int: String] = [
        60: "select the previous input source",
        61: "select the next input source",
        64: "show Spotlight search",
        65: "show the Finder search window",
    ]

    /// The ones that matter for a dictation hotkey, as macOS ships them.
    /// Used when the user's settings don't mention them.
    static let defaults: [Entry] = [
        Entry(id: 60, keyCode: 49, modifiers: .control, enabled: true, isDefault: true),
        Entry(id: 61, keyCode: 49, modifiers: [.control, .option], enabled: true, isDefault: true),
        Entry(id: 64, keyCode: 49, modifiers: .command, enabled: true, isDefault: true),
        Entry(id: 65, keyCode: 49, modifiers: [.command, .option], enabled: true, isDefault: true),
    ]

    /// ⌃Space or ⌃⌥Space, which macOS ships using to switch input sources.
    static func isInputSourceKeys(_ hotkey: Hotkey) -> Bool {
        defaults.contains { [60, 61].contains($0.id) && $0.keyCode == hotkey.keyCode && $0.modifiers == hotkey.modifiers }
    }

    /// The entries in an `AppleSymbolicHotKeys` dictionary, plus the
    /// defaults for any of the known ones it leaves out. An entry with no
    /// keys of its own (only "enabled") takes the default keys for its id.
    static func entries(from plist: [String: Any]) -> [Entry] {
        var found: [Int: Entry] = [:]
        /// Known ids the user took the keys off: no default for them.
        var cleared: Set<Int> = []
        for (key, raw) in plist {
            guard let id = Int(key), let item = raw as? [String: Any] else { continue }
            let enabled = (item["enabled"] as? NSNumber)?.boolValue ?? false
            let value = item["value"] as? [String: Any]
            let parameters = (value?["parameters"] as? [Any])?.compactMap { ($0 as? NSNumber)?.intValue }
            if let parameters, parameters.count >= 3 {
                guard parameters[1] >= 0, parameters[1] < 0xFFFF else {
                    cleared.insert(id)
                    continue
                }
                let mods = NSEvent.ModifierFlags(rawValue: UInt(truncatingIfNeeded: parameters[2])).intersection(Hotkey.relevant)
                found[id] = Entry(id: id, keyCode: UInt16(parameters[1]), modifiers: mods, enabled: enabled, isDefault: false)
            } else if let standard = defaults.first(where: { $0.id == id }) {
                found[id] = Entry(id: id, keyCode: standard.keyCode, modifiers: standard.modifiers, enabled: enabled, isDefault: false)
            }
        }
        for standard in defaults where found[standard.id] == nil && !cleared.contains(standard.id) { found[standard.id] = standard }
        return found.values.sorted { $0.id < $1.id }
    }

    /// The macOS shortcuts on the same keys as `hotkey`, switched on first.
    static func matches(_ hotkey: Hotkey, in entries: [Entry]) -> [Entry] {
        guard !hotkey.isModifierOnly else { return [] }
        return entries.filter { $0.keyCode == hotkey.keyCode && $0.modifiers == hotkey.modifiers }
            .sorted { ($0.enabled ? 0 : 1, $0.id) < ($1.enabled ? 0 : 1, $1.id) }
    }

    static func conflict(for hotkey: Hotkey, in entries: [Entry]?) -> Conflict {
        guard let entries else { return .unknown }
        guard let first = matches(hotkey, in: entries).first else { return .none }
        return first.enabled ? .on(first) : .off(first)
    }

    // MARK: - Reading

    /// This Mac's shortcuts, or nil if macOS won't say.
    static func read() -> [Entry]? {
        let domain = "com.apple.symbolichotkeys" as CFString
        CFPreferencesAppSynchronize(domain)
        let value = CFPreferencesCopyAppValue("AppleSymbolicHotKeys" as CFString, domain)
        if value == nil { return entries(from: [:]) }
        guard let plist = value as? [String: Any] else { return nil }
        return entries(from: plist)
    }

    static func conflict(for hotkey: Hotkey) -> Conflict { conflict(for: hotkey, in: read()) }

    /// For the log and the problem report: each macOS shortcut on the
    /// hotkey's keys, with its id and whether it is on.
    static func describe(for hotkey: Hotkey, in entries: [Entry]?) -> String {
        guard let entries else { return "couldn't read macOS's shortcuts" }
        let found = matches(hotkey, in: entries)
        guard !found.isEmpty else { return "none" }
        return found.map(describe).joined(separator: "; ")
    }

    static func describe(for hotkey: Hotkey) -> String { describe(for: hotkey, in: read()) }

    static func describe(_ entry: Entry) -> String {
        let keys = Hotkey(keyCode: entry.keyCode, modifiers: entry.modifiers).displayName
        return "\(entry.id) (\(entry.name)) \(keys) \(entry.enabled ? "on" : "off")\(entry.isDefault ? " (macOS default, not in the user's settings)" : "")"
    }
}
