// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

// Talks to FnSpeak's iPhone link the way the iPhone app does, so the Mac
// side can be checked without a phone.
//
//   swift scripts/dev/phone-link-ping.swift '<pairing string>'
//   swift scripts/dev/phone-link-ping.swift '<pairing string>' --host 127.0.0.1
//   swift scripts/dev/phone-link-ping.swift '<pairing string>' --dictate clip.wav [--text-before 'Hi Sam, ']
//
// The pairing string is the one under Settings → iPhone. --host overrides
// the .local name in it (for a VPN address, or loopback). --dictate sends a
// 16 kHz mono 16-bit WAV (or raw s16le) instead of a ping.
import Foundation
import Network
import Security

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

let usage = "usage: swift scripts/dev/phone-link-ping.swift '<pairing string>' [--host HOST] [--dictate FILE] [--text-before TEXT]"
var arguments = Array(CommandLine.arguments.dropFirst())
var pairing: String?
var hostOverride: String?
var audioPath: String?
var textBefore = ""
while !arguments.isEmpty {
    let argument = arguments.removeFirst()
    switch argument {
    case "--host":
        guard !arguments.isEmpty else { fail(usage) }
        hostOverride = arguments.removeFirst()
    case "--dictate":
        guard !arguments.isEmpty else { fail(usage) }
        audioPath = arguments.removeFirst()
    case "--text-before":
        guard !arguments.isEmpty else { fail(usage) }
        textBefore = arguments.removeFirst()
    case "-h", "--help": print(usage); exit(0)
    default: pairing = argument
    }
}

guard let pairing, let components = URLComponents(string: pairing),
      components.scheme == "fnspeak", components.host == "pair" else { fail(usage) }
var fields: [String: String] = [:]
for item in components.queryItems ?? [] { fields[item.name] = item.value }

func decodeBase64URL(_ text: String) -> Data? {
    var base64 = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
    base64 += String(repeating: "=", count: (4 - base64.count % 4) % 4)
    return Data(base64Encoded: base64)
}

guard let host = hostOverride ?? fields["host"], let portText = fields["port"], let portNumber = UInt16(portText),
      let port = NWEndpoint.Port(rawValue: portNumber),
      let keyText = fields["key"], let key = decodeBase64URL(keyText), key.count == 32 else {
    fail("The pairing string is missing its host, port or key.")
}
print("Mac: \(fields["name"] ?? "?"), connecting to \(host):\(portNumber)")

// The request: header, then audio for a dictation.
var header: [String: Any] = ["v": 1, "type": "ping"]
var audio = Data()
if let audioPath {
    guard var data = FileManager.default.contents(atPath: audioPath) else { fail("Can't read \(audioPath)") }
    if data.prefix(4) == Data("RIFF".utf8), let range = data.range(of: Data("data".utf8)) {
        // Skip the WAV header: the samples start after "data" and its length.
        data = data.subdata(in: (range.upperBound + 4)..<data.count)
    }
    audio = data.count % 2 == 0 ? data : data.dropLast()
    header = ["v": 1, "type": "dictate", "audio_bytes": audio.count, "sample_rate": 16_000,
              "encoding": "pcm_s16le", "text_before": textBefore, "app_name": "iPhone"]
}
let headerData = try! JSONSerialization.data(withJSONObject: header)
var request = Data()
var headerLength = UInt32(headerData.count).bigEndian
request.append(Data(bytes: &headerLength, count: 4))
request.append(headerData)
request.append(audio)

// TLS 1.2 with the pairing key as the pre-shared key, as the iPhone app does it.
let tls = NWProtocolTLS.Options()
let options = tls.securityProtocolOptions
let psk = key.withUnsafeBytes { DispatchData(bytes: $0) }
let identity = Data("fnspeak-link".utf8).withUnsafeBytes { DispatchData(bytes: $0) }
sec_protocol_options_add_pre_shared_key(options, psk as __DispatchData, identity as __DispatchData)
sec_protocol_options_append_tls_ciphersuite(options, tls_ciphersuite_t(rawValue: UInt16(TLS_PSK_WITH_AES_128_GCM_SHA256))!)
sec_protocol_options_set_min_tls_protocol_version(options, .TLSv12)
sec_protocol_options_set_max_tls_protocol_version(options, .TLSv12)

let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: NWParameters(tls: tls))
let started = Date()

func receive(_ count: Int, into buffer: Data = Data(), _ done: @escaping (Data) -> Void) {
    connection.receive(minimumIncompleteLength: 1, maximumLength: count - buffer.count) { content, _, isComplete, error in
        var buffer = buffer
        if let content { buffer.append(content) }
        if buffer.count >= count { return done(buffer) }
        if let error { fail("Receive failed: \(error)") }
        if isComplete { fail("The Mac closed the connection after \(buffer.count) of \(count) bytes.") }
        receive(count, into: buffer, done)
    }
}

connection.stateUpdateHandler = { state in
    switch state {
    case .ready:
        connection.send(content: request, completion: .contentProcessed { error in
            if let error { fail("Send failed: \(error)") }
        })
        receive(4) { lengthBytes in
            let length = lengthBytes.reduce(0) { $0 << 8 | Int($1) }
            receive(length) { body in
                print(String(decoding: body, as: UTF8.self))
                print("(\(Int(Date().timeIntervalSince(started) * 1000)) ms)")
                connection.cancel()
                exit(0)
            }
        }
    case .waiting(let error), .failed(let error):
        if case .tls = error { fail("The Mac turned the key down (\(error)). Was the pairing reset?") }
        fail("Can't reach the Mac: \(error)")
    default:
        break
    }
}
connection.start(queue: .main)
DispatchQueue.main.asyncAfter(deadline: .now() + 60) { fail("Timed out") }
dispatchMain()
