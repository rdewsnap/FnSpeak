// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

/// The rules for the "Your words" box on onboarding's connectors step. A
/// word is trimmed as Vocabulary trims it, and refused past the 80
/// characters Vocabulary's import accepts.
enum OnboardingWords {
    static let maxLength = 80

    enum Entry: Equatable {
        case empty
        case tooLong
        /// Already in the tags above; the tag that holds it, to flash.
        case alreadyShown(String)
        /// Already in the vocabulary from before this step.
        case alreadyKnown
        case word(String)
    }

    static func check(_ input: String, shown: [String], vocabulary: Set<String>) -> Entry {
        let word = input.trimmingCharacters(in: .whitespaces)
        if word.isEmpty { return .empty }
        if word.count > maxLength { return .tooLong }
        if let same = shown.first(where: { $0.caseInsensitiveCompare(word) == .orderedSame }) { return .alreadyShown(same) }
        if vocabulary.contains(word.lowercased()) { return .alreadyKnown }
        return .word(word)
    }

    /// Whether the step has anything to show for itself, for its button:
    /// Skip until a connector is on or a word is added.
    static func somethingDone(connected: Bool, words: [String]) -> Bool {
        connected || !words.isEmpty
    }
}

/// "Your words": the same add row as Vocabulary, and the words added here as
/// removable tags. They are saved as Vocabulary's own Manual words.
struct YourWordsSection: View {
    @ObservedObject var engine: EngineController
    /// The words added on this step, in the order added.
    @Binding var words: [String]
    /// Made-up state, for drawing the step: nothing is saved.
    var isPreview = false

    @State private var text = ""
    @State private var notice: String?
    @State private var flashing: String?
    @State private var vocabulary: Set<String> = []
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Space.s) {
            Text("Your words").font(Theme.Fonts.heading).foregroundStyle(Theme.text).padding(.leading, 2)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: Theme.Space.s) {
                AddRow(canAdd: !text.trimmingCharacters(in: .whitespaces).isEmpty, add: add) {
                    TextField("Names, places, product words", text: $text)
                        .onSubmit(add)
                        .focused($focused)
                        .accessibilityLabel("Add a word or name")
                }
                if let notice {
                    Text(notice).font(Theme.Fonts.support).foregroundStyle(Theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel(notice)
                }
                if !words.isEmpty {
                    MeetingFlowLayout(spacing: Theme.Space.xs + 2) {
                        ForEach(words, id: \.self) { tag($0) }
                    }
                }
            }
            .padding(Theme.Space.m)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous).fill(Theme.raised))
            .overlay(RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous).strokeBorder(Theme.line, lineWidth: 1))
        }
        .onAppear { if !isPreview { engine.terms { vocabulary = Set($0.map { $0.text.lowercased() }) } } }
        .onChange(of: text) { _, _ in notice = nil }
    }

    private func tag(_ word: String) -> some View {
        HStack(spacing: 4) {
            Text(word).font(.system(size: 12)).foregroundStyle(Theme.text).lineLimit(1).truncationMode(.middle)
            Button { remove(word) } label: { Image(systemName: "xmark").font(.system(size: 9, weight: .bold)) }
                .buttonStyle(.plain)
                .foregroundStyle(Theme.textSoft)
                .help("Remove \(word)")
                .accessibilityLabel("Remove \(word)")
        }
        .padding(.horizontal, 8).padding(.vertical, 3)
        .background(Capsule().fill(Theme.accent.opacity(flashing == word ? 0.35 : 0.14)))
        .animation(.easeOut(duration: 0.2), value: flashing)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(word), added")
    }

    private func add() {
        switch OnboardingWords.check(text, shown: words, vocabulary: vocabulary) {
        case .empty:
            text = ""
        case .tooLong:
            notice = "Keep it under \(OnboardingWords.maxLength) characters."
        case .alreadyShown(let same):
            text = ""
            flashing = same
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { if flashing == same { flashing = nil } }
        case .alreadyKnown:
            text = ""
            notice = "That one is already in your vocabulary."
        case .word(let word):
            if !isPreview {
                if case .failed = engine.status {
                    // Typed text stays so nothing is lost.
                    notice = "FnSpeak isn't running right now, so this can't be saved yet."
                    return
                }
                // The same save as Vocabulary's Add. The engine may not be
                // up yet on this step; it holds the word until it is.
                engine.addTermsWhenReady([word], source: .user)
            }
            words.append(word)
            text = ""
        }
        focused = true
    }

    private func remove(_ word: String) {
        if !isPreview { engine.removeTerm(word) }
        words.removeAll { $0 == word }
    }
}
