// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// When a dictation had nowhere to go, the pill opens up into a card where
/// it sits: the cleaned-up text, a button to copy it and one to keep it as a
/// note. It's drawn in the pill's own window, which never takes focus, so
/// clicking into a field and pasting works straight away. The text is on the
/// clipboard as soon as the card opens, so ⌘V works without the button.
final class CopyBar {
    final class Model: ObservableObject {
        @Published var text = ""
        @Published var heading = CopyBar.noTextBox
        @Published var copied = false
        @Published var note = NoteState.idle
        var copy: () -> Void = {}
        var addToNotes: () -> Void = {}
        var close: () -> Void = {}
        var hovering: (Bool) -> Void = { _ in }
    }

    static let noTextBox = "No text box was selected"

    enum NoteState { case idle, saving, added, failed }

    /// Saves the text as a note and reports whether it worked. Set by the app.
    var saveNote: ((String, @escaping (Bool) -> Void) -> Void)?

    /// How long it stays before it goes away by itself. The text is already
    /// on the clipboard, so it only has to be seen. It waits while the
    /// pointer is on it.
    static let lifetime: TimeInterval = 3
    private var pointerOnIt = false
    private var overdue = false

    private let overlay: Overlay
    private let model = Model()
    private var token = 0

    init(overlay: Overlay) {
        self.overlay = overlay
        model.copy = { [weak self] in self?.copy() }
        model.addToNotes = { [weak self] in self?.addToNotes() }
        model.close = { [weak self] in self?.hide() }
        model.hovering = { [weak self] inside in self?.pointer(inside) }
    }

    private func pointer(_ inside: Bool) {
        pointerOnIt = inside
        if !inside, overdue { hideSoon() }
    }

    func show(_ text: String, heading: String = noTextBox) {
        token += 1
        let current = token
        model.text = text
        model.heading = heading
        // Not while a paste is still to put the user's clipboard back, and
        // only if this card is still the one showing by then.
        TextInserter.whenClipboardFree { [weak self] in
            guard let self, self.token == current else { return }
            Self.putOnClipboard(text)
        }
        model.copied = true
        model.note = .idle
        overdue = false
        overlay.showCard(model)
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.lifetime) { [weak self] in
            guard let self, self.token == current else { return }
            if self.pointerOnIt { self.overdue = true } else { self.hide() }
        }
    }

    func hide() {
        token += 1
        overdue = false
        overlay.hideCard(model)
    }

    private func copy() {
        Self.putOnClipboard(model.text)
        model.copied = true
        hideSoon()
    }

    static func putOnClipboard(_ text: String, pasteboard: NSPasteboard = .general) {
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    private func addToNotes() {
        guard model.note == .idle || model.note == .failed, let saveNote else { return }
        model.note = .saving
        let shown = token
        saveNote(model.text) { [weak self] saved in
            DispatchQueue.main.async {
                // A newer dictation may have taken the card over while this one saved.
                guard let self, self.token == shown else { return }
                self.model.note = saved ? .added : .failed
                if saved { self.hideSoon() }
            }
        }
    }

    /// Long enough to see it worked.
    private func hideSoon() {
        token += 1
        let current = token
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.9) { [weak self] in
            if self?.token == current { self?.hide() }
        }
    }

    /// For DevTools and tests.
    static func previewModel(text: String, copied: Bool = false, note: NoteState = .idle) -> Model {
        let model = Model()
        model.text = text
        model.copied = copied
        model.note = note
        return model
    }
}

/// The card itself, in the pill's look: black, a hairline white rim, the
/// prompts' small grey heading over the words, and the pill's white button.
struct CopyBarView: View {
    @ObservedObject var model: CopyBar.Model
    var scale: CGFloat = 1

    static func width(_ scale: CGFloat) -> CGFloat { 300 * scale }
    static func textHeight(_ scale: CGFloat) -> CGFloat { 92 * scale }

    /// Fade the bottom while words still sit below the visible box:
    /// `textBottom` is where the words end, measured from the box's top,
    /// so it shrinks as they scroll and meets the box at the end.
    static func fadesBottom(textBottom: CGFloat, scale: CGFloat) -> Bool {
        textBottom > textHeight(scale) + 1
    }

