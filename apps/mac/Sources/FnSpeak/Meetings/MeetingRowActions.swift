// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

/// What a meeting on the calendar offers, in the pill's agenda and the
/// Meetings page's "Coming up": joining its call, transcribing it (joining
/// the call too, when it has one), and what clicking the row itself does.
struct MeetingRowActions: Equatable {
    enum Click: Equatable {
        /// Open the call link and start transcribing.
        case joinAndTranscribe
        /// Start transcribing; there's no call to open.
        case transcribe
        /// Open the call link only.
        case join
        /// Open the Meetings page.
        case showUpcoming
    }

    /// It has a call link to open.
    let join: Bool
    /// It's today's, so there's a transcribe button.
    let transcribe: Bool
    /// The transcribe button works: no other meeting is being recorded or
    /// wrapped up.
    let canTranscribe: Bool
    let click: Click
    /// The user is in its call already, so transcribing doesn't open it.
    let inCall: Bool

    init(hasLink: Bool, today: Bool, recording: Bool, inCall: Bool = false) {
        self.inCall = inCall
        join = hasLink
        transcribe = today
        canTranscribe = today && !recording
        if canTranscribe {
            click = hasLink && !inCall ? .joinAndTranscribe : .transcribe
        } else if today && hasLink {
            click = .join
        } else {
            // A call days off isn't one to open from a stray click.
            click = .showUpcoming
        }
    }

    /// The transcribe button's name.
    var transcribeLabel: String { join && !inCall ? "Join + transcribe" : "Transcribe" }
}
