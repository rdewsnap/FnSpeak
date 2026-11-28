// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Speech-to-text engines behind one interface.
//!
//! Whisper accepts a starting prompt, which is how vocabulary reaches the
//! transcriber. Parakeet is faster and rarely invents text but has no prompt;
//! its vocabulary fixes happen afterwards. The benchmark decides the default.

#[cfg(feature = "parakeet")]
mod parakeet;
#[cfg(feature = "whisper")]
mod whisper;

#[cfg(feature = "parakeet")]
pub use parakeet::{ParakeetConfig, ParakeetEngine};
#[cfg(feature = "whisper")]
pub use whisper::{WhisperConfig, WhisperEngine};

/// All engines take 16 kHz mono f32 samples.
pub const SAMPLE_RATE: u32 = 16_000;

#[derive(Debug, thiserror::Error)]
pub enum SttError {
    #[error("failed to load speech model: {0}")]
    Load(String),
    #[error("transcription failed: {0}")]
    Transcribe(String),
}

#[derive(Clone, Debug, Default)]
pub struct SttHints {
    /// Vocabulary most likely to come up, best first.
    pub vocabulary: Vec<String>,
}

/// A word the speech engine heard, and how many seconds into the clip it
/// starts.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedWord {
    pub word: String,
    pub start: f32,
}

/// Whether `words` are exactly the words of `text`, in order. Engines that
/// time words only hand them back when this holds.
pub fn words_match(text: &str, words: &[TimedWord]) -> bool {
    text.split_whitespace().eq(words.iter().map(|w| w.word.as_str()))
}

pub trait SttEngine: Send {
    fn name(&self) -> &'static str;
    fn transcribe(&mut self, audio: &[f32], hints: &SttHints) -> Result<String, SttError>;

    /// Transcribe, and say when each word starts if the engine can tell.
    /// The words are either exactly the text's words in order, or empty.
    fn transcribe_timed(&mut self, audio: &[f32], hints: &SttHints) -> Result<(String, Vec<TimedWord>), SttError> {
        Ok((self.transcribe(audio, hints)?, Vec::new()))
    }

    /// Transcribe a clip that continues `preceding`, the text already
    /// transcribed from the audio just before it. Engines with a prompt use it
    /// to keep chunks of one dictation coherent; the rest ignore it.
    fn transcribe_continuing(&mut self, audio: &[f32], hints: &SttHints, preceding: &str) -> Result<String, SttError> {
        let _ = preceding;
        self.transcribe(audio, hints)
    }
}

/// A 20 ms frame at or above this RMS level always counts as sound.
const SOUND_RMS: f32 = 0.003;
/// A frame can count as sound below that, down to here, when it stands this
/// many times above the room the clip was recorded in. That is what lets a
/// whisper through in a quiet room and keeps a fan out in a noisy one.
const SOUND_RMS_FLOOR: f32 = 0.0006;
const SOUND_OVER_ROOM: f32 = 4.0;
const FRAME_SAMPLES: usize = SAMPLE_RATE as usize / 50;
/// A clip needs this many frames of sound (160 ms, not necessarily in a
/// row) to be worth transcribing.
const SOUND_FRAMES: usize = 8;

/// Whether a clip holds nothing worth transcribing. Whisper in particular
/// "hears" things in silence ("Thank you."), so silent clips never reach it.
///
/// Judged frame by frame, not by the level of the whole clip: a quiet voice
/// with pauses between phrases averages out close to room noise, and was
/// being thrown away as silence. The room's own level is taken from the
/// clip's quietest frames, so steady noise never counts however long it
/// lasts, and speech only has to rise above it.
pub fn is_silent(audio: &[f32]) -> bool {
    sound_check(audio).silent()
}

/// How a clip measured against the silence check. Only levels, never what
/// was said, so it can go in the log.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoundCheck {
    /// 20 ms frames in the clip.
    pub frames: usize,
    /// Frames at or above `threshold`.
    pub sound_frames: usize,
    /// The room's level, from the clip's quietest frames (RMS).
    pub room: f32,
    /// The level a frame needed to count as sound (RMS).
    pub threshold: f32,
    /// The loudest frame (RMS).
    pub loudest: f32,
}

impl SoundCheck {
    pub fn silent(&self) -> bool {
        self.frames < SOUND_FRAMES || self.sound_frames < SOUND_FRAMES
    }
}

impl std::fmt::Display for SoundCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/{} frames over {:.4} (room {:.4}, loudest {:.4}), {}",
            self.sound_frames,
            self.frames,
            self.threshold,
            self.room,
            self.loudest,
            if self.silent() { "silent" } else { "sound" }
        )
    }
}

