// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import Foundation
import Network
import Security

/// The network half of the phone link: a TLS listener keyed by the pairing
/// key, taking one request per connection. It knows nothing about the
/// engine; `handle` answers each request. The protocol is described on
/// `PhoneLink`.
///
/// Everything here runs on `queue`, except the two callbacks, which are
/// called on the main queue.
final class PhoneLinkListener {
    enum Event {
        case listening(port: UInt16)
        case failed(String)
    }

    enum Request {
        case ping
        /// 16 kHz mono samples, ready for the engine.
        case dictate(audio: [Float], textBefore: String, appName: String)
    }

    static let serviceType = "_fnspeak-link._tcp"
    static let pskIdentity = "fnspeak-link"
    static let defaultPort: UInt16 = 47823

    private static let maxHeaderBytes = 64 * 1024
    private static let maxAudioBytes = 32 * 1024 * 1024
    /// Connections being read or answered at once. More than this are told
    /// to try again; far more are dropped without a word.
    private static let maxConnections = 4
    /// A connection that sends nothing for this long is closed.
    private static let idleTimeout: TimeInterval = 15
    /// Rates the phone may record at. Anything but 16 kHz is converted.
    private static let sampleRates: Set<Int> = [8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000]
    /// Text before the cursor beyond this is no help to the cleanup.
    private static let maxTextBefore = 2_000

    private let key: Data
    private let name: String
    private let onEvent: (PhoneLinkListener, Event) -> Void
    private let handle: (Request, @escaping ([String: Any]) -> Void) -> Void
    private let queue = DispatchQueue(label: "com.fnspeak.phone-link", qos: .userInitiated)
    private var listener: NWListener?
    private var connections: [ObjectIdentifier: Connection] = [:]
    private var stopped = false

    /// `onEvent` reports where it's listening, or why it couldn't. `handle`
    /// gets each request and calls its reply once, from any thread.
    init(key: Data, name: String,
         onEvent: @escaping (PhoneLinkListener, Event) -> Void,
         handle: @escaping (Request, @escaping ([String: Any]) -> Void) -> Void) {
        self.key = key
        self.name = name
        self.onEvent = onEvent
        self.handle = handle
    }

    func start() {
        queue.async { self.listen(on: NWEndpoint.Port(rawValue: Self.defaultPort) ?? .any, canFallBack: true) }
    }

    func stop() {
        queue.async {
            self.stopped = true
            self.listener?.cancel()
            self.listener = nil
            for connection in self.connections.values { connection.close() }
            self.connections.removeAll()
        }
    }

    // MARK: - Listening

    private func listen(on port: NWEndpoint.Port, canFallBack: Bool) {
        guard !stopped else { return }
        let listener: NWListener
        do {
            listener = try NWListener(using: parameters(), on: port)
        } catch {
            if canFallBack { return listen(on: .any, canFallBack: false) }
            return report(.failed("Couldn't open a port for your iPhone (\(error.localizedDescription))."))
        }
        // Bonjour, so a phone on the same network finds the Mac by name.
        listener.service = NWListener.Service(name: name, type: Self.serviceType)
        listener.stateUpdateHandler = { [weak self, weak listener] state in
            guard let self, let listener, self.listener === listener else { return }
            switch state {
            case .ready:
                let port = listener.port?.rawValue ?? 0
                Log.info("Phone link listening on port \(port)")
                self.report(.listening(port: port))
            case .failed(let error), .waiting(let error):
                if canFallBack, case .posix(.EADDRINUSE) = error {
                    // Something else has the usual port: take any free one.
                    // The pairing code carries the port, so the phone follows.
                    Log.info("Phone link: port \(Self.defaultPort) is taken, using another")
                    listener.cancel()
                    self.listener = nil
                    return self.listen(on: .any, canFallBack: false)
                }
                guard case .failed = state else { return }
                Log.error("Phone link stopped: \(error.localizedDescription)")
                listener.cancel()
                self.listener = nil
                self.report(.failed("The link stopped (\(error.localizedDescription)). Turn it off and on to try again."))
            default:
                break
            }
        }
        listener.newConnectionHandler = { [weak self] connection in self?.accept(connection) }
        self.listener = listener
        listener.start(queue: queue)
    }

    /// TLS 1.2 with the pairing key as a pre-shared key, so only a phone
    /// that scanned the code can connect, and no certificate is involved.
    private func parameters() -> NWParameters {
        let tls = NWProtocolTLS.Options()
        let options = tls.securityProtocolOptions
        let psk = key.withUnsafeBytes { DispatchData(bytes: $0) }
        let identity = Data(Self.pskIdentity.utf8).withUnsafeBytes { DispatchData(bytes: $0) }
        sec_protocol_options_add_pre_shared_key(options, psk as __DispatchData, identity as __DispatchData)
        if let suite = tls_ciphersuite_t(rawValue: UInt16(TLS_PSK_WITH_AES_128_GCM_SHA256)) {
            sec_protocol_options_append_tls_ciphersuite(options, suite)
        }
        sec_protocol_options_set_min_tls_protocol_version(options, .TLSv12)
        sec_protocol_options_set_max_tls_protocol_version(options, .TLSv12)
        return NWParameters(tls: tls, tcp: NWProtocolTCP.Options())
    }

