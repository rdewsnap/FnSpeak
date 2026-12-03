// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

// What Vocabulary and Snippets share, so adding a word and adding a snippet
// look and work the same: an add row that's always there and adds on
// Return, a search field, the list in a raised well, and a minus to remove.

/// The always-there row at the top of a list page: its fields, then Add.
struct AddRow<Fields: View>: View {
    let canAdd: Bool
    let add: () -> Void
    @ViewBuilder var fields: Fields

    var body: some View {
        HStack(alignment: .top, spacing: Theme.Space.s) {
            fields
            // Return in a field adds; no default-button shortcut, which
            // would add twice.
            Button("Add", action: add)
                .disabled(!canAdd)
        }
    }
}

/// The list's raised well, as Vocabulary has always drawn it.
extension View {
    func listWell() -> some View {
        self.listStyle(.inset)
            .scrollContentBackground(.hidden)
            .background(RoundedRectangle(cornerRadius: Theme.corner, style: .continuous).fill(Theme.raised))
            .clipShape(RoundedRectangle(cornerRadius: Theme.corner, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Theme.corner, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }
}

/// The minus at the end of a row that takes it out.
struct RemoveButton: View {
    let name: String
    let action: () -> Void

    var body: some View {
        Button(action: action) { Image(systemName: "minus.circle") }
            .buttonStyle(.borderless)
            .help("Remove \(name)")
            .accessibilityLabel("Remove \(name)")
    }
}
