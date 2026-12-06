// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// "AI cleanup is off", why, and the one button that puts it right, with
/// the download's progress in its place while that runs.
struct CleanupFixRow: View {
    @ObservedObject var engine: EngineController
    let problem: CleanupProblem
    /// On the settings page itself, where a button to it would do nothing.
    var inSettings = false
    @ObservedObject private var downloader = ModelDownloader.shared

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "wand.and.stars").foregroundStyle(.orange).frame(width: 18).padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(CleanupProblem.title).fontWeight(.medium)
                Text(detail).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            control
        }
    }

    private var detail: String {
        if engine.restartingCleanup { return "Starting it now. This can take a few seconds." }
        switch downloader.state(.cleanup) {
        case .downloading(let fraction):
            let size = ModelDownloader.Item.cleanup.size
            return fraction.map { "Downloading, \(Int($0 * 100))% of \(size). You can keep dictating." } ?? "Starting the download…"
        case .failed(let message) where problem.needsDownload:
            return "The download didn't finish. \(message)"
        default:
            return problem.detail()
        }
    }

    @ViewBuilder private var control: some View {
        if engine.restartingCleanup {
            ProgressView().controlSize(.small)
        } else if case .downloading(let fraction) = downloader.state(.cleanup) {
            HStack(spacing: 8) {
                ProgressView(value: fraction ?? 0).frame(width: 90)
                Button("Cancel") { downloader.cancel(.cleanup) }
            }
        } else if let title = problem.button(), !(inSettings && problem == .notSetUp) {
            Button(title) { problem.fix(engine) }
        }
    }
}

extension CleanupProblem {
    /// What its button does.
    func fix(_ engine: EngineController) {
        switch self {
        case .modelMissing, .modelDamaged:
            ModelDownloader.shared.download(.cleanup, replacing: true)
        case .didNotStart:
            engine.reconfigureCleanup(triedAgain: true)
        case .otherModelFails:
            ModelLocator.useDownloadedCleanupModel()
            engine.reconfigureCleanup()
        case .notSetUp:
            SettingsRouter.shared.tab = .cleanup
        case .appIncomplete:
            #if FNSPEAK_TESTER
            ProblemReportWindow.show()
            #else
            NSWorkspace.shared.open(AppInfo.downloadURL)
            #endif
        }
    }
}
