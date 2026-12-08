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

/// Asked now and then during a transcription; true means its result is no
/// longer wanted and it should stop early. Called from the engine's thread.
pub type Abort = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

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

    /// How sure the engine was, on its last transcription, that the clip
    /// held no speech (0 to 1). For the log; `None` if it can't tell.
    fn last_no_speech(&self) -> Option<f32> {
        None
    }

    /// Check `abort` during the transcriptions that follow, until it's set
    /// back to `None`, and give up early (with an error) when it says so.
    /// Engines that can't stop part way ignore it.
    fn set_abort(&mut self, abort: Option<Abort>) {
        let _ = abort;
    }
}

/// A 20 ms frame at or above this RMS level always counts as sound.
const SOUND_RMS: f32 = 0.003;
/// A frame can count as sound below that, down to here, when it stands this
/// many times above the room the clip was recorded in. That is what lets a
/// whisper through in a quiet room and keeps a fan out in a noisy one.
const SOUND_RMS_FLOOR: f32 = 0.0006;
const SOUND_OVER_ROOM: f32 = 4.0;
/// In a loud room the cap above sits under four times the room, and noise
/// a little over the room (or the start sound racing the recorder) was
/// counting as sound on silent presses. A frame never counts as sound
/// unless it is at least this many times the room.
const SOUND_OVER_LOUD_ROOM: f32 = 3.0;
/// A frame this many times the room counts towards `voice_frames`: a
/// lower line than sound, for judging how many words a clip could hold.
/// A whisper barely clears the sound line but sits well above the room.
const VOICE_OVER_ROOM: f32 = 1.5;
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
    /// Frames at or above `VOICE_OVER_ROOM` times the room: speech too
    /// soft to clear `threshold` still shows here.
    pub voice_frames: usize,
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
            "{}/{} frames over {:.4}, {} voiced (room {:.4}, loudest {:.4}), {}",
            self.sound_frames,
            self.frames,
            self.threshold,
            self.voice_frames,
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
    let threshold = (room * SOUND_OVER_ROOM).clamp(SOUND_RMS_FLOOR, SOUND_RMS).max(room * SOUND_OVER_LOUD_ROOM);
    let voice_line = (room * VOICE_OVER_ROOM).max(SOUND_RMS_FLOOR);
    let voice_frames = levels.iter().filter(|l| **l >= voice_line).count();
    levels.retain(|l| *l >= threshold);
    SoundCheck { frames, sound_frames: levels.len(), voice_frames, room, threshold, loudest }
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

/// A clip with fewer sound frames than this (0.4 s) is thin: a silent press
/// with a click or the start sound in it, or a one-word reply.
const THIN_FRAMES: usize = 20;
/// Phantom phrases are dropped from any clip shorter than this.
const PHANTOM_SECONDS: f32 = 3.0;
/// Words a transcript may hold whatever the sound: "Send it." is two.
const FREE_WORDS: f32 = 2.0;
/// Words each frame of sound can carry on top: one per five frames, or ten
/// words a second. Set from the bench: the densest real clip, a quiet
/// LibriSpeech reading, needs 0.137 a frame (7.3 frames a word); normal
/// dictation needs half that. A model talking over near-silence needs far
/// more.
const WORDS_PER_FRAME: f32 = 0.2;

/// Clean up engine output for the clip it came from, measured by
/// [`sound_check`]: trim, put back swear words the model starred out, take
/// out sound notes, and drop it entirely if it's
/// a known phantom phrase from a short or thin clip, or holds more words
/// than the sound in the clip could carry.
pub fn sanitize(text: &str, sound: &SoundCheck) -> String {
    let text = text.trim();
    let seconds = sound.frames as f32 * FRAME_SAMPLES as f32 / SAMPLE_RATE as f32;
    let thin = sound.sound_frames < THIN_FRAMES;
    if (seconds < PHANTOM_SECONDS || thin) && PHANTOM_PHRASES.contains(&text.to_lowercase().as_str()) {
        return String::new();
    }
    let text = strip_sound_notes(&unstar_swears(text));
    let carried = sound.sound_frames.max(sound.voice_frames) as f32;
    // Copies of a looped passage aren't counted: the speech model writes a
    // real sentence out again and again over a pause, and the filter takes
    // the copies out later.
    let words = crate::filter::without_loops(&text).split_whitespace().count();
    if words as f32 > FREE_WORDS + carried * WORDS_PER_FRAME {
        return String::new();
    }
    text
}

