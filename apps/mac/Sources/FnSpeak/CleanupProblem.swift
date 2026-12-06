// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import CryptoKit
import Foundation

/// Why AI cleanup isn't running, in terms of what fixes it. Dictation goes
/// on with the built-in rules meanwhile.
enum CleanupProblem: Equatable, CaseIterable {
    /// No cleanup model on disk.
    case modelMissing
    /// The model file is cut short, isn't a model, or doesn't match the
    /// one FnSpeak publishes.
    case modelDamaged
    /// The model looks fine but didn't start.
    case didNotStart
    /// A model the user added doesn't work, and FnSpeak's own is here.
    case otherModelFails
    /// The app has no llama-server of its own, or one that doesn't run or
    /// can't run a model that's as it should be.
    case appIncomplete
    /// The user's own model, outside this Mac, isn't set up.
    case notSetUp

    /// The cleanup model at `ModelDownloader.Item.cleanup.url`: change these
    /// with it. Only looked at once the model has failed.
    static let downloadBytes: UInt64 = 1_107_409_184
    static let downloadSHA256 = "1a297ed1a17a14f2bdeedb3ccd72de76e8295d4cb3fdf75b5091731c9c3c923d"

    /// `downloaded` is FnSpeak's own model, if it's on disk.
    static func find(error: String, mode: Mode, hasServer: Bool, model: URL?, downloaded: URL?, triedAgain: Bool,
                     isIntact: (URL) -> Bool = isPublishedModel) -> CleanupProblem {
        guard mode == .local else { return .notSetUp }
        if !hasServer || error.contains(cannotRun) { return .appIncomplete }
        guard let model else { return .modelMissing }
        guard triedAgain || looksDamaged(model) else { return .didNotStart }
        if let downloaded, model.lastPathComponent != downloaded.lastPathComponent, !looksDamaged(downloaded) { return .otherModelFails }
        // Nothing wrong with the model, so fetching it again wouldn't help.
        return !looksDamaged(model) && isIntact(model) ? .appIncomplete : .modelDamaged
    }

    /// The core's words for a llama-server macOS wouldn't run, and for one
    /// that never finished loading.
    private static let cannotRun = "couldn't start llama-server"
    private static let tooSlow = "in time"

    /// Whether the app tries once more by itself before saying anything.
    /// Not after a load that timed out: dictation would wait through another.
    static func worthRetrying(_ error: String) -> Bool {
        !error.contains(cannotRun) && !error.contains(tooSlow)
    }

    /// Whether llama-server runs at all, asked once it has failed: one that
    /// can't even print its version is no fault of the model.
    static func runs(_ server: URL) -> Bool {
        let probe = Process()
        probe.executableURL = server
        probe.arguments = ["--version"]
        probe.standardOutput = FileHandle.nullDevice
        probe.standardError = FileHandle.nullDevice
        let done = DispatchSemaphore(value: 0)
        probe.terminationHandler = { _ in done.signal() }
        do { try probe.run() } catch { return false }
        guard done.wait(timeout: .now() + 10) == .success else {
            probe.terminate()
            return true // Slow, not broken.
        }
        return probe.terminationStatus == 0
    }

    static func isModelFile(_ file: URL) -> Bool {
        guard let handle = try? FileHandle(forReadingFrom: file) else { return false }
        defer { try? handle.close() }
        return (try? handle.read(upToCount: 4)) == Data("GGUF".utf8)
    }

    /// Whether `file` is, byte for byte, the model FnSpeak publishes. Reads
    /// all of it, which takes a second or two.
    static func isPublishedModel(_ file: URL) -> Bool {
        sha256(of: file) == downloadSHA256
    }

    static func sha256(of file: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
        defer { try? handle.close() }
        var hash = SHA256()
        do {
            while try autoreleasepool(invoking: {
                guard let chunk = try handle.read(upToCount: 8 << 20), !chunk.isEmpty else { return false }
                hash.update(data: chunk)
                return true
            }) {}
        } catch {
            return nil
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }

    private static func looksDamaged(_ file: URL) -> Bool {
        guard isModelFile(file) else { return true }
        guard file.lastPathComponent == ModelDownloader.Item.cleanup.fileName else { return false }
        let size = (try? FileManager.default.attributesOfItem(atPath: file.path))?[.size] as? UInt64 ?? 0
        return size < downloadBytes
    }

    /// Fixed by fetching the model.
    var needsDownload: Bool { self == .modelMissing || self == .modelDamaged }

    // MARK: - Words

    static let title = "AI cleanup is off"

    func detail(flavor: String = BuildFlavor.name) -> String {
        switch self {
        case .modelMissing:
            return "It needs a model that isn't on this Mac yet. You can keep dictating without it."
        case .modelDamaged:
            return "The cleanup model on this Mac doesn't work. Download it again to turn cleanup back on. You can keep dictating meanwhile."
        case .didNotStart:
            return "The cleanup model didn't start. You can keep dictating without it."
        case .otherModelFails:
            return "The cleanup model you chose doesn't work. FnSpeak's own model is on this Mac and can take over."
        case .notSetUp:
            return "Your own model isn't set up yet. You can keep dictating without it."
        case .appIncomplete:
            switch flavor {
            case "tester": return "Part of this tester build is missing or damaged. Send a report to get a new one. You can keep dictating meanwhile."
            case "developer": return "This developer build's llama-server is missing or doesn't work. Build and install it again."
            default:
                return "Part of FnSpeak is missing or damaged. Download it again and drag it into Applications. Your settings and history stay."
            }
        }
    }

    /// The button that fixes it. Nil only for the owner's own build.
    func button(flavor: String = BuildFlavor.name) -> String? {
        let size = ModelDownloader.Item.cleanup.size
        switch self {
        case .modelMissing: return "Download (\(size))"
        case .modelDamaged: return "Download Again (\(size))"
        case .didNotStart: return "Try Again"
        case .otherModelFails: return "Use FnSpeak's Model"
        case .notSetUp: return "Set Up…"
        case .appIncomplete:
            switch flavor {
            case "tester": return "Report a Problem…"
            case "developer": return nil
            default: return "Get FnSpeak Again"
            }
        }
    }
}
