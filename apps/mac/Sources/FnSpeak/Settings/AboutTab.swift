// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

struct AboutTab: View {
    private static let credits: [(name: String, license: String, url: String)] = [
        ("whisper.cpp", "MIT", "https://github.com/ggml-org/whisper.cpp"),
        ("sherpa-onnx", "Apache 2.0", "https://github.com/k2-fsa/sherpa-onnx"),
        ("llama.cpp", "MIT", "https://github.com/ggml-org/llama.cpp"),
    ]

    var body: some View {
        KitForm {
            KitSection {
                HStack(spacing: 14) {
                    Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 56, height: 56)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("FnSpeak").font(.title2.bold())
                        Text("Version \(AppInfo.version) (\(AppInfo.build))").foregroundStyle(.secondary)
                        Text("Dictation that learns how you talk.").foregroundStyle(.secondary)
                        #if FNSPEAK_TESTER
                        Label("Tester build \(BuildFlavor.commit)", systemImage: "ladybug.fill")
                            .foregroundStyle(Theme.warning)
                        #elseif FNSPEAK_CAPTURE
                        Label("Developer build \(BuildFlavor.commit): captures your dictations on this Mac", systemImage: "hammer.fill")
                            .foregroundStyle(Theme.warning)
                        #endif
                    }
                }
                Link("FnSpeak on GitHub", destination: AppInfo.repoURL)
                Link("Release notes and downloads", destination: AppInfo.releasesURL)
            }

            KitSection(title: "License") {
                Text("FnSpeak is free software under the GNU Affero General Public License, version 3 or later. © 2026 Ryan Dewsnap.")
            }

            KitSection(title: "Built with") {
                ForEach(Self.credits, id: \.name) { credit in
                    LabeledContent {
                        Text(credit.license).foregroundStyle(.secondary)
                    } label: {
                        Link(credit.name, destination: URL(string: credit.url)!)
                    }
                }
                Text("Thanks to the authors and contributors of these projects.")
                    .font(.callout).foregroundStyle(.secondary)
                if let notices = Bundle.main.url(forResource: "THIRD-PARTY-NOTICES", withExtension: "txt") {
                    Button("Third-party licenses") { NSWorkspace.shared.open(notices) }
                        .buttonStyle(.link)
                }
            }
            ServiceLogo.NoticeSection()
        }
    }
}
