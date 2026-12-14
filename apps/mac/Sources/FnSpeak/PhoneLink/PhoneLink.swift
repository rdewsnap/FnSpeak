// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation
import Security
import SystemConfiguration

/// Lets the FnSpeak iPhone keyboard dictate through this Mac: the phone
/// records, sends the audio here, and gets back text from the same pipeline
/// a dictation on the Mac goes through. Off until the user turns it on.
///
/// Protocol v1. TCP with TLS 1.2 and a pre-shared key (the 32-byte pairing
/// key, identity `fnspeak-link`, TLS_PSK_WITH_AES_128_GCM_SHA256), on port
/// 47823 or a free one if that's taken, advertised over Bonjour as
/// `_fnspeak-link._tcp`. One request per connection: a 4-byte big-endian
/// length, a JSON header, then `audio_bytes` of mono 16-bit little-endian
/// PCM. The answer is a 4-byte length and JSON, then the connection closes.
///
///     {"v":1,"type":"ping"}  ->  {"ok":true,"name":"…","version":"…"}
///     {"v":1,"type":"dictate","audio_bytes":N,"sample_rate":16000,
///      "encoding":"pcm_s16le","text_before":"…","app_name":"iPhone"}
///                            ->  {"ok":true,"text":"…","raw":"…"}
///     anything that fails    ->  {"ok":false,"error":"…"}
///
/// The pairing code is `fnspeak://pair?name=…&host=….local&port=…&key=…`,
/// the key in unpadded base64url. Nothing a phone sends is logged.
final class PhoneLink: ObservableObject {
    static let shared = PhoneLink()

    /// What phone dictations are filed under in History.
    static let appId = "com.fnspeak.iphone"

    enum State: Equatable {
        case off
        case starting
        case listening(port: UInt16)
        case failed(String)
    }

    @Published private(set) var state: State = .off

    /// Saved; the listener follows it.
    @Published var enabled: Bool {
        didSet {
            guard enabled != oldValue else { return }
            UserDefaults.standard.set(enabled, forKey: Self.enabledKey)
            if enabled { start() } else { stop() }
        }
    }

    private static let enabledKey = "phoneLinkEnabled"
    private weak var engine: EngineController?
    private var isMacDictating: () -> Bool = { false }
    private var listener: PhoneLinkListener?
    private var key: Data?

    private init() {
        enabled = UserDefaults.standard.bool(forKey: Self.enabledKey)
    }

    /// Called once the engine is loading. Starts listening if it's switched on.
    func begin(engine: EngineController, isMacDictating: @escaping () -> Bool) {
        self.engine = engine
        self.isMacDictating = isMacDictating
        if enabled { start() }
    }

    /// Stop listening without changing the setting, as the app quits.
    func shutdown() {
        listener?.stop()
        listener = nil
    }

    /// A new key: every phone paired so far has to scan the new code.
    func resetPairing() {
        Keychain.delete(account: Self.keychainAccount)
        key = nil
        Log.info("Phone link pairing reset")
        if enabled {
            start()
        } else {
            objectWillChange.send()
        }
    }

    // MARK: - Pairing

    /// What the phone scans. Only while listening, since it carries the port.
    var pairingString: String? {
        guard case .listening(let port) = state, let key = key ?? loadKey(create: false) else { return nil }
        let host = Self.localHostName
        return "fnspeak://pair?name=\(Self.encoded(Self.computerName))&host=\(Self.encoded(host))&port=\(port)&key=\(Self.base64URL(key))"
    }

    var port: UInt16? {
        if case .listening(let port) = state { return port }
        return nil
    }

    /// The name people know this Mac by, as in System Settings → Sharing.
    static var computerName: String {
        (SCDynamicStoreCopyComputerName(nil, nil) as String?) ?? Host.current().localizedName ?? "Mac"
    }

    /// `name.local`, which any device on the same network can resolve.
    static var localHostName: String {
        if let name = SCDynamicStoreCopyLocalHostName(nil) as String?, !name.isEmpty { return name + ".local" }
        return ProcessInfo.processInfo.hostName
    }

    /// A test run with its own data folder gets its own key, so it never
    /// touches the real one.
    private static var keychainAccount: String {
        let testRun = !(ProcessInfo.processInfo.environment["FNSPEAK_DATA_DIR"] ?? "").isEmpty
        return testRun ? "phone-link-key-dev" : "phone-link-key"
    }