    /// Where the words end, relative to the top of their scroll box.
    @State private var textBottom: CGFloat = 0

    private var noteLabel: String {
        switch model.note {
        case .idle, .saving: return "Add to notes"
        case .added: return "Added"
        case .failed: return "Try again"
        }
    }

    private var noteIcon: String {
        switch model.note {
        case .idle, .saving: return "note.text.badge.plus"
        case .added: return "checkmark"
        case .failed: return "arrow.clockwise"
        }
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14 * scale, style: .continuous)
        VStack(alignment: .leading, spacing: 6 * scale) {
            HStack(spacing: 6 * scale) {
                Image(systemName: "text.cursor").font(.system(size: 9.5 * scale, weight: .semibold))
                Text(model.heading).font(.system(size: 10.5 * scale, weight: .semibold))
                Spacer(minLength: 0)
                Button { model.close() } label: {
                    Image(systemName: "xmark").font(.system(size: 8.5 * scale, weight: .bold))
                        .frame(width: 16 * scale, height: 16 * scale)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Dismiss")
            }
            .foregroundStyle(.white.opacity(0.55))

            ScrollView {
                Text(model.text)
                    .font(.system(size: 12.5 * scale, weight: .medium))
                    .foregroundStyle(.white)
                    .lineSpacing(1.5 * scale)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .background(GeometryReader { geo in
                        Color.clear.preference(key: CardTextBottom.self,
                                               value: geo.frame(in: .named(Self.textSpace)).maxY)
                    })
            }
            .coordinateSpace(name: Self.textSpace)
            .scrollIndicators(.never)
            // About five lines, then it scrolls.
            .frame(maxHeight: Self.textHeight(scale))
            .fixedSize(horizontal: false, vertical: true)
            .onPreferenceChange(CardTextBottom.self) { textBottom = $0 }
            // Longer text fades out at the bottom, so it reads as "more
            // below" rather than a line cut in half, until the last line
            // is in view.
            .mask {
                if Self.fadesBottom(textBottom: textBottom, scale: scale) {
                    LinearGradient(stops: [.init(color: .black, location: 0),
                                           .init(color: .black, location: 0.7),
                                           .init(color: .clear, location: 1)],
                                   startPoint: .top, endPoint: .bottom)
                } else {
                    Color.black
                }
            }

            HStack(spacing: 4 * scale) {
                Spacer(minLength: 0)
                Button { model.addToNotes() } label: {
                    HStack(spacing: 5 * scale) {
                        Image(systemName: noteIcon)
                        Text(noteLabel).lineLimit(1).fixedSize()
                    }
                    .font(.system(size: 12.5 * scale, weight: .medium))
                    .padding(.horizontal, 8 * scale)
                    .padding(.vertical, 6 * scale)
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.white.opacity(0.7))
                .allowsHitTesting(model.note == .idle || model.note == .failed)
                .help("Keep this as a note")

                Button { model.copy() } label: {
                    HStack(spacing: 5 * scale) {
                        Image(systemName: model.copied ? "checkmark" : "doc.on.doc")
                        Text(model.copied ? "Copied" : "Copy").lineLimit(1).fixedSize()
                    }
                    .font(.system(size: 12.5 * scale, weight: .semibold))
                    .foregroundStyle(.black)
                    .padding(.horizontal, 12 * scale)
                    .padding(.vertical, 6 * scale)
                    .background(Capsule().fill(Color.white))
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.leading, 12 * scale)
        .padding(.trailing, 8 * scale)
        .padding(.top, 7 * scale)
        .padding(.bottom, 8 * scale)
        .frame(width: Self.width(scale))
        .background(shape.fill(Color.black))
        .overlay(shape.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
        .onHover { model.hovering($0) }
        .contentShape(shape)
    }
}

private extension CopyBarView {
    static let textSpace = "copyBarText"
}

private struct CardTextBottom: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = max(value, nextValue()) }
}
