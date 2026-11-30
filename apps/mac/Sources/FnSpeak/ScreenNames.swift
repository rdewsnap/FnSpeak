// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import ApplicationServices
import Foundation

/// Capitalised words on screen around the field about to be dictated into:
/// the conversation above a chat box, the thread around a reply. The core
/// keeps the names among them for this one dictation, so a name already
/// on screen ("Karpathy" in the chat) is spelled right the first time.
///
/// Read on the hotkey path, so it works outward from the field, nearest
/// text first, and stops at a small budget of elements and time. Apps that
/// don't expose their text this way (Chrome without a screen reader
/// running) just give nothing. Nothing is stored or logged.
enum ScreenNames {
    /// Measured on the Claude desktop app: the conversation sits about eight
    /// levels above the chat box, a few hundred elements at roughly 0.07 ms
    /// each. The budget keeps the nearest messages and stops there.
    static let maxNodes = 500
    static let budget: TimeInterval = 0.020
    static let maxLevels = 10
    static let maxChars = 6000
    static let maxWords = 80

    static func near(_ field: AXUIElement) -> [String] {
        let deadline = Date().addingTimeInterval(budget)
        var nodes = 0
        var texts: [String] = []
        var chars = 0
        var below = field
        for _ in 0..<maxLevels {
            guard let parent = element(below, kAXParentAttribute), role(parent) != kAXApplicationRole else { break }
            let siblings = children(parent)
            let at = siblings.firstIndex { CFEqual($0, below) } ?? siblings.count
            // What's above the field first, nearest first, then what's below.
            let order = siblings[..<at].reversed() + siblings[min(at + 1, siblings.count)...]
            for sibling in order {
                collect(sibling, into: &texts, chars: &chars, nodes: &nodes, deadline: deadline)
                if nodes >= maxNodes || chars >= maxChars || Date() >= deadline { return words(in: texts) }
            }
            below = parent
        }
        return words(in: texts)
    }

    /// Capitalised words, in the order their text was found, each once.
    static func words(in texts: [String]) -> [String] {
        var out: [String] = []
        var seen = Set<String>()
        for text in texts {
            for word in text.split(whereSeparator: { !$0.isLetter }) where word.count >= 3 && word.first!.isUppercase {
                let w = String(word)
                if seen.insert(w).inserted { out.append(w) }
                if out.count == maxWords { return out }
            }
        }
        return out
    }

    private static func collect(_ root: AXUIElement, into texts: inout [String], chars: inout Int, nodes: inout Int, deadline: Date) {
        var queue = [root]
        var i = 0
        while i < queue.count {
            let e = queue[i]
            i += 1
            nodes += 1
            let r = role(e)
            if r == kAXStaticTextRole || r == "AXHeading" {
                if let v = string(e, kAXValueAttribute) ?? string(e, kAXTitleAttribute), !v.isEmpty {
                    texts.append(v)
                    chars += v.count
                }
            } else if r != "AXSecureTextField" && r != kAXMenuBarRole {
                queue.append(contentsOf: children(e))
            }
            if nodes >= maxNodes || chars >= maxChars || Date() >= deadline { return }
        }
    }

    private static func role(_ e: AXUIElement) -> String? { string(e, kAXRoleAttribute) }

    private static func children(_ e: AXUIElement) -> [AXUIElement] {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(e, kAXChildrenAttribute as CFString, &value) == .success else { return [] }
        return (value as? [AXUIElement]) ?? []
    }

    private static func string(_ e: AXUIElement, _ name: String) -> String? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(e, name as CFString, &value) == .success else { return nil }
        return value as? String
    }

    private static func element(_ e: AXUIElement, _ name: String) -> AXUIElement? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(e, name as CFString, &value) == .success, let value,
              CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        return (value as! AXUIElement)
    }
}