    /// The 32-byte key, kept in the Keychain as base64url like the code shows it.
    private func loadKey(create: Bool) -> Data? {
        if let key { return key }
        if let stored = Keychain.read(account: Self.keychainAccount), let data = Self.data(base64URL: stored), data.count == 32 {
            key = data
            return data
        }
        guard create else { return nil }
        var bytes = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else { return nil }
        let data = Data(bytes)
        Keychain.write(Self.base64URL(data), account: Self.keychainAccount)
        // Read it back, so a Keychain that refused it isn't mistaken for a pairing.
        guard Keychain.read(account: Self.keychainAccount) != nil else { return nil }
        key = data
        return data
    }

    // MARK: - Listening

    private func start() {
        listener?.stop()
        listener = nil
        guard let key = loadKey(create: true) else {
            state = .failed("Couldn't save the pairing key in your Keychain.")
            return
        }
        state = .starting
        let listener = PhoneLinkListener(
            key: key, name: Self.computerName,
            onEvent: { [weak self] from, event in
                guard let self, self.listener === from else { return }
                switch event {
                case .listening(let port): self.state = .listening(port: port)
                case .failed(let message): self.state = .failed(message)
                }
            },
            handle: { [weak self] request, reply in
                guard let self else { return reply(PhoneLinkListener.failure("FnSpeak on your Mac is shutting down.")) }
                self.handle(request, reply: reply)
            }
        )
        self.listener = listener
        listener.start()
    }

    private func stop() {
        listener?.stop()
        listener = nil
        state = .off
    }

    // MARK: - Requests

    private func handle(_ request: PhoneLinkListener.Request, reply: @escaping ([String: Any]) -> Void) {
        switch request {
        case .ping:
            reply(["ok": true, "name": Self.computerName, "version": AppInfo.version])
        case .dictate(let audio, let textBefore, let appName):
            dictate(audio, textBefore: textBefore, appName: appName, reply: reply)
        }
    }

    private func dictate(_ audio: [Float], textBefore: String, appName: String, reply: @escaping ([String: Any]) -> Void) {
        let fail = PhoneLinkListener.failure
        guard let engine else { return reply(fail("FnSpeak on your Mac is still starting. Try again in a minute.")) }
        switch engine.status {
        case .loading:
            return reply(fail("FnSpeak on your Mac is still loading the speech model. Try again in a minute."))
        case .failed(let message):
            return reply(fail("FnSpeak on your Mac can't dictate right now: \(message)"))
        case .ready:
            break
        }
        // No speech model on the Mac and no FnSpeak Cloud: say so before
        // the core is asked.
        if engine.blockedReason != nil {
            return reply(fail("FnSpeak on your Mac needs its models. Download them in FnSpeak on your Mac, then try again."))
        }
        // The Mac's own dictation is transcribed while it's spoken, on the
        // same queue; a phone clip in the middle would hold up text someone
        // at the Mac is waiting for. The phone still has its audio.
        guard !isMacDictating() else {
            return reply(fail("Your Mac is taking a dictation right now. Try again in a moment."))
        }
        // Under ~0.3 s there's nothing to transcribe, as on the Mac.
        guard audio.count > 4_800 else { return reply(["ok": true, "text": "", "raw": ""]) }
        let context = Context(appId: Self.appId, appName: appName, windowTitle: "", url: nil, textBefore: textBefore, style: nil)
        let received = Date()
        // "Send it" can't press Return on the phone, so it stays as words.
        engine.dictate(audio, context: context, sendCommand: false) { result in
            switch result {
            case .success(let dictation):
                Log.info("Phone dictation ok: \(audio.count / 16) ms of audio, cleanup \(dictation.cleanupMs) ms (\(dictation.cleanerLabel)), \(Int(Date().timeIntervalSince(received) * 1000)) ms to text")
                reply(["ok": true, "text": dictation.insert, "raw": dictation.raw])
            case .failure(let error):
                Log.error("Phone dictation failed: \(error.localizedDescription)")
                reply(fail("Your Mac couldn't transcribe that. Try again."))
            }
        }
    }

    // MARK: - Encoding

    private static func encoded(_ text: String) -> String {
        let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return text.addingPercentEncoding(withAllowedCharacters: unreserved) ?? text
    }

    static func base64URL(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    static func data(base64URL text: String) -> Data? {
        var base64 = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        base64 += String(repeating: "=", count: (4 - base64.count % 4) % 4)
        return Data(base64Encoded: base64)
    }
}
