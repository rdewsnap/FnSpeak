// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// How the cleanup model should write: a style for each kind of app, picked
/// from cards with an example each, then the apps that get one of their own.
struct StyleTab: View {
    @ObservedObject var prefs = Preferences.shared
    @AppStorage(AutomaticLists.key) private var automaticLists = true
    /// The kind of app whose style the cards show.
    @State private var category: AppCategory = .chat

    var body: some View {
        KitForm {
            if !prefs.cleansWithModel {
                KitSection {
                    HStack {
                        Label("Style needs a cleanup model. Yours is set to \(EngineSummary.modeLabel(prefs.mode)).", systemImage: "info.circle")
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Speech and cleanup…") { SettingsRouter.shared.tab = .cleanup }
                    }
                }
            }

            CardsSection(title: "Style for each kind of app",
                         footer: "Apps outside these kinds get a style picked from the app and the page you're on.") {
                KitSegmented(selection: $category, options: AppCategory.allCases.map { ($0, $0.shortLabel) })
                    .padding(.bottom, Theme.Space.xs)
                    .accessibilityLabel("Kind of app")
                Text(category.label + ": " + prefs.categoryStyle(category).label
                     + (prefs.categoryStyle(category) == category.defaultStyle ? " (the usual)" : ""))
                    .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .padding(.leading, 2)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 250), spacing: Theme.Space.s, alignment: .top)],
                          alignment: .leading, spacing: Theme.Space.s) {
                    ForEach(WritingStyle.allCases) { style in
                        ChoiceCard(title: style.label, detail: style.detail,
                                   selected: prefs.categoryStyle(category) == style,
                                   action: { prefs.setCategoryStyle(style, for: category) }) {
                            BeforeAfter(before: style.example.said, after: style.example.typed)
                        }
                    }
                }
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Style for \(category.label)")
            }

            KitSection(title: "For one app") {
                if prefs.styleOverrides.isEmpty {
                    Text("Apps without their own style use their kind's.").foregroundStyle(.secondary)
                }
                ForEach(prefs.styleOverrides.keys.sorted(), id: \.self) { bundleId in
                    HStack {
                        AppLabel(bundleId: bundleId)
                        Spacer()
                        KitPicker("", selection: overrideBinding(bundleId)) {
                            ForEach(WritingStyle.allCases) { Text($0.label).tag($0) }
                        }
                        .labelsHidden().fixedSize()
                        Button { prefs.styleOverrides[bundleId] = nil } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.borderless)
                            .help("Remove \(AppLookup.name(for: bundleId))")
                            .accessibilityLabel("Remove \(AppLookup.name(for: bundleId))")
                    }
                }
                AddAppMenu(title: "Add app…", excluding: Set(prefs.styleOverrides.keys)) {
                    prefs.styleOverrides[$0] = (AppCategory.of($0)?.defaultStyle ?? .professional).rawValue
                }
            }

            KitSection(title: "Lists") {
                Toggle("Automatic lists", isOn: $automaticLists)
                    .onChange(of: automaticLists) { AutomaticLists.push() }
                Text("Say \u{201C}grocery list, apples, oranges, chicken\u{201D} and it\u{2019}s typed one item per line. Notes get checkboxes for to-dos and shopping. Other styles need a list named or counted (\u{201C}here are three things\u{201D}), and code only numbers a count in a coding agent.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    private func overrideBinding(_ bundleId: String) -> Binding<WritingStyle> {
        Binding(
            get: { WritingStyle(rawValue: prefs.styleOverrides[bundleId] ?? "") ?? .professional },
            set: { prefs.styleOverrides[bundleId] = $0.rawValue }
        )
    }
}
