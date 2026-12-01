// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

/// The iPhone link: dictate on the phone, transcribe on this Mac. Its
/// sections live under Self-hosting now; this page is kept for anything
/// that still opens it directly.
struct PhoneTab: View {
    var body: some View {
        KitForm { PhoneLinkSections(available: true) }
    }
}

/// The iPhone link's sections, for a settings page to put in its form.
///
/// The iPhone app isn't out yet, so where `available` is false the switch
/// shows turned off and greyed, with a "Coming soon" note. The developer
/// build, and anyone who already turned the link on, get the working
/// sections, so the stored setting keeps doing what it did.
struct PhoneLinkSections: View {
    var available: Bool
    @ObservedObject var link = PhoneLink.shared

    /// Whether the link's real controls show: on the developer build, or
    /// when the stored setting already has it on.
    static func isAvailable(developer: Bool, linkOn: Bool) -> Bool {
        developer || linkOn
    }
    @State private var copied = false
    @State private var confirmReset = false

    var body: some View {
        if available {
            working
        } else {
            KitSection(title: "iPhone link") {
                Toggle("Let my iPhone dictate through this Mac", isOn: .constant(false))
                    .disabled(true)
                KitRow(title: "The FnSpeak iPhone app isn't out yet.") {
                    KitTag(text: "Coming soon")
                }
            }
        }
    }

    @ViewBuilder private var working: some View {
        KitSection(title: "iPhone link",
                   footer: "Your iPhone sends its recording straight to this Mac, encrypted, and gets the text back. Phone dictations show up in History.") {
            Toggle("Let my iPhone dictate through this Mac", isOn: $link.enabled)
            LabeledContent("Status") { status }
            if case .failed(let message) = link.state {
                Text(message).font(.callout).foregroundStyle(Theme.critical)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }

        if let pairing = link.pairingString, let port = link.port {
            KitSection(title: "Pair your iPhone") {
                HStack(alignment: .top, spacing: Theme.Space.l) {
                    if let code = QRCode.image(for: pairing) {
                        Image(nsImage: code)
                            .interpolation(.none)
                            .resizable()
                            .frame(width: 148, height: 148)
                            .padding(Theme.Space.s)
                            .background(Color.white, in: RoundedRectangle(cornerRadius: Theme.Radius.small))
                            .accessibilityLabel("Pairing code")
                    }
                    VStack(alignment: .leading, spacing: Theme.Space.s) {
                        Text("Open FnSpeak on your iPhone and scan this code.")
                        Text("On the same Wi-Fi it finds this Mac by name. Away from home, if this Mac is on Tailscale or another VPN, your iPhone can use that address with port \(String(port)).")
                            .font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text("Pairing code as text")
                        Spacer()
                        Button(copied ? "Copied" : "Copy") {
                            Pasteboard.copy(pairing)
                            copied = true
                            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { copied = false }
                        }
                    }
                    Text(pairing)
                        .font(.system(size: 11, design: .monospaced))
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.secondary.opacity(0.1), in: RoundedRectangle(cornerRadius: 6))
                    Text("It works like a password for this Mac. Only share it with your own phone.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }

            KitSection(title: "Paired phones") {
                HStack {
                    Text("Resetting unpairs every iPhone. Each one has to scan the new code.")
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Reset Pairing", role: .destructive) { confirmReset = true }
                        .confirmationDialog("Unpair every iPhone?", isPresented: $confirmReset) {
                            Button("Reset Pairing", role: .destructive) { link.resetPairing() }
                        } message: {
                            Text("Phones that scanned the old code stop working until they scan the new one.")
                        }
                }
            }
        }
    }

    @ViewBuilder private var status: some View {
        switch link.state {
        case .off: KitTag(text: "Off")
        case .starting: KitTag(text: "Starting")
        case .listening(let port): KitTag(text: "Listening on port \(String(port))", kind: .good)
        case .failed: KitTag(text: "Not running", kind: .critical)
        }
    }
}

/// A QR code for the pairing string, drawn once per string.
private enum QRCode {
    private static var cache: (text: String, image: NSImage)?

    static func image(for text: String) -> NSImage? {
        if let cache, cache.text == text { return cache.image }
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage,
              let cgImage = CIContext().createCGImage(output, from: output.extent) else { return nil }
        let image = NSImage(cgImage: cgImage, size: output.extent.size)
        cache = (text, image)
        return image
    }
}
