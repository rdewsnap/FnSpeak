// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation

/// Downloads the models FnSpeak needs into the models folder, so a fresh
/// install works without the repo's scripts. Nothing is fetched until the
/// user asks for it.
final class ModelDownloader: NSObject, ObservableObject, URLSessionDownloadDelegate {
    static let shared = ModelDownloader()

    /// FnSpeak's own fine-tuned cleanup model, under MODEL-LICENSE.md with
    /// the licence text in its metadata. `CleanupProblem.downloadBytes` and
    /// `downloadSHA256` describe this file: change them with it.
    static let cleanupModelURL = URL(string: "https://github.com/rdewsnap/FnSpeak/releases/download/cleanup-r5/fnspeak-cleanup-qwen3-1.7b-Q4_K_M.gguf")!

    enum Item: String, CaseIterable, Identifiable {
        case whisper, cleanup, speakers
        /// Not offered anywhere any more: local speech is Whisper. Kept so
        /// code that still names it compiles and a folder already on disk
        /// is still recognised (docs/cloud-only.md).
        case parakeet
        /// The general model, wanted for meeting summaries because the
        /// cleanup download is a small model trained only for cleanup.
        case general

        var id: String { rawValue }

        var title: String {
            switch self {
            case .whisper: return "Speech model (Whisper large-v3-turbo)"
            case .cleanup: return "Cleanup model (FnSpeak, Qwen3 1.7B)"
            case .parakeet: return "Speech model (not used)"
            case .speakers: return "Speaker model (CAM++)"
            case .general: return "Summary model (Qwen3 4B)"
            }
        }

        /// Shown next to the button, so nobody starts 2.5 GB by accident.
        var size: String { Self.label(megabytes: megabytes) }

        /// Roughly what the download weighs, for sizes and shared progress.
        var megabytes: Int {
            switch self {
            case .whisper: return 550
            case .cleanup: return 1_100
            case .general: return 2_500
            case .parakeet: return 650
            case .speakers: return 28
            }
        }

        /// "550 MB", "1.1 GB".
        static func label(megabytes: Int) -> String {
            megabytes < 1_000 ? "\(megabytes) MB" : String(format: "%.1f GB", Double(megabytes) / 1_000)
        }

        var source: String {
            switch self {
            case .whisper, .general: return "huggingface.co"
            case .cleanup, .parakeet, .speakers: return "github.com"
            }
        }