/// Measure a clip the way [`is_silent`] judges it.
pub fn sound_check(audio: &[f32]) -> SoundCheck {
    let mut levels: Vec<f32> =
        audio.chunks(FRAME_SAMPLES).map(|frame| (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()).collect();
    let frames = levels.len();
    let loudest = levels.iter().copied().fold(0.0, f32::max);
    if frames < SOUND_FRAMES {
        return SoundCheck { frames, loudest, ..Default::default() };
    }
    let mut sorted = levels.clone();
    sorted.retain(|l| *l > 0.0);
    sorted.sort_by(f32::total_cmp);
    // The 5th percentile: low enough to be room noise even when the speaker
    // barely paused, and not thrown by a few frames of digital silence.
    let room = sorted.get(sorted.len() / 20).copied().unwrap_or(0.0);
    let threshold = (room * SOUND_OVER_ROOM).clamp(SOUND_RMS_FLOOR, SOUND_RMS);
    levels.retain(|l| *l >= threshold);
    SoundCheck { frames, sound_frames: levels.len(), room, threshold, loudest }
}

/// A clip whose loud frames stay under this RMS level counts as quiet.
/// Parakeet was still reliable at this level and above.
const QUIET_RMS: f32 = 0.03;
/// Where `raise_quiet` brings a quiet clip's loud frames to: the level of a
/// voice close to the microphone.
const RAISED_RMS: f32 = 0.08;
/// The most a clip is turned up. Enough for a whisper, and room noise stays
/// well under speech level.
const RAISE_LIMIT: f32 = 100.0;

/// A clip recorded quietly, turned up to a normal speaking level. Louder clips
/// come back as they are.
///
/// For engines that go blank on quiet audio. Parakeet does: a voice from
/// across the room, or a clip played through speakers, reaches the microphone
/// at a tenth of the usual level or less, and for about a quarter of such
/// clips it returned no text at all, with no error.
///
/// The level is taken from the clip's loudest frames, skipping a few so one
/// click or the start sound doesn't pass for the voice.
#[cfg_attr(not(feature = "parakeet"), allow(dead_code))]
pub(crate) fn raise_quiet(audio: &[f32]) -> std::borrow::Cow<'_, [f32]> {
    let mut levels: Vec<f32> =
        audio.chunks(FRAME_SAMPLES).map(|frame| (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()).collect();
    levels.sort_by(|a, b| b.total_cmp(a));
    let loud = levels.get(SOUND_FRAMES - 1).copied().unwrap_or(0.0);
    if loud <= 0.0 || loud >= QUIET_RMS {
        return audio.into();
    }
    let gain = (RAISED_RMS / loud).min(RAISE_LIMIT);
    audio.iter().map(|s| (s * gain).clamp(-1.0, 1.0)).collect::<Vec<f32>>().into()
}

/// Phrases speech models are known to invent from noise, mostly picked up
/// from video subtitles in their training data.
const PHANTOM_PHRASES: &[&str] = &[
    "thank you",
    "thank you.",
    "thanks for watching!",
    "thanks for watching.",
    "thank you for watching.",
    "you",
    "bye.",
    "[blank_audio]",
    "[music]",
    "(music)",
];

/// Clean up engine output: trim, and drop it entirely if it's a known
/// phantom phrase from a short clip.
pub fn sanitize(text: &str, audio_seconds: f32) -> String {
    let text = text.trim();
    if audio_seconds < 3.0 && PHANTOM_PHRASES.contains(&text.to_lowercase().as_str()) {
        return String::new();
    }
    strip_sound_notes(text)
}

/// Sounds the recognizer describes when it hears something that isn't
/// speech, as film subtitles do: "*sad music*", "[BLANK_AUDIO]", "(laughs)".
/// Nobody dictates these. Starred and square-bracketed notes always go; a
/// round-bracketed one only when it names a sound, since people do speak in
/// brackets.
fn strip_sound_notes(text: &str) -> String {
    const SOUNDS: &[&str] = &[
        "music",
        "laugh",
        "applause",
        "sigh",
        "cough",
        "silence",
        "inaudible",
        "noise",
        "beep",
        "click",
        "typing",
        "breath",
        "clears throat",
        "static",
        "blank",
        "crosstalk",
        "sniff",
        "gasp",
        "chuckl",
    ];
    if !text.contains(['*', '[', '(']) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['*', '[', '(']) {
        let open = rest[at..].chars().next().unwrap_or('*');
        let close = match open {
            '[' => ']',
            '(' => ')',
            _ => '*',
        };
        let inner_from = at + open.len_utf8();
        let note = rest[inner_from..].find(close).map(|n| &rest[inner_from..inner_from + n]);
        let is_note = note.is_some_and(|n| {
            let words = n.split_whitespace().count();
            let plain = n.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '_' || c == '\'');
            let lower = n.to_lowercase();
            (1..=6).contains(&words) && plain && (open != '(' || SOUNDS.iter().any(|s| lower.contains(s)))
        });
        match note {
            Some(n) if is_note => {
                out.push_str(&rest[..at]);
                rest = &rest[inner_from + n.len() + close.len_utf8()..];
            }
            _ => {
                out.push_str(&rest[..inner_from]);
                rest = &rest[inner_from..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fixed output, for tests and for scoring transcripts produced elsewhere.
pub struct FixedTranscript(pub String);

impl SttEngine for FixedTranscript {
    fn name(&self) -> &'static str {
        "fixed"
    }

    fn transcribe(&mut self, _audio: &[f32], _hints: &SttHints) -> Result<String, SttError> {
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_detection() {
        assert!(is_silent(&[]));
        assert!(is_silent(&vec![0.001; 16_000]));
        let tone: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.2).collect();
        assert!(!is_silent(&tone));
    }

    #[test]
    fn sound_check_reports_what_the_silence_check_saw() {
        let quiet = sound_check(&vec![0.001; 16_000]);
        assert!(quiet.silent());
        assert_eq!((quiet.frames, quiet.sound_frames), (50, 0));
        assert_eq!(quiet.to_string(), "0/50 frames over 0.0030 (room 0.0010, loudest 0.0010), silent");
        let tone: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let loud = sound_check(&tone);
        assert!(!loud.silent() && loud.sound_frames == 50 && loud.loudest > 0.2);
        assert!(sound_check(&[]).silent());
    }

    #[test]
    fn quiet_speech_with_pauses_is_not_silence() {
        // Ten seconds of a quiet room with a second and a half of soft speech in
        // it: the whole clip averages 0.003, under the old whole-clip limit.
        let mut clip = vec![0.0002f32; 160_000];
        for (i, s) in clip[40_000..64_000].iter_mut().enumerate() {
            *s = (i as f32 * 0.2).sin() * 0.011;
        }
        assert!(!is_silent(&clip));
        // A whisper in a quiet room: far below the fixed level, well above the room.
        let mut whisper = vec![0.0002f32; 160_000];
        for (i, s) in whisper[40_000..64_000].iter_mut().enumerate() {
            *s = (i as f32 * 0.2).sin() * 0.0017;
        }
        assert!(!is_silent(&whisper));
        // The same level as steady room noise (a fan) is not speech.
        let fan: Vec<f32> = (0..160_000).map(|i| (i as f32 * 0.37).sin() * (0.0015 + 0.0004 * (i as f32 * 0.0011).sin())).collect();
        assert!(is_silent(&fan));
        // A click or a cough on its own is still silence.
        let mut click = vec![0.0002f32; 160_000];
        click[40_000..41_000].fill(0.3);
        assert!(is_silent(&click));
    }

    #[test]
    fn quiet_clips_are_turned_up_and_normal_ones_left_alone() {
        let voice = |level: f32| -> Vec<f32> { (0..32_000).map(|i| (i as f32 * 0.2).sin() * level).collect() };
        let loudest = |a: &[f32]| a.iter().fold(0.0f32, |m, s| m.max(s.abs()));

        // A normal voice is handed back untouched.
        let normal = voice(0.2);
        assert!(matches!(raise_quiet(&normal), std::borrow::Cow::Borrowed(_)));

        // Speech heard from across the room comes up to a normal level.
        let raised = raise_quiet(&voice(0.01)).into_owned();
        assert!((loudest(&raised) - RAISED_RMS * 2f32.sqrt()).abs() < 0.01);

        // One click louder than the voice doesn't hold the voice down, and
        // never goes past full scale.
        let mut clicked = voice(0.01);
        clicked[100..400].fill(0.5);
        let raised = raise_quiet(&clicked).into_owned();
        assert!(loudest(&raised[16_000..]) > 0.1);
        assert!(loudest(&raised) <= 1.0);

        // Room noise is only turned up so far, and silence not at all.
        let raised = raise_quiet(&voice(0.0001)).into_owned();
        assert!(loudest(&raised) <= 0.0001 * RAISE_LIMIT + 1e-6);
        assert!(matches!(raise_quiet(&vec![0.0; 16_000]), std::borrow::Cow::Borrowed(_)));
        assert!(matches!(raise_quiet(&[]), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn drops_phantoms_only_on_short_clips() {
        assert_eq!(sanitize(" Thank you. ", 1.0), "");
        assert_eq!(sanitize("Thank you.", 6.0), "Thank you.");
        assert_eq!(sanitize(" ship it ", 1.0), "ship it");
    }
    #[test]
    fn sound_notes_are_dropped_and_speech_is_kept() {
        assert_eq!(sanitize("*sad music* Eventually it's going to be Ed.", 9.0), "Eventually it's going to be Ed.");
        assert_eq!(
            sanitize("and automatically create *makes a lot of money* portal accounts", 9.0),
            "and automatically create portal accounts"
        );
        assert_eq!(sanitize("[BLANK_AUDIO]", 9.0), "");
        assert_eq!(sanitize("Yes. (laughs) I know. [music]", 9.0), "Yes. I know.");
        for said in ["Send it (the long one) to Sam.", "Rate it 4 * 5 * 6.", "See section [3] and item [a1].", "Two times * three."] {
            assert_eq!(sanitize(said, 9.0), said);
        }
    }
}