    private func report(_ event: Event) {
        DispatchQueue.main.async { self.onEvent(self, event) }
    }

    // MARK: - Connections

    private func accept(_ nw: NWConnection) {
        guard !stopped, connections.count < Self.maxConnections * 2 else { return nw.cancel() }
        let full = connections.count >= Self.maxConnections
        let connection = Connection(nw, queue: queue, idleTimeout: Self.idleTimeout)
        let id = ObjectIdentifier(connection)
        connections[id] = connection
        connection.onClose = { [weak self] in self?.connections[id] = nil }
        nw.stateUpdateHandler = { [weak self, weak connection] state in
            guard let self, let connection else { return }
            switch state {
            case .ready:
                if full {
                    connection.finish(Self.failure("Your Mac is busy with other requests. Try again in a moment."))
                } else {
                    self.serve(connection)
                }
            case .failed(let error):
                // Most often a phone with an old key, after Reset Pairing.
                Log.debug("Phone link connection failed: \(error.localizedDescription)")
                connection.close()
            case .cancelled:
                connection.close()
            default:
                break
            }
        }
        connection.start()
    }

    /// Read one request, answer it, close.
    private func serve(_ connection: Connection) {
        connection.read(4) { [weak self] lengthBytes in
            guard let self else { return }
            let length = lengthBytes.reduce(0) { $0 << 8 | Int($1) }
            guard length > 0, length <= Self.maxHeaderBytes else {
                return connection.finish(Self.failure("Your Mac couldn't read that request. Update the FnSpeak iPhone app."))
            }
            connection.read(length) { headerBytes in
                guard let header = (try? JSONSerialization.jsonObject(with: headerBytes)) as? [String: Any] else {
                    return connection.finish(Self.failure("Your Mac couldn't read that request. Update the FnSpeak iPhone app."))
                }
                switch Self.parse(header) {
                case .failure(let problem):
                    connection.finish(Self.failure(problem.message))
                case .success(.ping):
                    connection.stopTimer()
                    self.deliver(.ping, to: connection)
                case .success(.dictate(let bytes, let rate, let textBefore, let appName)):
                    connection.read(bytes) { audio in
                        connection.stopTimer()
                        guard let samples = Self.samples(from: audio, rate: rate) else {
                            return connection.finish(Self.failure("Your Mac couldn't read that recording. Try again."))
                        }
                        self.deliver(.dictate(audio: samples, textBefore: textBefore, appName: appName), to: connection)
                    }
                }
            }
        }
    }

    private func deliver(_ request: Request, to connection: Connection) {
        DispatchQueue.main.async {
            self.handle(request) { [weak self] reply in
                self?.queue.async { connection.finish(reply) }
            }
        }
    }

    static func failure(_ message: String) -> [String: Any] {
        ["ok": false, "error": message]
    }

    // MARK: - Requests

    private enum Header {
        case ping
        case dictate(bytes: Int, rate: Int, textBefore: String, appName: String)
    }

    private struct Problem: Error {
        let message: String
        static let version = Problem(message: "Update FnSpeak on your iPhone and your Mac so they can work together.")
        static let format = Problem(message: "Your Mac can't use that audio format. Update the FnSpeak iPhone app.")
    }

    private static func parse(_ header: [String: Any]) -> Result<Header, Problem> {
        guard header["v"] as? Int == 1 else { return .failure(.version) }
        switch header["type"] as? String {
        case "ping":
            return .success(.ping)
        case "dictate":
            guard let bytes = header["audio_bytes"] as? Int else { return .failure(.format) }
            guard bytes > 0 else { return .failure(Problem(message: "No audio arrived. Try again.")) }
            guard bytes <= maxAudioBytes else {
                return .failure(Problem(message: "That recording is too long for your Mac. Keep it under 15 minutes."))
            }
            guard (header["encoding"] as? String ?? "pcm_s16le") == "pcm_s16le", bytes % 2 == 0,
                  (header["channels"] as? Int ?? 1) == 1 else { return .failure(.format) }
            let rate = header["sample_rate"] as? Int ?? 16_000
            guard sampleRates.contains(rate) else { return .failure(.format) }
            let text = header["text_before"] as? String ?? ""
            let appName = (header["app_name"] as? String).flatMap { $0.isEmpty ? nil : String($0.prefix(100)) } ?? "iPhone"
            return .success(.dictate(bytes: bytes, rate: rate, textBefore: String(text.suffix(maxTextBefore)), appName: appName))
        default:
            return .failure(.version)
        }
    }

