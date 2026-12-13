// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What each step of a dictation produced, for the developer build's capture.
//! Only compiled with the `capture` feature; the customer build has none of it.
//!
//! The speech engine and the cleanup model are wrapped in taps that note
//! what they returned. The shell calls `capture_reset` when a dictation
//! starts and `capture_take_details` once it's done. Meeting transcription
//! goes through `transcribe_timed`, which isn't noted, so a meeting running
//! alongside doesn't end up in a dictation's pieces.

use fnspeak_core::cleanup::{Cleaner, CleanupError, CleanupRequest, Llm};
use fnspeak_core::stt::{Abort, SttEngine, SttError, SttHints, TimedWord};
use fnspeak_core::DictationResult;
use std::cell::Cell;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// One pass of the speech engine over part or all of the recording.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CapturePass {
    /// `whole` for a clip transcribed in one go, `continuing` for a piece
    /// of a dictation transcribed at a pause or at the end.
    pub kind: String,
    pub samples: u64,
    pub text: Option<String>,
    pub error: Option<String>,
}

/// One request to the cleanup model and its answer before the guardrail.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CaptureCleanupTurn {
    pub cleaner: String,
    /// What the model was given: the transcript after the rules.
    pub input: String,
    pub answer: Option<String>,
    pub error: Option<String>,
    pub ms: u64,
}

/// Everything noted for the last dictation.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CaptureDetails {
    /// The same as the dictation's `raw`, to match the two up.
    pub raw: String,
    /// After the rule-based filter and vocabulary fixes.
    pub filtered: String,
    pub app_families: Vec<String>,
    pub passes: Vec<CapturePass>,
    pub cleanup_turns: Vec<CaptureCleanupTurn>,
}

#[derive(Default)]
struct Tap {
    armed: bool,
    /// Bumped by each `capture_reset` and `capture_skip`. Everything is
    /// noted under the dictation it was made for (see `with_epoch`), so a
    /// pass or a part still running from an earlier, cancelled or private
    /// dictation never lands in a later one.
    epoch: u64,
    passes: Vec<CapturePass>,
    turns: Vec<CaptureCleanupTurn>,
    last: Option<CaptureDetails>,
}

fn tap() -> MutexGuard<'static, Tap> {
    static TAP: OnceLock<Mutex<Tap>> = OnceLock::new();
    TAP.get_or_init(|| Mutex::new(Tap::default())).lock().unwrap_or_else(|e| e.into_inner())
}

/// A dictation is starting: forget what was noted before and note from now.
#[uniffi::export]
pub fn capture_reset() {
    let mut t = tap();
    let epoch = t.epoch.wrapping_add(1);
    *t = Tap { armed: true, epoch, ..Tap::default() };
}

/// A dictation is starting that isn't captured (a password field, an
/// excluded app): nothing is noted until the next `capture_reset`, and
/// whatever an earlier dictation still had coming is dropped.
#[uniffi::export]
pub fn capture_skip() {
    let mut t = tap();
    let epoch = t.epoch.wrapping_add(1);
    *t = Tap { armed: false, epoch, ..Tap::default() };
}

thread_local! {
    /// The dictation the engine is working on, on this thread.
    static WORKING_ON: Cell<Option<u64>> = const { Cell::new(None) };
}

/// The tap's dictation number now: the one a dictation starting now is.
pub(crate) fn current_epoch() -> u64 {
    tap().epoch
}

/// Run `work` with whatever it notes filed under dictation `epoch`.
pub(crate) fn with_epoch<T>(epoch: u64, work: impl FnOnce() -> T) -> T {
    let before = WORKING_ON.with(|w| w.replace(Some(epoch)));
    let result = work();
    WORKING_ON.with(|w| w.set(before));
    result
}

/// Whether something made for dictation `epoch` (or, with none, for the one
/// this thread is working on) belongs in what's being noted now.
fn belongs(t: &Tap, epoch: Option<u64>) -> bool {
    let epoch = epoch.or_else(|| WORKING_ON.with(Cell::get));
    // Made outside any dictation call: only while one is being captured.
    t.armed && epoch.is_none_or(|e| e == t.epoch)
}

/// What was noted for the dictation that finished last, once.
#[uniffi::export]
pub fn capture_take_details() -> Option<CaptureDetails> {
    tap().last.take()
}

/// The writing style the core picks for an app when none was chosen in
/// settings, as its lowercase name (`casual`, `professional`, `email`,
/// `code`, `notes`).
#[uniffi::export]
pub fn capture_style_for(app_id: String, url: Option<String>) -> String {
    let ctx = fnspeak_core::DictationContext { app_id, url, ..Default::default() };
    format!("{:?}", ctx.style()).to_lowercase()
}

