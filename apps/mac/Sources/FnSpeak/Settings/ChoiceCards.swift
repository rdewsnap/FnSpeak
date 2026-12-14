// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

// Cards for a choice where only one can be picked and each needs a line of
// explanation: where dictation runs, the writing style, how the hotkey
// works, where the pill sits. Plain on/off settings stay switches.
//
// A picked card says so three ways, so colour is never the only signal: a
// filled round mark with a tick (an empty ring when not picked), a heavier
// title, and the accent edge. Each card is a button, so Tab reaches it with
// keyboard navigation on and Space picks it; VoiceOver reads it as a
// selected or unselected button with its explanation.

/// One option in a set of cards.
struct ChoiceCard<Accessory: View>: View {
    let title: String
    var detail: String?
    /// An SF Symbol beside the title, when it helps tell the cards apart.
    var symbol: String?
    let selected: Bool
    let action: () -> Void
    /// Something to show under the explanation, such as an example.
    @ViewBuilder var accessory: Accessory

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: Theme.Space.xs) {
                HStack(alignment: .firstTextBaseline, spacing: Theme.Space.s) {
                    if let symbol {
                        Image(systemName: symbol)
                            .font(.system(size: 13))
                            .foregroundStyle(selected ? Theme.accent : Theme.textSoft)
                            .frame(width: 18)
                    }
                    Text(title)
                        .font(.system(size: 13, weight: selected ? .semibold : .regular))
                        .foregroundStyle(Theme.text)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: Theme.Space.s)
                    ChoiceMark(selected: selected)
                }
                if let detail {
                    Text(detail)
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.textSoft)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.leading, symbol == nil ? 0 : 26)
                }
                accessory
                    .padding(.leading, symbol == nil ? 0 : 26)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
        .buttonStyle(ChoiceCardStyle(selected: selected))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityValue(selected ? "Selected" : "")
        .accessibilityHint(detail ?? "")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

extension ChoiceCard where Accessory == EmptyView {
    init(title: String, detail: String? = nil, symbol: String? = nil, selected: Bool, action: @escaping () -> Void) {
        self.init(title: title, detail: detail, symbol: symbol, selected: selected, action: action) { EmptyView() }
    }
}

/// The round mark in a card's corner: a ring, or filled with a tick once picked.
struct ChoiceMark: View {
    let selected: Bool

    var body: some View {
        ZStack {
            Circle()
                .strokeBorder(selected ? Theme.accent : Theme.textFaint.opacity(0.6), lineWidth: selected ? 0 : 1.5)
                .background(Circle().fill(selected ? Theme.accent : Color.clear))
            if selected {
                Image(systemName: "checkmark")
                    .font(.system(size: 8, weight: .heavy))
                    .foregroundStyle(Theme.onAccent)
            }
        }
        .frame(width: 16, height: 16)
        // Sit on the title's line the same way picked or not: the tick has a
        // baseline of its own and would otherwise lift the picked card's title.
        .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4 }
        .accessibilityHidden(true)
    }
}

/// The card's face: raised, with the accent edge and a faint wash once
/// picked, and the kit's focus ring.
struct ChoiceCardStyle: ButtonStyle {
    let selected: Bool

    func makeBody(configuration: Configuration) -> some View {
        Face(selected: selected, pressed: configuration.isPressed, label: configuration.label)
    }

    private struct Face<Label: View>: View {
        let selected: Bool
        let pressed: Bool
        let label: Label
        @Environment(\.isEnabled) private var enabled
        @Environment(\.isFocused) private var focused
        @State private var hovering = false

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous)
            label
                .padding(.horizontal, Theme.Space.m)
                .padding(.vertical, 10)
                .background(shape.fill(Theme.raised))
                .overlay(shape.fill(selected ? Theme.accent.opacity(0.07) : Theme.text.opacity(pressed ? 0.06 : hovering ? 0.03 : 0)))
                .overlay(shape.strokeBorder(selected ? Theme.accent : Theme.line, lineWidth: selected ? 1.5 : 1))
                .overlay(shape.inset(by: -3).strokeBorder(Theme.accent.opacity(focused ? 0.55 : 0), lineWidth: 2))
                .opacity(enabled ? 1 : 0.45)
                .contentShape(shape)
                .onHover { hovering = $0 }
        }
    }
}

/// A set of cards for one choice, laid out in as many columns as fit, with
/// a heading above and a line below like a `KitSection`, but without the
/// box around it, since each card is its own box.
struct ChoiceCards<Value: Hashable, Card: View>: View {
    var title: String?
    var footer: String?
    let options: [Value]
    /// How narrow a card may get before the row wraps.
    var minWidth: CGFloat = 160
    @ViewBuilder let card: (Value) -> Card

    var body: some View {
        CardsSection(title: title, footer: footer) {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: minWidth), spacing: Theme.Space.s, alignment: .top)],
                      alignment: .leading, spacing: Theme.Space.s) {
                ForEach(options, id: \.self) { card($0) }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(title ?? "")
        }
    }
}

/// A heading and a footer around content that draws its own boxes.
struct CardsSection<Content: View>: View {
    var title: String?
    var footer: String?
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Space.s) {
            if let title {
                Text(title).font(Theme.Fonts.heading).foregroundStyle(Theme.text)
                    .padding(.leading, 2)
                    .accessibilityAddTraits(.isHeader)
            }
            content
            if let footer {
                Text(footer).font(Theme.Fonts.support).foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 2)
            }
        }
    }
}

/// A before and after, for a writing style's card.
struct BeforeAfter: View {
    let before: String
    let after: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text("Said").font(.system(size: 10, weight: .semibold)).foregroundStyle(Theme.textFaint).frame(width: 34, alignment: .leading)
                Text(before).font(.system(size: 11.5)).foregroundStyle(Theme.textFaint)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text("Typed").font(.system(size: 10, weight: .semibold)).foregroundStyle(Theme.textSoft).frame(width: 34, alignment: .leading)
                Text(after).font(.system(size: 11.5, design: .monospaced)).foregroundStyle(Theme.text)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.top, 4)
    }
}

/// A tiny screen with the pill where a position puts it, for the pill
/// position cards.
struct PillPositionGlyph: View {
    let position: String

    var body: some View {
        let screen = RoundedRectangle(cornerRadius: 4, style: .continuous)
        ZStack {
            screen.fill(Theme.sunk)
            screen.strokeBorder(Theme.line, lineWidth: 1)
            switch position {
            case "hidden":
                Image(systemName: "eye.slash").font(.system(size: 11)).foregroundStyle(Theme.textFaint)
            case "cursor":
                HStack(spacing: 2) {
                    Image(systemName: "cursorarrow").font(.system(size: 10)).foregroundStyle(Theme.textSoft)
                    pill(horizontal: true)
                }
                .offset(x: 4, y: 2)
            default:
                pill(horizontal: position != "left" && position != "right")
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: alignment)
                    .padding(4)
            }
        }
        .frame(width: 52, height: 32)
        .accessibilityHidden(true)
    }

    private var alignment: Alignment {
        switch position {
        case "top": return .top
        case "left": return .leading
        case "right": return .trailing
        default: return .bottom
        }
    }

    private func pill(horizontal: Bool) -> some View {
        Capsule().fill(Theme.accent).frame(width: horizontal ? 16 : 5, height: horizontal ? 5 : 14)
    }
}