    /// Little-endian 16-bit samples to the 16 kHz floats the engine takes.
    static func samples(from data: Data, rate: Int) -> [Float]? {
        let count = data.count / 2
        var floats = [Float](repeating: 0, count: count)
        data.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            for i in 0..<count {
                let value = Int16(bitPattern: UInt16(raw[2 * i]) | UInt16(raw[2 * i + 1]) << 8)
                floats[i] = Float(value) / 32_768
            }
        }
        return rate == 16_000 ? floats : resample(floats, from: rate)
    }

    /// The same converter the recorder uses for the microphone.
    private static func resample(_ samples: [Float], from rate: Int) -> [Float]? {
        guard !samples.isEmpty,
              let input = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: Double(rate), channels: 1, interleaved: false),
              let output = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false),
              let converter = AVAudioConverter(from: input, to: output),
              let source = AVAudioPCMBuffer(pcmFormat: input, frameCapacity: AVAudioFrameCount(samples.count)),
              let target = AVAudioPCMBuffer(pcmFormat: output,
                                            frameCapacity: AVAudioFrameCount(Double(samples.count) * 16_000 / Double(rate)) + 4_096)
        else { return nil }
        source.frameLength = AVAudioFrameCount(samples.count)
        samples.withUnsafeBufferPointer { source.floatChannelData![0].update(from: $0.baseAddress!, count: samples.count) }
        var handedOver = false
        var error: NSError?
        let status = converter.convert(to: target, error: &error) { _, inputStatus in
            if handedOver {
                inputStatus.pointee = .endOfStream
                return nil
            }
            handedOver = true
            inputStatus.pointee = .haveData
            return source
        }
        guard status != .error, let channel = target.floatChannelData?[0] else { return nil }
        return Array(UnsafeBufferPointer(start: channel, count: Int(target.frameLength)))
    }
}

/// One phone's request: reading with an idle timeout, then the answer.
private final class Connection {
    private let nw: NWConnection
    private let queue: DispatchQueue
    private let idleTimeout: TimeInterval
    private var timer: DispatchWorkItem?
    private var closed = false
    private var finished = false
    var onClose: (() -> Void)?

    init(_ nw: NWConnection, queue: DispatchQueue, idleTimeout: TimeInterval) {
        self.nw = nw
        self.queue = queue
        self.idleTimeout = idleTimeout
    }

    func start() {
        touch()
        nw.start(queue: queue)
    }

    /// Exactly `count` bytes, in pieces. Gives up quietly if the phone
    /// hangs up or goes quiet.
    func read(_ count: Int, _ done: @escaping (Data) -> Void) {
        var buffer = Data()
        buffer.reserveCapacity(count)
        func next() {
            nw.receive(minimumIncompleteLength: 1, maximumLength: min(count - buffer.count, 1 << 20)) { [weak self] content, _, isComplete, error in
                guard let self, !self.closed else { return }
                if let content {
                    buffer.append(content)
                    self.touch()
                }
                if buffer.count >= count { return done(buffer) }
                if error != nil || isComplete { return self.close() }
                next()
            }
        }
        next()
    }

    /// Reading is done; the answer can take as long as the engine needs.
    func stopTimer() {
        timer?.cancel()
        timer = nil
    }

    /// Send the 4-byte length and the JSON, then close.
    func finish(_ reply: [String: Any]) {
        guard !closed, !finished else { return }
        finished = true
        stopTimer()
        let body = (try? JSONSerialization.data(withJSONObject: reply, options: [.withoutEscapingSlashes]))
            ?? Data(#"{"ok":false,"error":"Something went wrong on your Mac. Try again."}"#.utf8)
        var length = UInt32(body.count).bigEndian
        var frame = Data(bytes: &length, count: 4)
        frame.append(body)
        // The final message: our side of the connection closes after it.
        nw.send(content: frame, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { [weak self] _ in
            self?.drain()
        })
    }

    /// An early answer (busy, a bad header) can leave part of the request
    /// unread, and closing on unread data resets the connection, which can
    /// throw away the answer before the phone reads it. So read and drop
    /// whatever is left until the phone hangs up, for a few seconds at most.
    private func drain() {
        guard !closed else { return }
        let deadline = DispatchWorkItem { [weak self] in self?.close() }
        timer = deadline
        queue.asyncAfter(deadline: .now() + 5, execute: deadline)
        func next() {
            nw.receive(minimumIncompleteLength: 1, maximumLength: 1 << 20) { [weak self] _, _, isComplete, error in
                guard let self, !self.closed else { return }
                if isComplete || error != nil { return self.close() }
                next()
            }
        }
        next()
    }

    func close() {
        guard !closed else { return }
        closed = true
        stopTimer()
        // A graceful close: what was sent still arrives.
        nw.cancel()
        onClose?()
        onClose = nil
    }

    private func touch() {
        timer?.cancel()
        let item = DispatchWorkItem { [weak self] in
            Log.debug("Phone link: closing a connection that went quiet")
            self?.close()
        }
        timer = item
        queue.asyncAfter(deadline: .now() + idleTimeout, execute: item)
    }
}
