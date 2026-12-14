// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
import AVFoundation
import Foundation

/// Developer build only: a WAV file in place of the microphone, so dictation
/// and meetings can be checked without a person talking.
///
///   FNSPEAK_TEST_AUDIO=clip.wav   16-bit PCM, 16 kHz mono (`say` then
///                                 `afconvert -f WAVE -d LEI16@16000 -c 1`)
///
/// Only on a stand-in run (FNSPEAK_DATA_DIR): a real run always hears the
/// real microphone. The clip plays in real time, 100 ms at a time, then
/// silence until the recording stops, the way a quiet room would sound.
/// Nothing of this is compiled into the customer or tester builds
/// (scripts/check-build-flavor.sh looks for its variable's name).
enum TestAudioInput {
    static let variable = "FNSPEAK_TEST_AUDIO"
    static let chunk = 1_600
    static let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!

    /// The clip to play, or nil when the hook is off or this isn't a stand-in run.
    static func clip(environment: [String: String] = ProcessInfo.processInfo.environment,
                     mode: TestData.Mode = TestData.current) -> URL? {
        guard case .standIn = mode, let path = environment[variable], !path.isEmpty else { return nil }
        return URL(fileURLWithPath: path)
    }

    static var isActive: Bool { clip() != nil }

    /// The samples of a 16-bit PCM WAV, as the engine wants them.
    static func samples(_ url: URL) -> [Float]? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return samples(data)
    }

    static func samples(_ data: Data) -> [Float]? {
        guard data.count > 44 else { return nil }
        let bytes = [UInt8](data)
        var offset = 12
        while offset + 8 <= bytes.count {
            let id = String(bytes: bytes[offset..<offset + 4], encoding: .ascii)
            let size = Int(bytes[offset + 4]) | Int(bytes[offset + 5]) << 8 | Int(bytes[offset + 6]) << 16 | Int(bytes[offset + 7]) << 24
            if id == "data" {
                let end = min(offset + 8 + size, bytes.count)
                return stride(from: offset + 8, to: end - 1, by: 2).map { i in
                    Float(Int16(bitPattern: UInt16(bytes[i]) | UInt16(bytes[i + 1]) << 8)) / 32768
                }
            }
            offset += 8 + size + (size & 1)
        }
        return nil
    }

    /// Plays the clip to `deliver` on `queue`, then silence, until the
    /// returned player is stopped. Nil when there is no clip to play.
    static func play(on queue: DispatchQueue, deliver: @escaping (AVAudioPCMBuffer, TimeInterval) -> Void) -> Player? {
        guard let url = clip(), let samples = samples(url) else {
            if let url = clip() { Log.error("Test audio: couldn't read \(url.lastPathComponent)") }
            return nil
        }
        Log.info("Test audio: playing \(url.lastPathComponent), \(samples.count * 1000 / 16_000) ms, in place of the microphone")
        return Player(samples: samples, queue: queue, deliver: deliver)
    }

    final class Player {
        private let timer: DispatchSourceTimer
        private var position = 0

        fileprivate init(samples: [Float], queue: DispatchQueue, deliver: @escaping (AVAudioPCMBuffer, TimeInterval) -> Void) {
            timer = DispatchSource.makeTimerSource(queue: queue)
            timer.schedule(deadline: .now() + 0.1, repeating: 0.1)
            timer.setEventHandler { [weak self] in
                guard let self, let buffer = AVAudioPCMBuffer(pcmFormat: TestAudioInput.format, frameCapacity: AVAudioFrameCount(TestAudioInput.chunk)),
                      let out = buffer.floatChannelData?[0] else { return }
                buffer.frameLength = AVAudioFrameCount(TestAudioInput.chunk)
                for i in 0..<TestAudioInput.chunk {
                    let at = self.position + i
                    out[i] = at < samples.count ? samples[at] : 0
                }
                self.position += TestAudioInput.chunk
                deliver(buffer, AVAudioTime.seconds(forHostTime: mach_absolute_time()))
            }
            timer.resume()
        }

        func stop() { timer.cancel() }
    }
}
#endif