/// Called as each dictation result leaves the core.
pub(crate) fn note_result(r: &DictationResult) {
    let mut t = tap();
    if !belongs(&t, None) {
        return;
    }
    t.armed = false;
    let passes = std::mem::take(&mut t.passes);
    let cleanup_turns = std::mem::take(&mut t.turns);
    t.last = Some(CaptureDetails {
        raw: r.raw.clone(),
        filtered: r.filtered.clone(),
        app_families: r.app_families.clone(),
        passes,
        cleanup_turns,
    });
}

fn note_pass(kind: &str, samples: usize, result: &Result<String, SttError>) {
    let mut t = tap();
    if !belongs(&t, None) {
        return;
    }
    let (text, error) = match result {
        Ok(text) => (Some(text.clone()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    t.passes.push(CapturePass { kind: kind.into(), samples: samples as u64, text, error });
}

fn note_turn(epoch: Option<u64>, cleaner: String, input: &str, result: &Result<String, CleanupError>, ms: u64) {
    let mut t = tap();
    if !belongs(&t, epoch) {
        return;
    }
    let (answer, error) = match result {
        Ok(text) => (Some(text.clone()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    t.turns.push(CaptureCleanupTurn { cleaner, input: input.to_string(), answer, error, ms });
}

/// Wrap a speech engine so its passes are noted.
pub(crate) fn tap_stt(inner: Box<dyn SttEngine>) -> Box<dyn SttEngine> {
    Box::new(TapStt { inner })
}

/// Wrap a cleanup model so its answers are noted.
pub(crate) fn tap_cleaner(inner: Option<Box<dyn Cleaner>>) -> Option<Box<dyn Cleaner>> {
    inner.map(|inner| Box::new(TapCleaner { inner, epoch: None }) as Box<dyn Cleaner>)
}

struct TapStt {
    inner: Box<dyn SttEngine>,
}

impl SttEngine for TapStt {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn transcribe(&mut self, audio: &[f32], hints: &SttHints) -> Result<String, SttError> {
        let result = self.inner.transcribe(audio, hints);
        note_pass("whole", audio.len(), &result);
        result
    }

    // Meetings: passed straight through, not noted.
    fn transcribe_timed(&mut self, audio: &[f32], hints: &SttHints) -> Result<(String, Vec<TimedWord>), SttError> {
        self.inner.transcribe_timed(audio, hints)
    }

    fn transcribe_continuing(&mut self, audio: &[f32], hints: &SttHints, preceding: &str) -> Result<String, SttError> {
        let result = self.inner.transcribe_continuing(audio, hints, preceding);
        note_pass("continuing", audio.len(), &result);
        result
    }

    fn last_no_speech(&self) -> Option<f32> {
        self.inner.last_no_speech()
    }

    fn set_abort(&mut self, abort: Option<Abort>) {
        self.inner.set_abort(abort)
    }
}

struct TapCleaner {
    inner: Box<dyn Cleaner>,
    /// For a fork: the dictation it was made for. The shared cleaner notes
    /// under whichever dictation is current.
    epoch: Option<u64>,
}

impl Cleaner for TapCleaner {
    fn name(&self) -> String {
        self.inner.name()
    }

    fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        let started = Instant::now();
        let result = self.inner.clean(req);
        note_turn(self.epoch, self.inner.name(), req.transcript, &result, started.elapsed().as_millis() as u64);
        result
    }

    fn llm(&self) -> Option<Box<dyn Llm>> {
        self.inner.llm()
    }

    // Parts cleaned while the speaker talks are noted too.
    fn fork(&self) -> Option<Box<dyn Cleaner>> {
        let epoch = WORKING_ON.with(Cell::get).unwrap_or_else(current_epoch);
        self.inner.fork().map(|inner| Box::new(TapCleaner { inner, epoch: Some(epoch) }) as Box<dyn Cleaner>)
    }
}

/// The tap is one per process: these tests take turns with it.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use fnspeak_core::stt::FixedTranscript;
    use fnspeak_core::DictationContext;

    struct Echo;
    impl Cleaner for Echo {
        fn name(&self) -> String {
            "echo".into()
        }
        fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
            Ok(format!("{}!", req.transcript))
        }
    }

    fn result(raw: &str) -> DictationResult {
        let mut p = fnspeak_core::Pipeline::new(
            Box::new(FixedTranscript(raw.into())),
            fnspeak_core::vocab::VocabIndex::open(":memory:").unwrap(),
            fnspeak_core::CleanupMode::FilterOnly,
        );
        p.clean(raw, &DictationContext::default()).unwrap()
    }

    #[test]
    fn notes_passes_and_answers_between_reset_and_result() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        capture_reset();
        let mut stt = tap_stt(Box::new(FixedTranscript("hello there".into())));
        stt.transcribe_continuing(&[0.0; 160], &SttHints::default(), "").unwrap();
        stt.transcribe(&[0.0; 320], &SttHints::default()).unwrap();
        // A meeting's pass isn't noted.
        stt.transcribe_timed(&[0.0; 480], &SttHints::default()).unwrap();
        let mut cleaner = tap_cleaner(Some(Box::new(Echo))).unwrap();
        let ctx = DictationContext::default();
        let req =
            CleanupRequest { transcript: "hello there", context: &ctx, vocabulary: &[], suggestions: &[], hints: &[], sound_alikes: &[] };
        assert_eq!(cleaner.clean(&req).unwrap(), "hello there!");
        note_result(&result("hello there"));

        let details = capture_take_details().expect("details for the dictation");
        assert_eq!(details.raw, "hello there");
        assert_eq!(details.passes.iter().map(|p| (p.kind.as_str(), p.samples)).collect::<Vec<_>>(), [("continuing", 160), ("whole", 320)]);
        assert_eq!(details.cleanup_turns.len(), 1);
        assert_eq!(details.cleanup_turns[0].answer.as_deref(), Some("hello there!"));
        assert_eq!(details.cleanup_turns[0].input, "hello there");
        // Taken once.
        assert!(capture_take_details().is_none());
    }

    #[derive(Clone)]
    struct Forkable;
    impl Cleaner for Forkable {
        fn name(&self) -> String {
            "forkable".into()
        }
        fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
            Ok(req.transcript.to_uppercase())
        }
        fn fork(&self) -> Option<Box<dyn Cleaner>> {
            Some(Box::new(Forkable))
        }
    }

    #[test]
    fn a_part_cleaned_for_an_earlier_dictation_is_not_noted_in_a_later_one() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = DictationContext::default();
        let req = |t| CleanupRequest { transcript: t, context: &ctx, vocabulary: &[], suggestions: &[], hints: &[], sound_alikes: &[] };
        let cleaner = tap_cleaner(Some(Box::new(Forkable))).unwrap();
        capture_reset();
        // Forked while the first (private, never captured) dictation talked.
        let mut stale = cleaner.fork().unwrap();
        capture_reset();
        let mut current = cleaner.fork().unwrap();
        stale.clean(&req("the secret")).unwrap();
        current.clean(&req("see you soon")).unwrap();
        note_result(&result("see you soon"));
        let turns = capture_take_details().unwrap().cleanup_turns;
        assert_eq!(turns.iter().map(|t| t.input.as_str()).collect::<Vec<_>>(), ["see you soon"]);
    }

    #[test]
    fn a_pass_from_an_earlier_dictation_is_dropped() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut stt = tap_stt(Box::new(FixedTranscript("the secret".into())));
        capture_reset();
        let first = current_epoch();
        capture_reset();
        let second = current_epoch();
        with_epoch(first, || stt.transcribe(&[0.0; 160], &SttHints::default()).unwrap());
        with_epoch(second, || stt.transcribe(&[0.0; 320], &SttHints::default()).unwrap());
        with_epoch(second, || note_result(&result("the secret")));
        let passes = capture_take_details().unwrap().passes;
        assert_eq!(passes.iter().map(|p| p.samples).collect::<Vec<_>>(), [320]);
    }

    #[test]
    fn nothing_is_noted_while_a_private_dictation_runs() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut stt = tap_stt(Box::new(FixedTranscript("the secret".into())));
        let mut cleaner = tap_cleaner(Some(Box::new(Echo))).unwrap();
        capture_reset();
        // A private one starts while the last one's tap was still armed.
        capture_skip();
        let private = current_epoch();
        let ctx = DictationContext::default();
        let req =
            CleanupRequest { transcript: "the secret", context: &ctx, vocabulary: &[], suggestions: &[], hints: &[], sound_alikes: &[] };
        with_epoch(private, || {
            stt.transcribe(&[0.0; 160], &SttHints::default()).unwrap();
            cleaner.clean(&req).unwrap();
            note_result(&result("the secret"));
        });
        // Nor outside a dictation call.
        cleaner.clean(&req).unwrap();
        assert!(capture_take_details().is_none());
    }

    #[test]
    fn names_the_style_the_core_would_pick() {
        assert_eq!(capture_style_for("com.apple.Terminal".into(), None), "code");
        assert_eq!(capture_style_for("com.apple.mail".into(), None), "email");
    }

    #[test]
    fn nothing_is_noted_without_a_reset() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        capture_reset();
        note_result(&result("first"));
        let _ = capture_take_details();
        // Disarmed: a dictation that wasn't started through the shell's
        // capture (the phone link) leaves nothing behind.
        let mut stt = tap_stt(Box::new(FixedTranscript("phone".into())));
        stt.transcribe(&[0.0; 160], &SttHints::default()).unwrap();
        note_result(&result("phone"));
        assert!(capture_take_details().is_none());
    }
}
