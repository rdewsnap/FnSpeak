// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import SwiftUI

// Onboarding's selectable cards. Same surfaces, lines, radii and type as
// the rest of the kit (`Card`, `KitSection`); a chosen card gets the ink
// outline the pill uses, so a choice reads at a glance in light and dark.

/// A whole card that can be clicked, tabbed to and pressed with Space.
struct CardButtonStyle: ButtonStyle {
    var selected: Bool

    func makeBody(configuration: Configuration) -> some View {
        Face(selected: selected, pressed: configuration.isPressed, label: configuration.label)
    }

    private struct Face<Label: View>: View {
        let selected: Bool
        let pressed: Bool
        let label: Label
        @Environment(\.isFocused) private var focused
        @Environment(\.isEnabled) private var enabled
        @State private var hovering = false

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: Theme.Radius.medium, style: .continuous)
            label
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(shape.fill(Theme.raised))
                .overlay(shape.fill(Theme.text.opacity(pressed ? 0.06 : hovering && !selected ? 0.025 : 0)))
                .overlay(shape.strokeBorder(selected ? Theme.accent : Theme.line, lineWidth: selected ? 2 : 1))
                .overlay(shape.inset(by: -3).strokeBorder(Theme.accent.opacity(focused ? 0.45 : 0), lineWidth: 2))
                .opacity(enabled ? 1 : 0.45)
                .contentShape(shape)
                .onHover { hovering = $0 }
                .animation(.easeOut(duration: 0.12), value: selected)
        }
    }
}

/// The round mark in a card's corner: empty, or filled with a tick.
struct SelectionMark: View {
    let selected: Bool
    /// A square box for a choice that can be ticked on its own.
    var square = false

    var body: some View {
        let shape = square ? AnyShape(RoundedRectangle(cornerRadius: 5, style: .continuous)) : AnyShape(Circle())
        shape
            .fill(selected ? Theme.accent : Theme.raised)
            .overlay(shape.stroke(selected ? Color.clear : Theme.textFaint.opacity(0.6), lineWidth: 1.2))
            .overlay {
                Image(systemName: "checkmark")
                    .font(.system(size: 9, weight: .heavy))
                    .foregroundStyle(Theme.onAccent)
                    .opacity(selected ? 1 : 0)
            }
            .frame(width: 18, height: 18)
            .accessibilityHidden(true)
    }
}

/// "Recommended", in the ink of the pill.
struct RecommendedBadge: View {
    var text = "Recommended"

    var body: some View {
        Text(text)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(Theme.onAccent)
            .padding(.horizontal, 8)
            .frame(height: 20)
            .background(Capsule().fill(Theme.accent))
            .fixedSize()
    }
}

/// One of a few choices, side by side: an icon, a name, a few lines on
/// what it means.
struct OnboardingChoiceCard<Detail: View>: View {
    let title: String
    let symbol: String
    var badge: String?
    let selected: Bool
    let action: () -> Void
    @ViewBuilder var detail: Detail

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: Theme.Space.s) {
                HStack(alignment: .center, spacing: Theme.Space.s) {
                    Image(systemName: symbol)
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(Theme.text)
                        .frame(width: 34, height: 34)
                        .background(RoundedRectangle(cornerRadius: Theme.Radius.small, style: .continuous).fill(Theme.sunk))
                    Spacer(minLength: 0)
                    if let badge { RecommendedBadge(text: badge) }
                    SelectionMark(selected: selected)
                }
                Text(title).font(.system(size: 15, weight: .semibold)).foregroundStyle(Theme.text)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 3) { detail }
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.textSoft)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(Theme.Space.l)
        }
        .buttonStyle(CardButtonStyle(selected: selected))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(badge.map { "\(title), \($0)" } ?? title)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

/// A line in a choice card, with a small symbol in front.
struct ChoicePoint: View {
    let symbol: String
    let text: String

    init(_ symbol: String, _ text: String) {
        self.symbol = symbol
        self.text = text
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: symbol).font(.system(size: 10, weight: .semibold)).frame(width: 12)
            Text(text)
        }
    }
}

/// A choice that is on or off by itself, as a full-width card: what it is
/// on the left, a tick box on the right.
struct OptInCard: View {
    let title: String
    let detail: String
    let symbol: String
    @Binding var isOn: Bool

    var body: some View {
        Button { isOn.toggle() } label: {
            HStack(alignment: .center, spacing: Theme.Space.m) {
                Image(systemName: symbol)
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(Theme.text)
                    .frame(width: 34, height: 34)
                    .background(RoundedRectangle(cornerRadius: Theme.Radius.small, style: .continuous).fill(Theme.sunk))
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(Theme.text)
                    Text(detail).font(.system(size: 12)).foregroundStyle(Theme.textSoft)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: Theme.Space.s)
                SelectionMark(selected: isOn, square: true)
            }
            .padding(.horizontal, Theme.Space.l)
            .padding(.vertical, Theme.Space.m)
        }
        .buttonStyle(CardButtonStyle(selected: isOn))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(title)
        .accessibilityHint(detail)
        .accessibilityValue(isOn ? "On" : "Off")
        .accessibilityAddTraits(isOn ? [.isSelected] : [])
    }
}

/// A key to dictate with, drawn as the key itself.
struct KeyChoiceCard: View {
    let key: String
    let caption: String
    let selected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: Theme.Space.s) {
                Keycap(label: key, size: 15)
                    .frame(height: 30)
                Text(caption).font(.system(size: 11)).foregroundStyle(selected ? Theme.text : Theme.textSoft)
                    .lineLimit(1).minimumScaleFactor(0.85)
            }
            .padding(.vertical, Theme.Space.m)
            .padding(.horizontal, Theme.Space.xs)
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(CardButtonStyle(selected: selected))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(caption)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : [.isButton])
    }
}
