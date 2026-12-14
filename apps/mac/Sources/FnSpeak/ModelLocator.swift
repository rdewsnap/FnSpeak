// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Finds model files and the llama-server binary. Models live in
/// ~/Library/Application Support/FnSpeak/Models (scripts/fetch-models.sh
/// puts them there).
enum ModelLocator {
    /// The stand-in data folder a developer run was given, if any.
    static func standInDataDirectory(environment: [String: String]) -> String? {
        guard let dir = environment["FNSPEAK_DATA_DIR"], !dir.isEmpty else { return nil }
        return dir
    }

    /// The one-time move from FnSpeak reads, writes and deletes real
    /// Keychain items and settings: never on a stand-in data folder.
    static func runsLegacyMigration(environment: [String: String]) -> Bool {
        standInDataDirectory(environment: environment) == nil
    }

    static var supportDirectory: URL {
        // For development: keep a test run away from your real notes and history.
        if let override = ProcessInfo.processInfo.environment["FNSPEAK_DATA_DIR"], !override.isEmpty {
            return URL(fileURLWithPath: override, isDirectory: true)
        }
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return base.appendingPathComponent("FnSpeak", isDirectory: true)
    }

    static var modelsDirectory: URL { supportDirectory.appendingPathComponent("Models", isDirectory: true) }

    /// First `ggml-*.bin` Whisper model, preferring large-v3-turbo.
    static var whisperModel: URL? {
        let files = contents(of: modelsDirectory).filter { $0.lastPathComponent.hasPrefix("ggml-") && $0.pathExtension == "bin" }
        return files.first { $0.lastPathComponent.contains("large-v3-turbo") } ?? files.first
    }

    /// A Parakeet sherpa-onnx export: a folder with tokens.txt and an encoder.
    static var parakeetModel: URL? {
        contents(of: modelsDirectory).first { dir in
            dir.lastPathComponent.lowercased().contains("parakeet")
                && FileManager.default.fileExists(atPath: dir.appendingPathComponent("tokens.txt").path)
        }
    }

    /// The speaker-embedding model the app downloads: 3D-Speaker CAM++,
    /// trained on English and Chinese, from sherpa-onnx's speaker models.
    static let speakerModelName = "3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx"

    /// Where the downloaded speaker model lands.
    static var defaultSpeakerModel: URL { modelsDirectory.appendingPathComponent(speakerModelName) }

    /// The model that tells far-side voices apart in meetings: the default
    /// one, else any other sherpa-onnx speaker model dropped in the folder.
    static var speakerModel: URL? {
        if FileManager.default.fileExists(atPath: defaultSpeakerModel.path) { return defaultSpeakerModel }
        return contents(of: modelsDirectory).first { file in
            let name = file.lastPathComponent.lowercased()
            return file.pathExtension == "onnx"
                && ["3dspeaker", "wespeaker", "speakerverification", "titanet"].contains { name.contains($0) }
        }
    }

    /// UserDefaults key for the file name of the cleanup model, chosen in
    /// Settings → Cleanup. Empty means pick one automatically.
    static let cleanupModelKey = "cleanupModel"

    /// Every GGUF in the models folder.
    static var cleanupModelCandidates: [URL] {
        contents(of: modelsDirectory).filter { $0.pathExtension == "gguf" }
    }

    /// The cleanup model: the one chosen in settings, else a FnSpeak
    /// fine-tune if present, else any GGUF.
    static var cleanupModel: URL? {
        let files = cleanupModelCandidates
        if let name = UserDefaults.standard.string(forKey: cleanupModelKey), !name.isEmpty,
           let chosen = files.first(where: { $0.lastPathComponent == name }) {
            return chosen
        }
        return files.first { isFineTune($0) } ?? files.first
    }

    /// The cleanup model the app downloads, if it's on disk.
    static var downloadedCleanupModel: URL? {
        cleanupModelCandidates.first { $0.lastPathComponent == ModelDownloader.Item.cleanup.fileName }
    }

