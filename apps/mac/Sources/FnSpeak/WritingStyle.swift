// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// `WritingStyle` comes from the core (casual, professional, email, code,
/// notes). Settings store it by name.
extension WritingStyle: RawRepresentable, CaseIterable, Identifiable {
    public static var allCases: [WritingStyle] { [.casual, .professional, .email, .code, .notes] }

    public init?(rawValue: String) {
        switch rawValue {
        case "casual": self = .casual
        // "prose" is what settings saved before the style was renamed.
        case "professional", "prose": self = .professional
        case "email": self = .email
        case "code": self = .code
        case "notes": self = .notes
        default: return nil
        }
    }

    public var rawValue: String {
        switch self {
        case .casual: return "casual"
        case .professional: return "professional"
        case .email: return "email"
        case .code: return "code"
        case .notes: return "notes"
        }
    }

    public var id: String { rawValue }

    var label: String {
        switch self {
        case .casual: return "Casual"
        case .professional: return "Professional"
        case .email: return "Email"
        case .code: return "Code"
        case .notes: return "Notes"
        }
    }

    var detail: String {
        switch self {
        case .casual: return "Relaxed, no full stop on short messages"
        case .professional: return "Complete, polished sentences"
        case .email: return "Greeting and sign-off on their own lines"
        case .code: return "Say \u{201C}camel case\u{201D}, \u{201C}dot py\u{201D}; identifiers kept"
        case .notes: return "Terse lines and - bullets"
        }
    }
}

/// The kind of app text is going into, to pick a default writing style.
enum AppCategory: String, CaseIterable, Identifiable {
    case chat, documents, email, code, notes

    var id: String { rawValue }

    var label: String {
        switch self {
        case .chat: return "Chat and messaging"
        case .documents: return "Work documents"
        case .email: return "Email"
        case .code: return "Code and terminals"
        case .notes: return "Notes"
        }
    }

    var defaultStyle: WritingStyle {
        switch self {
        case .chat: return .casual
        case .documents: return .professional
        case .email: return .email
        case .code: return .code
        case .notes: return .notes
        }
    }

    private var bundleIds: [String] {
        switch self {
        case .chat:
            return ["com.apple.MobileSMS", "com.tinyspeck.slackmacgap", "com.hnc.Discord", "net.whatsapp.WhatsApp",
                    "ru.keepcoder.Telegram", "com.microsoft.teams2", "org.whispersystems.signal-desktop"]
        case .documents:
            return ["com.apple.iWork.Pages", "com.microsoft.Word", "notion.id", "md.obsidian", "net.shinyfrog.bear"]
        case .email:
            return ["com.apple.mail", "com.readdle.smartemail-Mac", "com.microsoft.Outlook", "com.readdle.SparkDesktop",
                    "com.superhuman.electron", "com.mimestream.Mimestream"]
        case .code:
            return ["com.apple.dt.Xcode", "com.microsoft.VSCode", "com.apple.Terminal", "com.googlecode.iterm2",
                    "com.todesktop.230313mzl4w4u92", "dev.zed.Zed", "com.mitchellh.ghostty", "dev.warp.Warp-Stable"]
        case .notes:
            // FnSpeak itself: its own notes and scratch fields.
            return ["com.apple.Notes", "com.fnspeak.FnSpeak"]
        }
    }

    static func of(_ bundleId: String) -> AppCategory? {
        if bundleId.hasPrefix("com.jetbrains.") { return .code }
        return allCases.first { $0.bundleIds.contains(bundleId) }
    }
}