        var url: URL {
            switch self {
            case .whisper:
                return URL(string: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin")!
            case .cleanup:
                return ModelDownloader.cleanupModelURL
            case .general:
                return URL(string: "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/main/Qwen3-4B-Instruct-2507-Q4_K_M.gguf")!
            case .parakeet:
                return URL(string: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2")!
            case .speakers:
                // "recongition" is how the release tag is spelled upstream.
                return URL(string: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/\(ModelLocator.speakerModelName)")!
            }
        }

        /// What the user is told when the download doesn't come through
        /// (the server says no, it's missing, or there's no connection). The
        /// reason goes to the log only. Without the cleanup model local
        /// cleanup uses the filter, so nothing else stops working.
        var unavailable: String {
            let name: String
            switch self {
            case .whisper, .parakeet: name = "speech model"
            case .cleanup: name = "cleanup model"
            case .speakers: name = "speaker model"
            case .general: name = "summary model"
            }
            return "The \(name) isn't available right now. Try again later."
        }

        /// What the download is saved as in the models folder.
        var fileName: String {
            switch self {
            case .whisper: return "ggml-large-v3-turbo-q5_0.bin"
            case .cleanup: return "fnspeak-cleanup-qwen3-1.7b-Q4_K_M.gguf"
            case .general: return "Qwen3-4B-Instruct-2507-Q4_K_M.gguf"
            case .parakeet: return "parakeet.tar.bz2"
            case .speakers: return ModelLocator.speakerModelName
            }
        }

        /// Whether a usable model of this kind is already on disk.
        var isPresent: Bool {
            switch self {
            case .whisper: return ModelLocator.whisperModel != nil
            case .cleanup: return ModelLocator.cleanupModel != nil
            case .parakeet: return ModelLocator.parakeetModel != nil
            case .speakers: return ModelLocator.speakerModel != nil
            case .general: return ModelDownloader.hasGeneralModel
            }
        }
    }

    enum State: Equatable {
        case idle
        /// 0...1, or nil while the size isn't known yet.
        case downloading(Double?)
        case unpacking
        case failed(String)
    }

    @Published private(set) var states: [Item: State] = [:]
    /// Goes up when a model lands, so views re-check what's on disk.
    @Published private(set) var revision = 0

    /// Called on the main queue when a model is ready to use.
    var onReady: ((Item) -> Void)?

    private let configuration: URLSessionConfiguration
    private lazy var session = URLSession(configuration: configuration, delegate: self, delegateQueue: .main)

    /// `configuration` lets a test answer the requests itself.
    init(configuration: URLSessionConfiguration = .default) {
        self.configuration = configuration
        super.init()
    }
    private var tasks: [Item: URLSessionDownloadTask] = [:]

    func state(_ item: Item) -> State { states[item] ?? .idle }

    var isBusy: Bool {
        states.values.contains { state in
            switch state {
            case .downloading, .unpacking: return true
            case .idle, .failed: return false
            }
        }
    }

    /// The general model is on disk, whichever model does the cleanup.
    static var hasGeneralModel: Bool {
        FileManager.default.fileExists(atPath: ModelLocator.modelsDirectory.appendingPathComponent(Item.general.fileName).path)
    }

    /// `replacing`: fetch it though there's one on disk, which stays until
    /// the new one is here.
    func download(_ item: Item, replacing: Bool = false) {
        guard tasks[item] == nil, state(item) != .unpacking, replacing || !item.isPresent else { return }
        let task = session.downloadTask(with: item.url)
        task.taskDescription = item.rawValue
        tasks[item] = task
        states[item] = .downloading(nil)
        Log.info("Downloading \(item.rawValue) model from \(item.source)")
        task.resume()
    }

    func cancel(_ item: Item) {
        tasks[item]?.cancel()
        tasks[item] = nil
        states[item] = .idle
    }

    // MARK: - One install for several models

    /// Fetch everything in `items` that isn't on disk yet, as one install.
    func install(_ items: [Item]) {
        items.forEach { download($0) }
    }

    func cancel(_ items: [Item]) {
        items.forEach(cancel)
    }

    /// Throw away a model on disk that wouldn't load and fetch it again.
    func redownload(_ item: Item) {
        let file = item == .whisper ? ModelLocator.whisperModel : ModelLocator.modelsDirectory.appendingPathComponent(item.fileName)
        if let file {
            do {
                try FileManager.default.removeItem(at: file)
            } catch {
                Log.error("Couldn't remove the \(item.rawValue) model to download it again: \(error.localizedDescription)")
            }
        }
        revision += 1
        download(item)
    }

    /// How an install of several models stands, shown as one bar.
    enum Progress: Equatable {
        /// Not started, or cancelled.
        case idle
        /// 0...1 over everything, weighted by size.
        case running(Double)
        /// At least one didn't come down; the rest may have.
        case failed(String)
        /// Everything is on disk.
        case done
    }

    func progress(of items: [Item]) -> Progress {
        Self.progress(items.map { ($0, state($0), $0.isPresent) })
    }

    /// The pieces: each model, its state, and whether it's on disk.
    static func progress(_ parts: [(item: Item, state: State, present: Bool)]) -> Progress {
        if parts.allSatisfy(\.present) { return .done }
        let running = parts.contains { part in
            switch part.state {
            case .downloading, .unpacking: return !part.present
            case .idle, .failed: return false
            }
        }
        // A model that didn't come through doesn't hide the others still
        // coming: the bar runs over those, and the failure shows once
        // they're done (`failure(_:)` has it meanwhile).
        if !running, let failure = failure(parts) { return .failed(failure) }
        guard running else { return .idle }
        let counted = parts.filter { part in
            if case .failed = part.state, !part.present { return false }
            return true
        }
        let total = counted.reduce(0) { $0 + $1.item.megabytes }
        let fetched = counted.reduce(0.0) { sum, part in
            let share: Double
            if part.present {
                share = 1
            } else if case .downloading(let fraction) = part.state {
                share = fraction ?? 0
            } else if case .unpacking = part.state {
                share = 1
            } else {
                share = 0
            }
            return sum + share * Double(part.item.megabytes)
        }
        return .running(total > 0 ? fetched / Double(total) : 0)
    }

    /// The first model in `items` that didn't come through, if any.
    func failure(of items: [Item]) -> String? {
        Self.failure(items.map { ($0, state($0), $0.isPresent) })
    }

    static func failure(_ parts: [(item: Item, state: State, present: Bool)]) -> String? {
        parts.lazy.compactMap { part -> String? in
            if case .failed(let message) = part.state, !part.present { return message }
            return nil
        }.first
    }

    // MARK: - URLSessionDownloadDelegate

    private func item(for task: URLSessionTask) -> Item? {
        task.taskDescription.flatMap(Item.init(rawValue:))
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData bytesWritten: Int64,
                    totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        guard let item = item(for: downloadTask), tasks[item] === downloadTask else { return }
        let fraction = totalBytesExpectedToWrite > 0 ? Double(totalBytesWritten) / Double(totalBytesExpectedToWrite) : nil
        // Publishing every chunk would redraw far too often.
        if case .downloading(let shown) = state(item), let shown, let fraction, fraction - shown < 0.005 { return }
        states[item] = .downloading(fraction)
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let item = item(for: downloadTask), tasks[item] === downloadTask else { return }
        if let http = downloadTask.response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
            return fail(item, item.unavailable, detail: "HTTP \(http.statusCode)")
        }
        // A sign-in page or an error page, say from a hotel's Wi-Fi.
        if item.fileName.hasSuffix(".gguf"), !CleanupProblem.isModelFile(location) {
            return fail(item, "What arrived isn't the model. Check your connection and try again.", detail: "not a GGUF file")
        }
        // The temporary file is gone once this returns, so move it now.
        let folder = ModelLocator.modelsDirectory
        let destination = folder.appendingPathComponent(item.fileName)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try? FileManager.default.removeItem(at: destination)
            try FileManager.default.moveItem(at: location, to: destination)
        } catch {
            return fail(item, "Couldn't save the \(item == .cleanup ? "cleanup" : "downloaded") model on this Mac.", detail: error.localizedDescription)
        }
        tasks[item] = nil
        if item == .parakeet {
            unpackParakeet(destination)
        } else {
            finish(item)
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let error, let item = item(for: task), tasks[item] === task else { return }
        if (error as NSError).code == NSURLErrorCancelled { return }
        fail(item, item.unavailable, detail: "\((error as NSError).domain) \((error as NSError).code)")
    }

    /// `message` is for the user; `detail` only goes to the log.
    private func fail(_ item: Item, _ message: String, detail: String? = nil) {
        tasks[item] = nil
        states[item] = .failed(message)
        Log.error("Downloading \(item.rawValue) model failed: \(detail ?? message)")
    }

    private func finish(_ item: Item) {
        states[item] = .idle
        revision += 1
        Log.info("Downloaded \(item.rawValue) model")
        onReady?(item)
    }

    /// Parakeet comes as an archive of a folder; unpack it next to the others.
    private func unpackParakeet(_ archive: URL) {
        states[.parakeet] = .unpacking
        let folder = ModelLocator.modelsDirectory
        DispatchQueue.global(qos: .utility).async {
            let scratch = folder.appendingPathComponent("parakeet-unpack", isDirectory: true)
            var problem: String?
            do {
                try? FileManager.default.removeItem(at: scratch)
                try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
                let tar = Process()
                tar.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
                tar.arguments = ["-xjf", archive.path, "-C", scratch.path]
                try tar.run()
                tar.waitUntilExit()
                guard tar.terminationStatus == 0,
                      let inner = try FileManager.default.contentsOfDirectory(at: scratch, includingPropertiesForKeys: nil).first
                else { throw CocoaError(.fileReadCorruptFile) }
                let destination = folder.appendingPathComponent("parakeet-tdt-0.6b-v2", isDirectory: true)
                try? FileManager.default.removeItem(at: destination)
                try FileManager.default.moveItem(at: inner, to: destination)
            } catch {
                problem = "Couldn't unpack the download."
            }
            try? FileManager.default.removeItem(at: scratch)
            try? FileManager.default.removeItem(at: archive)
            DispatchQueue.main.async {
                if let problem { self.fail(.parakeet, problem) } else { self.finish(.parakeet) }
            }
        }
    }
}