/// Swear words Whisper sometimes stars out, as the subtitles it learned from
/// do.
const SWEARS: &[&str] = &[
    "fuck",
    "fucks",
    "fucked",
    "fucker",
    "fuckers",
    "fuckin",
    "fucking",
    "motherfucker",
    "motherfuckers",
    "motherfucking",
    "clusterfuck",
    "shit",
    "shits",
    "shitty",
    "shitting",
    "bullshit",
    "horseshit",
    "ass",
    "asses",
    "asshole",
    "assholes",
    "badass",
    "dumbass",
    "jackass",
    "bitch",
    "bitches",
    "bitching",
    "bastard",
    "bastards",
    "damn",
    "damned",
    "goddamn",
    "dick",
    "dicks",
    "dickhead",
    "cock",
    "crap",
    "cunt",
    "piss",
    "pissed",
    "pussy",
];

/// "What the f*ck" → "What the fuck". Only a whole word of letters and stars
/// that fits exactly one of [`SWEARS`], a letter to a star; anything else
/// with a star in it, code above all, is left as it is.
pub(crate) fn unstar_swears(text: &str) -> String {
    if !text.contains('*') {
        return text.to_string();
    }
    let in_word = |c: char| c.is_ascii_alphabetic() || c == '*';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(in_word) {
        out.push_str(&rest[..at]);
        let len = rest[at..].find(|c| !in_word(c)).unwrap_or(rest.len() - at);
        let (word, after) = rest[at..].split_at(len);
        let mut next = after.chars();
        let joined = |c: char| c.is_alphanumeric() || matches!(c, '_' | '/' | '\\' | '(' | '[');
        // A path, a file or a name in code: "src/f*", "f*.rs".
        let in_code = out.chars().next_back().is_some_and(|c| joined(c) && !matches!(c, '(' | '['))
            || out.ends_with('.') && !out.ends_with("..")
            || next.next().is_some_and(|c| joined(c) || c == '.' && next.next().is_some_and(char::is_alphanumeric));
        match Some(word).filter(|w| !in_code && w.contains('*')).and_then(swear_behind) {
            Some(swear) => out.push_str(&swear),
            None => out.push_str(word),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The one swear word `starred` can stand for, in the case it was written.
fn swear_behind(starred: &str) -> Option<String> {
    // "*args", or "as*" and the like: a star after a whole word is a pattern.
    if starred.find('*').is_none_or(|at| at == 0 || at == starred.len() - 1) {
        return None;
    }
    // "a*s", "d*c*s": single letters multiplied.
    if starred.split('*').all(|part| part.len() == 1) {
        return None;
    }
    let fits = |swear: &&&str| {
        swear.len() == starred.len() && swear.chars().zip(starred.chars()).all(|(s, c)| c == '*' || c.eq_ignore_ascii_case(&s))
    };
    let mut fitting = SWEARS.iter().filter(fits);
    let swear = fitting.next().filter(|_| fitting.next().is_none())?;
    let shown = starred.chars().filter(|c| *c != '*');
    let shouted = shown.clone().count() > 1 && shown.clone().all(|c| c.is_ascii_uppercase());
    let fill = |s: char| if shouted { s.to_ascii_uppercase() } else { s };
    Some(swear.chars().zip(starred.chars()).map(|(s, c)| if c == '*' { fill(s) } else { c }).collect())
}

/// Words in a note that name a sound rather than something said.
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

/// Sounds the recognizer describes when it hears something that isn't
/// speech, as film subtitles do: "*sad music*", "[BLANK_AUDIO]", "(laughs)".
/// Nobody dictates these. Starred notes of plain words that hug them and
/// square-bracketed notes always go; a round-bracketed one, or stars that
/// don't hug the words, only when it names a sound, since people do speak
/// in brackets and code has stars. A single starred word inside a sentence is
/// a word the speaker leaned on, not a note, and is kept without its stars.
fn strip_sound_notes(text: &str) -> String {
    let text = drop_starred(text, |inner| {
        let words = inner.split_whitespace().count();
        (1..=6).contains(&words) && inner.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '_' || c == '\'')
    });
    if !text.contains(['[', '(', '*']) {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find(['[', '(', '*']) {
        let open = rest[at..].chars().next().unwrap_or('[');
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
            // Stars left after the pass above don't hug words ("* sad music *",
            // "*laughs*then"): only a sound is sure to be a note there.
            (1..=6).contains(&words) && plain && (open == '[' || SOUNDS.iter().any(|s| lower.contains(s)))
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

/// The most words a starred passage can run to before a pair of stars is
/// taken as two separate ones rather than one passage.
const STARRED_MAX_WORDS: usize = 40;

/// Prose Whisper wrapped in asterisks taken out: "from the- *I'm sorry,
/// I'm sorry* Xpost" → "from the Xpost". Nobody dictates asterisks, so
/// outside code everything between a pair of them is Whisper's own: a
/// sound it described or a line it made up, often with commas and
/// apostrophes that [`strip_sound_notes`] won't take. A pair only counts
/// when it hugs words, `*like this*`, with a space or the edge of the text
/// outside each star and only words and sentence punctuation inside, so
/// `*args`, `2 * 3`, `a*b*c` and `*.rs` stay. A hyphen Whisper left on the
/// word before, where the speaker was cut off, goes with it. The one
/// exception is a single word inside a sentence, "I *really* mean it":
/// Whisper marking a word that was said, so the word stays.
pub fn drop_starred_text(text: &str) -> String {
    drop_starred(text, |inner| {
        inner.chars().all(|c| c.is_alphanumeric() || c == ' ' || ",.;:!?'’\"-".contains(c))
            && inner.chars().any(char::is_alphabetic)
            && inner.split_whitespace().count() <= STARRED_MAX_WORDS
    })
}

/// Starred passages whose inside `takes` dropped, and a starred word inside
/// a sentence unstarred; see [`drop_starred_text`].
fn drop_starred(text: &str, takes: impl Fn(&str) -> bool) -> String {
    if !text.contains('*') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('*') {
        let before = if at > 0 { rest[..at].chars().next_back() } else { out.chars().next_back() };
        let opens = before.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '"' | '“'))
            && rest[at + 1..].chars().next().is_some_and(|c| !c.is_whitespace() && c != '*');
        let Some(len) = opens.then(|| starred_span(&rest[at + 1..], &takes)).flatten() else {
            out.push_str(&rest[..at + 1]);
            rest = &rest[at + 1..];
            continue;
        };
        out.push_str(&rest[..at]);
        let inner = &rest[at + 1..at + 1 + len];
        let after = &rest[at + 1 + len + 1..];
        if is_emphasis(&out, inner, after) {
            out.push_str(inner);
            rest = after;
            continue;
        }
        let trimmed = out.trim_end().len();
        out.truncate(trimmed);
        // "the- *...*": the hyphen marked where the made-up text cut in.
        if out.ends_with('-') && out[..out.len() - 1].chars().next_back().is_some_and(char::is_alphabetic) {
            out.pop();
        }
        rest = after.trim_start();
        // "Okay, *sighs*, let's go": one comma, not two.
        if out.ends_with([',', '.', '!', '?', ';', ':']) {
            rest = rest.trim_start_matches([',', '.', '!', '?', ';', ':']).trim_start();
        }
        let joins_on = rest.starts_with([',', '.', '!', '?', ';', ':']) || rest.is_empty();
        if out.is_empty() {
            // Nothing before it: what follows starts the text.
            rest = rest.trim_start_matches([',', '.', '!', '?', ';', ':']).trim_start();
        } else if !joins_on {
            out.push(' ');
        }
    }
    out.push_str(rest);
    out
}

/// Whether a starred `inner`, with `before` and `after` it, is one word the
/// speaker leaned on: a single word that names no sound, with a word (or a
/// comma) before it in the same sentence and the sentence going on after
/// it, in a lowercase word or its closing punctuation. In the bench and the
/// dictation history every starred word that stood alone, came after a
/// full stop or ended the text was a sound or a word Whisper made up
/// (`*Police*`, `... expensive. *Bang*`); the one inside a sentence was
/// said ("he just went *moosh* and spat it out").
fn is_emphasis(before: &str, inner: &str, after: &str) -> bool {
    let word = inner.chars().any(char::is_alphabetic) && inner.chars().all(|c| c.is_alphanumeric() || matches!(c, '\'' | '’' | '-'));
    let lower = inner.to_lowercase();
    let in_sentence = before.trim_end().chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == ',');
    let goes_on = match after.chars().next() {
        Some(c) if ".,!?;:".contains(c) => true,
        // The next word, or the next starred word ("so *very* *very* good").
        Some(c) if c.is_whitespace() => {
            let next = after.trim_start();
            next.strip_prefix('*').unwrap_or(next).chars().next().is_some_and(|c| c.is_lowercase() || c.is_ascii_digit())
        }
        _ => false,
    };
    word && in_sentence && goes_on && !SOUNDS.iter().any(|s| lower.contains(s))
}

/// How long the starred passage at the start of `after` (the text just past
/// an opening star) is, up to its closing star, if it hugs words and
/// `takes` its inside.
fn starred_span(after: &str, takes: impl Fn(&str) -> bool) -> Option<usize> {
    let close = after.find('*')?;
    let inner = &after[..close];
    let hugs = inner.chars().next_back().is_some_and(|c| !c.is_whitespace())
        && after[close + 1..].chars().next().is_none_or(|c| c.is_whitespace() || ",.;:!?)\"”".contains(c));
    (hugs && takes(inner)).then_some(close)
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
        assert!(!is_silent(&syllables(0.2)));
        // A steady tone with no gaps is the room, however loud: a voice
        // always drops back between syllables.
        let tone: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.2).collect();
        assert!(is_silent(&tone));
    }

    /// A second of a tone that comes and goes like syllables: 120 ms on,
    /// 80 ms off, in a quiet room.
    fn syllables(level: f32) -> Vec<f32> {
        (0..16_000).map(|i| if i % 3_200 < 1_920 { (i as f32 * 0.05).sin() * level } else { 0.0002 }).collect()
    }

    #[test]
    fn sound_check_reports_what_the_silence_check_saw() {
        let quiet = sound_check(&vec![0.001; 16_000]);
        assert!(quiet.silent());
        assert_eq!((quiet.frames, quiet.sound_frames), (50, 0));
        assert_eq!(quiet.voice_frames, 0);
        assert_eq!(quiet.to_string(), "0/50 frames over 0.0030, 0 voiced (room 0.0010, loudest 0.0010), silent");
        let loud = sound_check(&syllables(0.3));
        assert!(!loud.silent() && loud.sound_frames == 30 && loud.voice_frames == 30 && loud.loudest > 0.2, "{loud}");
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

    /// A measurement as the log prints it: `sound_frames/frames`, plus how
    /// many frames rose over half the room again (`voice_frames`).
    fn measured(sound_frames: usize, frames: usize, voice_frames: usize) -> SoundCheck {
        SoundCheck { frames, sound_frames, voice_frames, room: 0.0012, threshold: 0.0036, loudest: 0.03 }
    }

    /// A clip of constant level `room`, with `loud` frames at `level` from
    /// the half-second mark.
    fn room_with_burst(room: f32, seconds: f32, loud: usize, level: f32) -> Vec<f32> {
        let mut clip = vec![room; (seconds * SAMPLE_RATE as f32) as usize];
        let from = SAMPLE_RATE as usize / 2;
        clip[from..from + loud * FRAME_SAMPLES].fill(level);
        clip
    }

    /// Ten seconds of full speech.
    fn speech() -> SoundCheck {
        measured(500, 500, 500)
    }

    #[test]
    fn drops_phantoms_on_short_clips() {
        assert_eq!(sanitize(" Thank you. ", &measured(40, 50, 40)), "");
        assert_eq!(sanitize("Thank you.", &measured(200, 300, 250)), "Thank you.");
        assert_eq!(sanitize(" ship it ", &measured(40, 50, 40)), "ship it");
    }

    #[test]
    fn drops_phantoms_on_thin_clips_of_any_length() {
        // 4.7 s, 9/235 frames over the line, room 0.0012, loudest 0.0050:
        // a silent press that came back "Thank you." and was typed.
        assert_eq!(sanitize("Thank you.", &measured(9, 235, 12)), "");
        assert_eq!(sanitize("Thanks for watching!", &measured(19, 400, 25)), "");
        // Real words on the same thin clip are kept for the next rule to judge.
        assert_eq!(sanitize("Ship it.", &measured(9, 235, 12)), "Ship it.");
    }

    #[test]
    fn drops_more_words_than_the_sound_could_carry() {
        // 2.0 s, 24/100: nine words in under half a second of sound.
        assert_eq!(sanitize("What is the difference between the PR and the PR?", &measured(24, 100, 30)), "");
        // 4.7 s, 9 frames of sound: a whole sentence in a breath.
        assert_eq!(sanitize("So, you can see the camera on the camera.", &measured(9, 235, 12)), "");
    }

    #[test]
    fn short_real_replies_always_survive() {
        assert_eq!(sanitize("Yes.", &measured(12, 60, 12)), "Yes.");
        assert_eq!(sanitize("Send it.", &measured(15, 70, 15)), "Send it.");
        assert_eq!(sanitize("No.", &measured(8, 40, 8)), "No.");
    }

    #[test]
    fn normal_speech_is_kept() {
        // 8.3 s, 221/415 frames, a real dictation from the log: 11 words.
        let said = "Okay so the sound check now logs every press we make.";
        assert_eq!(sanitize(said, &measured(221, 415, 300)), said);
        // Six words in 29 frames is as dense as the densest real clips in the
        // bench (quiet LibriSpeech readings), so the word count alone can't
        // call it a phantom: it is kept here, and Whisper's thin-clip
        // handling is what stands between it and the cursor.
        assert_eq!(sanitize("You can do whatever you want.", &measured(29, 150, 29)), "You can do whatever you want.");
        // A whisper: few frames clear the sound line, but most stand well
        // over the room. Taken from the quiet-whisper bench set's densest clip.
        let whispered = "and the old man went on saying the same thing over and over while the boy sat still";
        assert_eq!(sanitize(whispered, &measured(18, 260, 150)), whispered);
    }

    #[test]
    fn a_looped_real_sentence_is_left_for_the_filter() {
        // Whisper wrote this quiet-normal bench clip (8.2 s, 229/410 frames
        // of sound) out seven times over; the filter takes the copies out
        // later, so the words aren't lost here.
        let once = "For one long moment he paused, stupid, agape, with utter amazement, then leaned dizzily against the tree.";
        let looped = [once; 7].join(" ");
        assert_eq!(sanitize(&looped, &measured(229, 410, 274)), looped);
    }

    #[test]
    fn gate_is_stricter_only_when_the_room_is_loud() {
        // A loud room (0.0013): frames at 0.0035 are under three times the
        // room, so they are no longer sound.
        let loud_room = sound_check(&room_with_burst(0.0013, 3.0, 20, 0.0035));
        assert!((loud_room.threshold - 0.0039).abs() < 1e-6, "{loud_room}");
        assert!(loud_room.silent(), "{loud_room}");
        // A quiet room keeps the old line: four times the room, capped at 0.003.
        let quiet_room = sound_check(&room_with_burst(0.0006, 3.0, 20, 0.0035));
        assert!((quiet_room.threshold - 0.0024).abs() < 1e-6, "{quiet_room}");
        assert!(!quiet_room.silent(), "{quiet_room}");
        let mid_room = sound_check(&room_with_burst(0.0009, 3.0, 20, 0.0035));
        assert!((mid_room.threshold - 0.003).abs() < 1e-6, "{mid_room}");
    }

    #[test]
    fn a_burst_in_a_loud_room_passes_the_gate_but_not_sanitize() {
        // Room 0.0012 with 9 frames at 0.0045 (the start sound racing the
        // recorder): 0.0045 clears three times the room, so the gate lets
        // it through to the speech model...
        let burst = sound_check(&room_with_burst(0.0012, 4.7, 9, 0.0045));
        assert!(!burst.silent(), "{burst}");
        assert_eq!((burst.sound_frames, burst.voice_frames), (9, 9));
        // ...and what the model makes of it is dropped.
        assert_eq!(sanitize("Thank you.", &burst), "");
        assert_eq!(sanitize("You can do whatever you want, all day long.", &burst), "");
        assert_eq!(sanitize("Yes.", &burst), "Yes.");
    }

    #[test]
    fn starred_text_whisper_made_up_is_dropped() {
        // From the history: a 26.7 s dictation with an invented aside in it.
        assert_eq!(
            drop_starred_text(
                "And is this the Karpathi thing from the- *I'm sorry, I'm sorry, I'm sorry, I'm sorry* Xpost, the actual setup"
            ),
            "And is this the Karpathi thing from the Xpost, the actual setup"
        );
        assert_eq!(drop_starred_text("*Sighs.* Okay, let's go."), "Okay, let's go.");
        assert_eq!(drop_starred_text("Ship it *door closes, footsteps*."), "Ship it.");
        assert_eq!(drop_starred_text("We're done. *Laughs*"), "We're done.");
        assert_eq!(drop_starred_text("Okay, *sighs*, let's go."), "Okay, let's go.");
        assert_eq!(drop_starred_text("Wait. *laughs*. Fine"), "Wait. Fine");
    }

    #[test]
    fn starred_code_and_arithmetic_are_kept() {
        for said in [
            "call it with *args and **kwargs",
            "Rate it 2 * 3 * 4.",
            "Two times * three.",
            "a*b*c is the product",
            "the pointer is *ptr then *ptr2",
            "glob it with *.rs and *.toml",
            "no stars here",
            "a lone * at the end *",
            "",
        ] {
            assert_eq!(drop_starred_text(said), said);
        }
    }

    #[test]
    fn a_swear_word_whisper_starred_out_is_written_as_said() {
        for (heard, typed) in [
            ("What the f*ck was that last dictation?", "What the fuck was that last dictation?"),
            ("F**k, that's f***ing bullsh*t.", "Fuck, that's fucking bullshit."),
            ("WHAT THE F*CK", "WHAT THE FUCK"),
            ("This sh*t's broken, you a**hole!", "This shit's broken, you asshole!"),
            ("And...f*ck, I forgot.", "And...fuck, I forgot."),
            // The stars of two words aren't a pair around a sound.
            ("f*ck the music sh*t", "fuck the music shit"),
        ] {
            assert_eq!(sanitize(heard, &speech()), typed);
        }
        // Not a swear word, more than one it could be, or code.
        for said in [
            "a*b*c is the product",
            "the area is a*s or d*c*s",
            "you d***",
            "call f*",
            "glob as* and shit*",
            "open src/f*ck",
            "f*ck.rs is a file",
            "call it with *args and **kwargs",
            "x = s***_t",
        ] {
            assert_eq!(sanitize(said, &speech()), said);
        }
    }

    #[test]
    fn a_starred_word_inside_a_sentence_was_said() {
        // Whisper stars a word the speaker leaned on; the word was said.
        for (heard, typed) in [
            ("I *really* mean it.", "I really mean it."),
            ("That's *huge*.", "That's huge."),
            ("Well, *honestly* it's fine.", "Well, honestly it's fine."),
            // From the AMI meeting set: a sound the speaker made as a word.
            ("and he just went *moosh* and spat it all out", "and he just went moosh and spat it all out"),
            ("it was so *very* *very* good", "it was so very very good"),
        ] {
            assert_eq!(sanitize(heard, &speech()), typed, "sanitize: {heard}");
            assert_eq!(drop_starred_text(heard), typed, "drop_starred_text: {heard}");
        }
        // Not plain words, so sanitize leaves it for the cleanup step.
        assert_eq!(drop_starred_text("take the *1st* one"), "take the 1st one");
    }

    #[test]
    fn starred_notes_and_made_up_spans_still_go() {
        for (heard, typed) in [
            // Sound notes, wherever they sit.
            ("we watched it *laughs* again", "we watched it again"),
            ("Okay, *sighs*, let's go.", "Okay, let's go."),
            // From the history and the bench: a word alone, or after the
            // sentence ended, is Whisper's own.
            ("*Police*", ""),
            ("*Pickle*", ""),
            ("popcorn is not that expensive. *Bang*", "popcorn is not that expensive."),
            ("for the grandparents, I think. *painful*", "for the grandparents, I think."),
            ("But... *snort* *snort* Feels like a Java course.", "But... Feels like a Java course."),
            ("We shipped it *Bang*", "We shipped it"),
            // Two or more starred words: never seen as emphasis, always made up.
            ("*sad music* Eventually it's Ed.", "Eventually it's Ed."),
            ("and then *door closes* we left", "and then we left"),
            ("create *makes a lot of money* portal accounts", "create portal accounts"),
            // Stars that don't hug the words still go when they name a sound.
            ("* sad music * hello", "hello"),
            ("*sad music*Eventually it's Ed.", "Eventually it's Ed."),
            ("Okay*laughs* go", "Okay go"),
        ] {
            assert_eq!(sanitize(heard, &speech()), typed, "sanitize: {heard}");
        }
        assert_eq!(drop_starred_text("popcorn is not that expensive. *Bang*"), "popcorn is not that expensive.");
        assert_eq!(drop_starred_text("and then *door closes* we left"), "and then we left");
        assert_eq!(drop_starred_text("*Police*"), "");
    }

    #[test]
    fn sanitize_leaves_starred_code_alone() {
        for said in
            ["call it with *args and **kwargs", "Rate it 2 * 3 * 4.", "glob it with *.rs and *.toml", "the pointer is *ptr then *ptr2"]
        {
            assert_eq!(sanitize(said, &speech()), said);
        }
    }

    #[test]
    fn sound_notes_are_dropped_and_speech_is_kept() {
        assert_eq!(sanitize("*sad music* Eventually it's going to be Ed.", &speech()), "Eventually it's going to be Ed.");
        assert_eq!(
            sanitize("and automatically create *makes a lot of money* portal accounts", &speech()),
            "and automatically create portal accounts"
        );
        assert_eq!(sanitize("[BLANK_AUDIO]", &speech()), "");
        assert_eq!(sanitize("Yes. (laughs) I know. [music]", &speech()), "Yes. I know.");
        for said in ["Send it (the long one) to Sam.", "Rate it 4 * 5 * 6.", "See section [3] and item [a1].", "Two times * three."] {
            assert_eq!(sanitize(said, &speech()), said);
        }
    }
}
