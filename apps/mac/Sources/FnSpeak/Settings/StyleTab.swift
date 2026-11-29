// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// How the cleanup model should write in each kind of app, and the apps
/// that get their own style.
struct StyleTab: View {
    @ObservedObject var prefs = Preferences.shared
    @AppStorage(AutomaticLists.key) private var automaticLists = true

    var body: some View {
        KitForm {
            if !prefs.cleansWithModel {
                KitSection {
                    HStack {
                        Label("Style needs a cleanup model. Yours is set to \(EngineSummary.modeLabel(prefs.mode)).", systemImage: "info.circle")
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Cleanup…") { SettingsRouter.shared.tab = .cleanup }
                    }
                }
            }

            KitSection(title: "By kind of app") {
                ForEach(AppCategory.allCases) { category in
                    KitPicker(category.label, selection: styleBinding(for: category), width: 340) {
                        ForEach(WritingStyle.allCases) { Text("\($0.label) — \($0.detail)").tag($0) }
                    }
                }
                Text("Apps outside these lists get a style picked from the app and the page you're on.")
                    .font(.callout).foregroundStyle(.secondary)
            }

            KitSection(title: "Lists") {
                Toggle("Automatic lists", isOn: $automaticLists)
                    .onChange(of: automaticLists) { AutomaticLists.push() }
                Text("Say \u{201C}grocery list, apples, oranges, chicken\u{201D} and it\u{2019}s typed one item per line. Notes get checkboxes for to-dos and shopping. Other styles need a list named or counted (\u{201C}here are three things\u{201D}), and code only numbers a count in a coding agent.")
                    .font(.callout).foregroundStyle(.secondary)
            }

            KitSection(title: "For one app") {
                if prefs.styleOverrides.isEmpty {
                    Text("Apps without an override use their kind's style.").foregroundStyle(.secondary)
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
                    }
                }
                AddAppMenu(title: "Add app…", excluding: Set(prefs.styleOverrides.keys)) {
                    prefs.styleOverrides[$0] = (AppCategory.of($0)?.defaultStyle ?? .professional).rawValue
                }
            }
        }
    }

    private func styleBinding(for category: AppCategory) -> Binding<WritingStyle> {
        Binding(
            get: { prefs.categoryStyle(category) },
            set: { prefs.setCategoryStyle($0, for: category) }
        )
    }

    private func overrideBinding(_ bundleId: String) -> Binding<WritingStyle> {
        Binding(
            get: { WritingStyle(rawValue: prefs.styleOverrides[bundleId] ?? "") ?? .professional },
            set: { prefs.styleOverrides[bundleId] = $0.rawValue }
        )
    }
}
