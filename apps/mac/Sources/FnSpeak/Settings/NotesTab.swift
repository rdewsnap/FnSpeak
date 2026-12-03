// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

struct NotesTab: View {
    @ObservedObject var prefs = Preferences.shared
    @State private var shortcutError: String?

    var body: some View {
        KitForm {
            KitSection(title: "Notes bar") {
                LabeledContent("Open with") {
                    VStack(alignment: .trailing, spacing: 4) {
                        HotkeyRecorder(hotkey: prefs.notesHotkey) { setShortcut($0) }
                        if let shortcutError {
                            Text(shortcutError).font(.caption).foregroundStyle(.orange)
                        } else if NotesController.conflict(prefs.notesHotkey, dictation: prefs.hotkey) {
                            Text("That's also the dictation hotkey, so it won't open the bar.")
                                .font(.caption).foregroundStyle(.orange)
                        }
                    }
                }
                KitPicker("Appears", selection: $prefs.notesBarPosition) {
                    Text("Near the pill").tag("pill")
                    Text("Center of the screen").tag("center")
                    Text("Top of the screen").tag("top")
                }
                Toggle("Start listening when the notes bar opens", isOn: $prefs.notesAutoListen)
                Toggle("Write titles with the cleanup model", isOn: $prefs.notesAutoTitle)
                Text(prefs.notesAutoTitle
                     ? "A note is saved right away with its first line as the title, then retitled in the background."
                     : "The first line of a note is its title.")
                    .font(.callout).foregroundStyle(.secondary)
                // Built from pieces, so it has to be told to read the Markdown.
                Text(.init((prefs.notesAutoListen
                      ? "Open the bar and start talking. Press the shortcut again to stop, or Return to save what you said."
                      : "Hold the dictation hotkey while the bar is open to dictate into it.")
                     + " Start with **/** or **?** to search. **#words** become tags and lines starting with **- [ ]** become tasks."))
                    .font(.callout).foregroundStyle(.secondary)
            }

            KitSection(title: "Dictations") {
                Toggle(isOn: $prefs.saveDictationsAsNotes) {
                    HStack(spacing: 6) {
                        Text("Also save every dictation longer than")
                        TextField("", value: $prefs.dictationNoteMinWords, format: .number)
                            .frame(width: 44)
                            .multilineTextAlignment(.trailing)
                            .disabled(!prefs.saveDictationsAsNotes)
                        Text("words as a note")
                    }
                }
                Text("You can always keep one with **Save last dictation as note** in the menu.")
                    .font(.callout).foregroundStyle(.secondary)
            }

            NotesSendToSection()
        }
    }

    private func setShortcut(_ hotkey: Hotkey) {
        if hotkey.isModifierOnly {
            shortcutError = "Use a key with modifiers, like ⌥Space."
            return
        }
        shortcutError = nil
        prefs.notesHotkey = hotkey
    }
}
