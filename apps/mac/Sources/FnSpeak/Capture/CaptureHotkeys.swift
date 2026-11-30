// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import AppKit
import Carbon.HIToolbox

/// The flag shortcuts: ⌃⌥⌘G good, ⌃⌥⌘B bad, ⌃⌥⌘N note. Registered the way
/// `NotesHotkey` is, so they consume the keystroke and type nothing.
final class CaptureHotkeys {
    enum Key: UInt32, CaseIterable {
        case good = 1, bad, note

        var keyCode: Int {
            switch self {
            case .good: return kVK_ANSI_G
            case .bad: return kVK_ANSI_B
            case .note: return kVK_ANSI_N
            }
        }
    }

    var onPress: ((Key) -> Void)?

    private var refs: [EventHotKeyRef] = []
    private var handler: EventHandlerRef?
    private static let signature: OSType = 0x4643_4150 // "FCAP"

    func register() {
        guard refs.isEmpty else { return }
        installHandler()
        let modifiers = UInt32(cmdKey | optionKey | controlKey)
        for key in Key.allCases {
            var ref: EventHotKeyRef?
            let status = RegisterEventHotKey(UInt32(key.keyCode), modifiers, EventHotKeyID(signature: Self.signature, id: key.rawValue),
                                             GetApplicationEventTarget(), 0, &ref)
            if status == noErr, let ref { refs.append(ref) } else { Log.error("Couldn't register a capture flag shortcut (\(status))") }
        }
    }

    private func installHandler() {
        guard handler == nil else { return }
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let callback: EventHandlerUPP = { _, event, userData in
            guard let event, let userData else { return OSStatus(eventNotHandledErr) }
            var id = EventHotKeyID()
            GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                              nil, MemoryLayout<EventHotKeyID>.size, nil, &id)
            guard id.signature == CaptureHotkeys.signature, let key = Key(rawValue: id.id) else { return OSStatus(eventNotHandledErr) }
            let me = Unmanaged<CaptureHotkeys>.fromOpaque(userData).takeUnretainedValue()
            if !HotkeyMonitor.isSuspended {
                DispatchQueue.main.async { me.onPress?(key) }
            }
            return noErr
        }
        InstallEventHandler(GetApplicationEventTarget(), callback, 1, &spec, Unmanaged.passUnretained(self).toOpaque(), &handler)
    }
}
#endif
