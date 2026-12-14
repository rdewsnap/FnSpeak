// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_CAPTURE
import Foundation

/// One captured dictation: a line of a day's `index.jsonl`. The format is
/// described in docs/build-flavors.md.
/// Keys are written in snake_case.
struct CaptureRecord: Codable, Equatable {
    var schema = 1
    var id: String
    var createdAt: Date
    /// The FLAC file next to the index, if the audio was kept.
    var audio: String?
    var audioMs: Int
    var app: App
    /// The writing style the dictation was cleaned for.
    var style: String?
    /// `picked` when chosen in settings for this app, `auto` when left to the core.
    var styleSource: String
    var cleanupMode: String
    var runsOn: String
    var build: Build
    var field: Field
    var text: Text
    var cleanup: Cleanup
    var timings: Timings
    /// `pasted`, `paste_offering_copy` (pasted, with Copy offered on the
    /// pill in case it went nowhere), `card` (nowhere to paste: the copy
    /// card), `notes` (the notes bar), `not_typed` (nothing to type) or `failed`.
    var delivery: String
    /// Characters deleted before typing: 1 when the dictation carried on the
    /// last one, its full stop becoming a comma.
    var deleteBefore = 0
    /// The dictation carried on the one before it in the same field.
    var carriedOn = false
    /// How many on-screen names the app passed for this dictation; never the names.
    var screenNames = 0
    var error: String?
    var edit: Edit?
    /// `unreviewed`, `good` or `bad`. Unreviewed is not evidence it was right.
    var flag = "unreviewed"
    var note: String?

    struct App: Codable, Equatable {
        var bundleId: String
        var families: [String] = []
    }

    struct Build: Codable, Equatable {
        var version: String
        var build: String
        var commit: String
        var flavor: String
    }

    /// How the field looked around the caret when the dictation started.
    /// Classes only, never the text.
    struct Field: Codable, Equatable {
        /// `empty`, `ends_sentence`, `mid_sentence` or `unknown`.
        var before: String
        var endsWithSpace: Bool?
        var textAfter: Bool?
        /// `field`, `nothing` or `unknown`, as `TextInserter.target()` saw it.
        var target: String
    }

    struct Piece: Codable, Equatable {
        var kind: String
        var samples: Int
        var text: String?
        var error: String?
    }

    struct ModelTurn: Codable, Equatable {
        var cleaner: String
        var input: String
        var answer: String?
        var error: String?
        var ms: Int
    }

    struct Text: Codable, Equatable {
        var raw: String
        var pieces: [Piece] = []
        var filtered: String?
        var modelInput: String?
        /// The cleanup model's last answer, before the guardrail.
        var modelAnswer: String?
        var modelTurns: [ModelTurn] = []
        var final: String
        /// What the core said to insert.
        var inserted: String
        /// What was actually typed: `inserted`, or without its opening comma
        /// when the cursor had moved and the last dictation was left alone.
        var typed: String?
    }

    struct Cleanup: Codable, Equatable {
        /// `used`, `skipped`, `rejected`, `timeout`, `failed`, `no_model` or `not_used`.
        var outcome: String
        var reason: String?
        var cleaner: String?
        var cloudFallback: String?
        var partsReused: Int
        var expandedSnippets: Int
        var skipped: Bool
    }

    struct Timings: Codable, Equatable {
        var sttMs: Int
        var sttLiveMs: Int
        var cleanupMs: Int
        var totalMs: Int
        var releaseToTextMs: Int
    }

    struct Edit: Codable, Equatable {
        /// `edited`, `continued` (more was typed after it), `replaced`
        /// (something else is there now), `gone` (left the field as typed:
        /// sent or deleted, no fix seen) or `no_fix` (no fix seen by the end
        /// of the watch).
        var state: String
        /// The region of the field that changed, as inserted and, for an
        /// edit, as it is now (empty otherwise: that's the user's own writing).
        var before: String
        var after: String
        /// What the dictated text became.
        var corrected: String
        /// The edit reached into text around the dictation.
        var spill: Bool
        /// From typing it to first seeing the fix.
        var secondsAfter: Double?
        var seenAt: Date
    }
}

extension CaptureRecord {
    static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        e.dateEncodingStrategy = .iso8601
        e.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return e
    }()

    static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        d.dateDecodingStrategy = .iso8601
        return d
    }()

    /// One line of JSON, no newline.
    func line() throws -> Data {
        try Self.encoder.encode(self)
    }
}
#endif
