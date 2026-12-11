// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Combine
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

    /// Words this run added and knows were new (the vocabulary was read and
    /// didn't have them), lowercased. Only these can be taken back: a word
    /// that was there before, or that couldn't be checked, is never removed.
    private(set) static var added = Set<String>()

    static func noteAdded(_ word: String) { added.insert(word.lowercased()) }

    /// The words that were waiting are being saved, over `vocabulary` as it
    /// was before them: the new ones among them can still be taken back.
    static func noteSaved(_ waiting: [String], over vocabulary: Set<String>) {
        for word in waiting where !vocabulary.contains(word.lowercased()) { noteAdded(word) }
    }

    private static var saving: AnyCancellable?

    /// Call before a word may have to wait for `engine`. As it becomes ready
    /// it saves what's waiting; its status is published just before that,
    /// so a read asked for here sees the vocabulary without those words.
    static func follow(_ engine: EngineController) {
        saving = engine.$status.sink { [weak engine] status in
            guard status == .ready, let engine, !engine.pendingTerms.isEmpty else { return }
            let waiting = engine.pendingTerms.filter { $0.source == .user }.map(\.text)
            engine.terms { noteSaved(waiting, over: Set($0.map { $0.text.lowercased() })) }
        }
    }

    /// Words typed before the engine loaded and still waiting to be saved
    /// (`EngineController.pendingTerms`). They can't be in the saved
    /// vocabulary yet, so they can be taken back too.
    static func canRemove(_ word: String, pending: [String] = []) -> Bool {
        added.contains(word.lowercased()) || pending.contains { $0.caseInsensitiveCompare(word) == .orderedSame }
    }

    /// Forget what was added, for tests and a fresh run.
    static func resetAdded() { added = [] }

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
    /// FnSpeak Cloud was picked, so the words go out with each dictation.
    var usesCloud = false

    @State private var text = ""
    @State private var notice: String?
    @State private var flashing: String?
    @State private var vocabulary: Set<String> = []
    /// The vocabulary was read from a running engine. Until then an empty
    /// list says nothing about what is already saved.
    @State private var vocabularyRead = false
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
            if usesCloud {
                Text("On FnSpeak Cloud, your words are sent with each dictation so they're spelled right.")
                    .font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 2)
            }
        }
        .onAppear {
            if !isPreview { OnboardingWords.follow(engine) }
            readVocabulary()
        }
        .onChange(of: engine.isReady) { _, _ in readVocabulary() }
        .onChange(of: text) { _, _ in notice = nil }
    }

    private var pendingWords: [String] { engine.pendingTerms.map(\.text) }

    private func readVocabulary() {
        guard !isPreview, engine.isReady else { return }
        engine.terms {
            vocabulary = Set($0.map { $0.text.lowercased() })
            vocabularyRead = true
        }
    }

    private func tag(_ word: String) -> some View {
        HStack(spacing: 4) {
            Text(word).font(.system(size: 12)).foregroundStyle(Theme.text).lineLimit(1).truncationMode(.middle)
            if isPreview || OnboardingWords.canRemove(word, pending: pendingWords) {
                Button { remove(word) } label: { Image(systemName: "xmark").font(.system(size: 9, weight: .bold)) }
                    .buttonStyle(.plain)
                    .foregroundStyle(Theme.textSoft)
                    .help("Remove \(word)")
                    .accessibilityLabel("Remove \(word)")
            }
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
                // Only a word checked against the saved vocabulary is known to be new.
                if vocabularyRead { OnboardingWords.noteAdded(word) }
            }
            words.append(word)
            text = ""
        }
        focused = true
    }

    private func remove(_ word: String) {
        if !isPreview {
            // Never delete a word that was there before this step, or one that couldn't be checked.
            guard OnboardingWords.canRemove(word, pending: pendingWords) else { return }
            engine.removeTerm(word)
        }
        words.removeAll { $0 == word }
    }
}