    /// Clean up with the downloaded model, whatever else is in the folder.
    static func useDownloadedCleanupModel() {
        guard downloadedCleanupModel != nil, cleanupModel != downloadedCleanupModel else { return }
        UserDefaults.standard.set(ModelDownloader.Item.cleanup.fileName, forKey: cleanupModelKey)
    }

    /// What "Automatic" resolves to, for the picker.
    static var automaticCleanupModelName: String {
        let files = cleanupModelCandidates
        return (files.first { isFineTune($0) } ?? files.first)?.lastPathComponent ?? "none found"
    }

    /// A model trained for cleanup, under the app's current or former name.
    static func isFineTune(_ url: URL) -> Bool {
        let name = url.lastPathComponent.lowercased()
        return name.contains("fnspeak") || name.contains("fnspeak")
    }

    /// The model meeting summaries are written with, when the cleanup model
    /// is one trained only for cleanup: those tidy text but can't summarize.
    /// The largest general-purpose GGUF in the folder, if there is one.
    static var summaryModel: URL? {
        guard let main = cleanupModel, isFineTune(main) else { return nil }
        let size = { (url: URL) in (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0 }
        return cleanupModelCandidates.filter { !isFineTune($0) }.max { size($0) < size($1) }
    }

    /// The cleanup model on disk can't write summaries and nothing else
    /// here can, whatever mode is in use.
    static var lacksSummaryModel: Bool {
        guard let main = cleanupModel else { return false }
        return isFineTune(main) && summaryModel == nil
    }

    /// Local mode with a cleanup-only model and nothing to summarize with.
    static var summaryNeedsModel: Bool {
        guard Preferences.shared.mode == "local", !Preferences.shared.usesCloud, let main = cleanupModel else { return false }
        return isFineTune(main) && summaryModel == nil
    }

    /// UserDefaults key for the file name of the fast model, chosen in
    /// Settings → Advanced.
    static let fastModelKey = "fastCleanupModel"

    /// GGUFs that could serve as the fast model: everything but the main one.
    static var fastModelCandidates: [URL] {
        let main = cleanupModel
        return contents(of: modelsDirectory).filter { $0.pathExtension == "gguf" && $0 != main }
    }

    /// The fast model for simple dictations, if one is chosen and still on disk.
    static var fastCleanupModel: URL? {
        guard let name = UserDefaults.standard.string(forKey: fastModelKey), !name.isEmpty else { return nil }
        return fastModelCandidates.first { $0.lastPathComponent == name }
    }

    /// The word packs: bundled in Resources/wordpacks, or the repo's
    /// wordpacks/packs when running a development build.
    static var wordPacksDirectory: URL? {
        var candidates = [Bundle.main.resourceURL?.appendingPathComponent("wordpacks", isDirectory: true)]
        if let override = ProcessInfo.processInfo.environment["FNSPEAK_WORDPACKS_DIR"], !override.isEmpty {
            candidates.insert(URL(fileURLWithPath: override, isDirectory: true), at: 0)
        }
        // A build run from the repo without a bundle: apps/mac/Sources/FnSpeak → wordpacks/packs.
        candidates.append(URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../wordpacks/packs", isDirectory: true).standardized)
        var isDir: ObjCBool = false
        return candidates.compactMap { $0 }.first { FileManager.default.fileExists(atPath: $0.path, isDirectory: &isDir) && isDir.boolValue }
    }

    /// The app's own, which every complete copy has.
    static var bundledLlamaServer: URL? {
        Bundle.main.resourceURL?.appendingPathComponent("llama-server").executableOrNil
    }

    /// Bundled in the app's Resources, else Homebrew's.
    static var llamaServer: URL? {
        let candidates = [
            bundledLlamaServer,
            URL(fileURLWithPath: "/opt/homebrew/bin/llama-server"),
            URL(fileURLWithPath: "/usr/local/bin/llama-server"),
        ]
        return candidates.lazy.compactMap { $0?.executableOrNil }.first
    }

    private static func contents(of dir: URL) -> [URL] {
        (try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil))?
            .sorted { $0.lastPathComponent < $1.lastPathComponent } ?? []
    }
}

private extension URL {
    var executableOrNil: URL? { FileManager.default.isExecutableFile(atPath: path) ? self : nil }
}
