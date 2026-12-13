// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The whole dictation path: audio → speech-to-text → spoken commands at
//! the end → rule-based filter → the app's own commands and symbols →
//! vocabulary fixes → cleanup model → guardrail → text to insert.
//!
//! Every step after speech-to-text has a safe fallback, so a slow or failing
//! cleanup model never loses a dictation: the user gets the filtered text.

use crate::apps::{self, AppKnowledge};
use crate::cleanup::{
    guardrail_after_breaks, has_repeated_sentence, needs_model, needs_repair, trim_expanded_terms, Cleaner, CleanupError, CleanupMode,
    CleanupRequest, Llm,
};
use crate::commands::split_trailing;
use crate::context::{DictationContext, Style};
use crate::filter::{
    broken_off, drop_dashes, drop_dashes_casual, drop_pause_ellipses, drop_pause_ellipses_casual, filter, has_pause_mid_text,
    join_conjunction_sentences, settle_pause_before, without_echo,
};
use crate::history::History;
use crate::hosted::{HostedRequest, HostedSpeech, HostedStream};
use crate::snippets::{self, SnippetStore};
use crate::stt::{
    sanitize, sound_check, unstar_swears, words_match, Abort, SoundCheck, SttEngine, SttError, SttHints, TimedWord, SAMPLE_RATE,
};
use crate::style_rules;
use crate::vocab::{
    apply_corrections, apply_suggestions, LearnedCorrection, Suggestion, UserVocab, VocabIndex, WordPacks, AUTO_APPLY_SCORE,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Terms passed to the speech engine and the cleanup model per dictation.
const VOCAB_PER_DICTATION: usize = 40;
/// How many of those the app's family may take in what the speech engine is
/// told to expect. The user's own names keep the rest.
const FAMILY_TERMS_FOR_SPEECH: usize = 12;

/// Pause detection while dictating looks at the audio in 20 ms frames.
const FRAME_SAMPLES: usize = SAMPLE_RATE as usize / 50;
/// A frame below this RMS level counts as quiet. A bit above `SILENCE_RMS`,
/// which judges whole clips: one frame of breath or room noise shouldn't
/// count as speech, and a quiet stretch inside a word is far shorter than
/// a pause.
const PAUSE_RMS: f32 = 0.008;
/// That level suits a voice close to the microphone. Someone further away,
/// or trailing off at the end of a sentence, speaks below it, and their last
/// words must not be taken for a pause. So the level actually used is a
/// tenth of the loudest frame so far, between this floor and `PAUSE_RMS`.
const PAUSE_RMS_FLOOR: f32 = 0.002;
/// This long a quiet run after speech and the speaker may be done, so what's
/// been said so far is transcribed ahead of time. If they let go without
/// saying more, that transcript is the answer and nothing is left to wait
/// for; if they carry on, it's thrown away (and stopped, if it's still
/// running). At 300 ms half of short dictations were let go before it
/// started, and paid a whole pass after release.
const AHEAD_SAMPLES: usize = SAMPLE_RATE as usize * 150 / 1000;
/// How far into the pause that transcript goes, when that much has arrived:
/// the end of a soft last word reads as quiet before it's over, and has to
/// stay whole.
const AHEAD_CUT_SAMPLES: usize = SAMPLE_RATE as usize * 200 / 1000;
/// Least speech (from its first loud frame to the pause) worth transcribing
/// on its own. Shorter chunks give Whisper too little to go on, and it
/// invents text from them.
const MIN_CHUNK_SAMPLES: usize = SAMPLE_RATE as usize;
/// A pause this long, after at least `CHUNK_SAMPLES` of speech, ends a chunk
/// for good: what follows is transcribed separately. Chunks are kept long and
/// only cut at real pauses, because each one is punctuated as if it were a
/// whole utterance. Cutting at every breath turned one sentence into
/// "It works. But, it hasn't been tested."
const CHUNK_PAUSE_SAMPLES: usize = SAMPLE_RATE as usize * 700 / 1000;
const CHUNK_SAMPLES: usize = SAMPLE_RATE as usize * 10;
/// Past this a chunk ends at the next pause of any length, to stay inside
/// the window Whisper handles quickly.
const MAX_CHUNK_SAMPLES: usize = SAMPLE_RATE as usize * 18;
/// Cleaning up while the speaker talks: past this much audio with no pause
/// to cut at, it's cut anyway, at the quietest moment since
/// `FORCE_SEARCH_FROM`. Otherwise a long run of speech is all left for
/// release, speech-to-text and cleanup both.
const FORCE_SAMPLES: usize = SAMPLE_RATE as usize * 19;
const FORCE_SEARCH_FROM: usize = SAMPLE_RATE as usize * 15;
/// Showing words while someone talks without pausing: after this much
/// audio with no pass, the audio so far is transcribed for the pill alone.
/// Before, nothing showed until the first pause.
const SHOW_EVERY_SAMPLES: usize = SAMPLE_RATE as usize * 3 / 2;
/// That pass ends at the quietest frame of the newest audio this long, so
/// it's less likely to land mid-word.
const SHOW_CUT_SEARCH_SAMPLES: usize = SAMPLE_RATE as usize * 300 / 1000;
/// A quiet run this long may be a pause starting, whose own pass is the one
/// that matters: no pass for show until the speaker is heard again.
const SHOW_QUIET_SAMPLES: usize = SAMPLE_RATE as usize / 10;
/// Past this much audio since the last cut, a pass for show costs too much
/// and runs past what Whisper takes in one go.
const SHOW_MAX_SAMPLES: usize = SAMPLE_RATE as usize * 28;

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error(transparent)]
    Stt(#[from] SttError),
    #[error("vocabulary error: {0}")]
    Vocab(#[from] crate::vocab::VocabError),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Timings {
    /// Speech-to-text the user waited for: all of it for `dictate`, only
    /// what ran after `finish` for a session.
    pub stt_ms: u64,
    /// Speech-to-text that ran while the user was still talking.
    #[serde(default)]
    pub stt_live_ms: u64,
    pub cleanup_ms: u64,
    pub total_ms: u64,
    /// Parts of a session cleaned while the speaker talked and used as
    /// they were; 0 when the whole was cleaned at release.
    #[serde(default)]
    pub parts_reused: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DictationResult {
    /// Exactly what the speech engine heard.
    pub raw: String,
    /// After the rule-based filter and high-confidence vocabulary fixes.
    pub filtered: String,
    /// The cleaned text, before adjusting it to the cursor position.
    pub text: String,
    /// What to insert at the cursor (spacing and capitalization adjusted,
    /// plus any line breaks asked for with "new line" or "new paragraph").
    pub insert: String,
    /// Characters right before the cursor to delete before typing `insert`:
    /// 1 when the full stop FnSpeak typed last becomes a comma, else 0.
    #[serde(default)]
    pub delete_before: u32,
    /// The dictation ended with "send it": press Return after inserting.
    pub press_enter: bool,
    pub mode: CleanupMode,
    /// Which cleanup model produced `text`, if one did.
    pub cleaner: Option<String>,
    /// Why the cleanup model's output wasn't used, if it wasn't.
    pub fallback_reason: Option<String>,
    /// How many snippets were expanded in `insert`.
    #[serde(default)]
    pub expanded_snippets: u32,
    /// The cleanup model was left out because the text needed nothing.
    #[serde(default)]
    pub skipped_cleanup: bool,
    /// The app families whose words and rules applied, most specific first.
    #[serde(default)]
    pub app_families: Vec<String>,
    /// Set up for FnSpeak Cloud but dictated on this Mac instead, and why
    /// (a `HostedError::code`).
    #[serde(default)]
    pub cloud_fallback: Option<String>,
    pub timings: Timings,
    /// How the clip measured against the silence check, for the log.
    #[serde(skip)]
    pub sound: Option<SoundCheck>,
    /// How many vocabulary terms the speech model was prompted with.
    #[serde(skip)]
    pub prompt_terms: Option<usize>,
    /// The speech engine's own guess that there was no speech (0 to 1),
    /// the highest across the clip's pieces, for the log.
    #[serde(skip)]
    pub no_speech: Option<f32>,
}

#[derive(Clone)]
pub struct CleanupModel {
    inner: Arc<Mutex<Box<dyn Cleaner>>>,
    can_fork: bool,
}

impl CleanupModel {
    fn new(cleaner: Box<dyn Cleaner>) -> Self {
        let can_fork = cleaner.fork().is_some();
        Self { inner: Arc::new(Mutex::new(cleaner)), can_fork }
    }
}

impl Cleaner for CleanupModel {
    fn name(&self) -> String {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).name()
    }

    fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clean(req)
    }

    fn llm(&self) -> Option<Box<dyn Llm>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).llm()
    }

    fn fork(&self) -> Option<Box<dyn Cleaner>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).fork()
    }
}

pub struct Pipeline {
    stt: Arc<Mutex<Box<dyn SttEngine>>>,
    cleaner: Option<CleanupModel>,
    pub vocab: VocabIndex,
    history: Option<Arc<Mutex<History>>>,
    snippets: Option<Arc<Mutex<SnippetStore>>>,
    /// What each kind of app expects: its vocabulary, commands and symbols.
    pub apps: AppKnowledge,
    pub mode: CleanupMode,
    automatic_lists: Option<bool>,
    /// Treat "send it" / "send that" at the end as a request to press Return.
    pub send_command: bool,
    /// Shared datasets of known names (apps, brands). Empty until the shell
    /// loads some; the user's own vocabulary always wins over them.
    pub word_packs: WordPacks,
    /// FnSpeak Cloud. In cloud mode with this set, dictations go to the
    /// speech host for both speech-to-text and cleanup, and come back here
    /// only for the rules, snippets and fitting to the cursor. The cleaner
    /// is then only used for meeting summaries.
    pub hosted: Option<HostedSpeech>,
    /// With the local cleanup model, clean each finished sentence of a
    /// dictation session in the background while the speaker carries on,
    /// so release only has the rest to clean. The model still sees the
    /// whole dictation whenever a correction could reach back across the
    /// parts. Off, sessions clean everything at release.
    pub clean_while_talking: bool,
    /// While someone talks without pausing, transcribe what they've said
    /// every second and a half for showing in the pill, not only at pauses.
    /// For show only: never settled, never the transcript, stopped the
    /// moment a pause or the key coming up needs the engine. Off, the pill
    /// waits for the first pause. For shells that show live words.
    pub show_while_talking: bool,
    /// Hand the text to the cleaner even when it reads as clean. For a
    /// FnSpeak Cloud answer the host says it cleaned: a stream stitched
    /// from pieces that each end in a full stop reads as clean, and the
    /// host's merged text is the one to type. A command is still typed as
    /// the rules wrote it. Set only for the length of one `clean`.
    pub always_model: bool,
    /// The cleaner is the host's answer for a dictation already sent: see `clean`.
    host_answering: bool,
    /// The cleanup model on this computer, loaded alongside FnSpeak Cloud as
    /// its offline backup. A dictation the host can't take is cleaned with
    /// it; without one it gets the rule-based filter.
    offline_cleaner: Option<CleanupModel>,
    // Drops after this snapshot's model references. The original pipeline
    // keeps one reference, even when a settings change swaps in new models.
    model_users: Arc<()>,
}

impl Pipeline {
    pub fn new(stt: Box<dyn SttEngine>, vocab: VocabIndex, mode: CleanupMode) -> Self {
        Pipeline {
            stt: Arc::new(Mutex::new(stt)),
            cleaner: None,
            vocab,
            history: None,
            snippets: None,
            apps: AppKnowledge::builtin(),
            mode,
            automatic_lists: None,
            send_command: false,
            word_packs: WordPacks::default(),
            hosted: None,
            clean_while_talking: false,
            show_while_talking: false,
            always_model: false,
            host_answering: false,
            offline_cleaner: None,
            model_users: Arc::default(),
        }
    }

    pub fn with_cleaner(mut self, cleaner: Box<dyn Cleaner>) -> Self {
        self.set_cleaner(Some(cleaner));
        self
    }

    pub fn with_history(mut self, history: History) -> Self {
        self.history = Some(Arc::new(Mutex::new(history)));
        self
    }

    pub fn history(&self) -> Option<MutexGuard<'_, History>> {
        self.history.as_ref().map(|store| store.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn set_snippets(&mut self, store: Option<SnippetStore>) {
        self.snippets = store.map(|store| Arc::new(Mutex::new(store)));
    }

    pub fn snippets(&self) -> Option<MutexGuard<'_, SnippetStore>> {
        self.snippets.as_ref().map(|store| store.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Keep a model use visible to shutdown until the caller drops this token.
    pub fn model_user(&self) -> Arc<()> {
        self.model_users.clone()
    }

    /// Called under the same lock that replaces the models at shutdown.
    /// The returned count only includes users of the old configuration.
    pub fn retire_model_users(&mut self) -> Weak<()> {
        Arc::downgrade(&std::mem::take(&mut self.model_users))
    }

    pub fn set_cleaner(&mut self, cleaner: Option<Box<dyn Cleaner>>) -> Option<CleanupModel> {
        std::mem::replace(&mut self.cleaner, cleaner.map(CleanupModel::new))
    }

    pub fn set_offline_cleaner(&mut self, cleaner: Option<Box<dyn Cleaner>>) -> Option<CleanupModel> {
        std::mem::replace(&mut self.offline_cleaner, cleaner.map(CleanupModel::new))
    }

    pub fn has_offline_cleaner(&self) -> bool {
        self.offline_cleaner.is_some()
    }

    pub fn set_stt(&mut self, stt: Box<dyn SttEngine>) -> Arc<Mutex<Box<dyn SttEngine>>> {
        std::mem::replace(&mut self.stt, Arc::new(Mutex::new(stt)))
    }

    /// A dictation's own settings and connections to the existing on-disk
    /// stores. Only the models and immutable configuration data are shared.
    pub fn snapshot(&self, history: bool, snippets: bool) -> rusqlite::Result<Self> {
        Ok(Self {
            stt: self.stt.clone(),
            cleaner: self.cleaner.clone(),
            vocab: self.vocab.reopen()?,
            history: self.history.as_ref().filter(|_| history).map(|store| reopen_store(store, "history", History::reopen)),
            snippets: self.snippets.as_ref().filter(|_| snippets).map(|store| reopen_store(store, "snippets", SnippetStore::reopen)),
            apps: self.apps.clone(),
            mode: self.mode,
            automatic_lists: Some(style_rules::automatic_lists()),
            send_command: self.send_command,
            word_packs: self.word_packs.clone(),
            hosted: self.hosted.clone(),
            clean_while_talking: self.clean_while_talking,
            show_while_talking: self.show_while_talking,
            always_model: self.always_model,
            host_answering: false,
            offline_cleaner: self.offline_cleaner.clone(),
            model_users: self.model_user(),
        })
    }

    pub fn stt_name(&self) -> &'static str {
        self.stt.lock().unwrap_or_else(|e| e.into_inner()).name()
    }

    /// Dictations go to FnSpeak Cloud.
    pub fn uses_host(&self) -> bool {
        self.mode == CleanupMode::Cloud && self.hosted.is_some()
    }

    /// The cleanup model, when the current mode uses one.
    pub fn llm(&self) -> Option<Box<dyn Llm>> {
        self.summary_cleaner().and_then(|c| c.llm())
    }

    pub fn summary_cleaner(&self) -> Option<CleanupModel> {
        match self.mode {
            CleanupMode::Local | CleanupMode::Cloud => self.cleaner.clone(),
            CleanupMode::FilterOnly | CleanupMode::Raw => None,
        }
    }

    /// What the speech engine should expect for a dictation: `speech_hints`
    /// for what's on screen, then the family's words for the recognizer
    /// alone (code keywords in an editor, not in a coding agent's pane),
    /// then the first few terms from the family of the app.
    fn dictation_hints(&self, ctx: &DictationContext) -> Result<SttHints, PipelineError> {
        let mut vocabulary = self.speech_hints(&ctx.searchable())?.vocabulary;
        let profile = self.apps.resolve(ctx);
        let in_agent = profile.ids.first().is_some_and(|id| id == "agents");
        let speech = if in_agent { Vec::new() } else { profile.speech };
        let speech = speech.into_iter().filter(|t| !vocabulary.contains(t)).take(FAMILY_TERMS_FOR_SPEECH);
        let terms = profile.vocabulary.into_iter().filter(|t| !vocabulary.contains(t)).take(FAMILY_TERMS_FOR_SPEECH);
        let family: Vec<String> = speech.chain(terms).collect();
        vocabulary.truncate(VOCAB_PER_DICTATION - family.len());
        vocabulary.extend(family);
        Ok(SttHints { vocabulary })
    }

    /// Run a recorded clip (16 kHz mono f32) through the whole pipeline.
    pub fn dictate(&mut self, audio: &[f32], ctx: &DictationContext) -> Result<DictationResult, PipelineError> {
        if self.uses_host() {
            return self.dictate_hosted(audio, ctx, None);
        }
        let started = Instant::now();
        let seconds = audio.len() as f32 / SAMPLE_RATE as f32;

        let sound = sound_check(audio);
        let mut prompt_terms = None;
        let mut no_speech = None;
        let raw = if sound.silent() {
            String::new()
        } else {
            let hints = self.dictation_hints(ctx)?;
            prompt_terms = Some(hints.vocabulary.len());
            let (heard, reading) = self.transcribe(audio, &hints);
            no_speech = reading;
            sanitize(&heard?, &sound)
        };
        let stt_ms = started.elapsed().as_millis() as u64;

        let mut result = self.clean(&raw, ctx)?;
        result.sound = Some(sound);
        result.prompt_terms = prompt_terms;
        result.no_speech = no_speech;
        result.timings.stt_ms = stt_ms;
        result.timings.total_ms = started.elapsed().as_millis() as u64;
        self.record(&result, ctx, (seconds * 1000.0) as i64);
        Ok(result)
    }

    /// A dictation through FnSpeak Cloud: the whole clip goes to the speech
    /// host, which transcribes and cleans it; its answer then gets the same
    /// rules, guardrail, snippets and cursor fitting as a local dictation.
    /// With `stream`, the host has been sent the clip as it was recorded
    /// and only the end is sent now; if that fails the clip is uploaded.
    /// If the host can't be reached or says no, the clip is transcribed
    /// here and gets the rule-based filter, so nothing is lost.
    fn dictate_hosted(
        &mut self,
        audio: &[f32],
        ctx: &DictationContext,
        stream: Option<HostedStream>,
    ) -> Result<DictationResult, PipelineError> {
        let started = Instant::now();
        let seconds = audio.len() as f32 / SAMPLE_RATE as f32;
        let Some(host) = self.hosted.clone() else { return self.dictate(audio, ctx) };
        let sound = sound_check(audio);
        if sound.silent() {
            // The host invents words in near-silence; it never hears it.
            // Dropping the stream cancels it.
            drop(stream);
            let mut result = self.clean("", ctx)?;
            result.sound = Some(sound);
            result.timings.total_ms = started.elapsed().as_millis() as u64;
            return Ok(result);
        }
        let hints = self.dictation_hints(ctx)?;
        if ctx.secure && !ctx.secure_may_use_host && stream.is_none() {
            // Private from the start: never sent anywhere.
            let mut result = self.dictate_here(audio, ctx, &hints, &sound)?;
            result.sound = Some(sound);
            result.timings.total_ms = started.elapsed().as_millis() as u64;
            self.record(&result, ctx, (seconds * 1000.0) as i64);
            return Ok(result);
        }
        let request = HostedRequest::new(ctx, &hints.vocabulary);
        let answer = match stream {
            Some(stream) => host.dictate_streamed(stream, audio, &request),
            None => host.dictate(audio, &request),
        };
        let host_ms = started.elapsed().as_millis() as u64;
        let mut result = match answer {
            Ok(answer) => {
                if !ctx.secure {
                    log::info!("cloud: answered in {host_ms} ms for {seconds:.1} s of audio, cleaned: {}", answer.cleaned);
                }
                let raw = sanitize(&answer.raw, &sound);
                let text = if answer.cleaned { Some(unstar_swears(&answer.text)) } else { None };
                let previous = self.cleaner.replace(CleanupModel::new(Box::new(HostCleaner { text, send: self.send_command })));
                // A stitched stream's raw text can read as clean; what the
                // host cleaned is still the text to type.
                let always = std::mem::replace(&mut self.always_model, answer.cleaned);
                self.host_answering = true;
                let result = self.clean(&raw, ctx);
                self.host_answering = false;
                self.always_model = always;
                self.cleaner = previous;
                let mut result = result?;
                result.timings.stt_ms = host_ms;
                result
            }
            Err(e) => {
                if !ctx.secure {
                    log::info!("cloud: dictating on this Mac instead after {host_ms} ms: {e}");
                }
                let mut result = self.dictate_here(audio, ctx, &hints, &sound)?;
                result.cloud_fallback = Some(e.code().into());
                result
            }
        };
        result.sound = Some(sound);
        result.timings.total_ms = started.elapsed().as_millis() as u64;
        self.record(&result, ctx, (seconds * 1000.0) as i64);
        Ok(result)
    }

    /// Transcribe and clean on this computer while set up for FnSpeak Cloud:
    /// the offline cleanup model if one is loaded, else the filter. Nothing
    /// goes to the host or to the cloud cleanup provider.
    fn dictate_here(
        &mut self,
        audio: &[f32],
        ctx: &DictationContext,
        hints: &SttHints,
        sound: &SoundCheck,
    ) -> Result<DictationResult, PipelineError> {
        let started = Instant::now();
        let (heard, no_speech) = self.transcribe(audio, hints);
        let raw = sanitize(&heard?, sound);
        let stt_ms = started.elapsed().as_millis() as u64;
        let mut result = self.clean_here(&raw, ctx)?;
        result.no_speech = no_speech;
        result.timings.stt_ms = stt_ms;
        Ok(result)
    }

    /// Start a dictation that's transcribed while it's recorded: feed it
    /// audio with `DictationSession::push` and end it with `finish`.
    pub fn begin_dictation(&self, ctx: &DictationContext) -> Result<DictationSession, PipelineError> {
        let hints = self.dictation_hints(ctx)?;
        let hosted = self.uses_host();
        let mut stream = None;
        // A password never goes to the host: no stream, no wake. The audio is
        // only collected, and done on this computer at the end.
        if let Some(host) = self.hosted.as_ref().filter(|_| hosted && (!ctx.secure || ctx.secure_may_use_host)) {
            host.wake();
            // Known in full at key down: the end frame carries the same.
            stream = Some(host.stream(&HostedRequest::new(ctx, &hints.vocabulary)));
        }
        // Only a cleaner that can be shared runs beside the session.
        let in_parts =
            self.clean_while_talking && !hosted && self.mode == CleanupMode::Local && self.cleaner.as_ref().is_some_and(|c| c.can_fork);
        Ok(DictationSession {
            hosted,
            stitch: in_parts.then(Stitch::default),
            stream,
            ctx: ctx.clone(),
            hints,
            audio: Vec::new(),
            cut: 0,
            scanned: 0,
            peak: 0.0,
            speech_from: None,
            quiet_from: None,
            committed: String::new(),
            ahead: None,
            last_heard: String::new(),
            tried_ahead: false,
            watch: Arc::default(),
            show_while_talking: self.show_while_talking,
            shown_upto: 0,
            force_after: 0,
            live_stt: Duration::ZERO,
            no_speech: None,
        })
    }

    /// Speech-to-text, the rule-based filter and high-confidence vocabulary
    /// fixes, but no cleanup model: meeting transcripts have to stay faithful
    /// to what was said. `context` is text to pick vocabulary hints from.
    /// Returns the raw and filtered transcripts.
    pub fn transcribe_verbatim(&mut self, audio: &[f32], context: &str) -> Result<(String, String), PipelineError> {
        let (raw, filtered, _) = self.transcribe_verbatim_timed(audio, context)?;
        Ok((raw, filtered))
    }

    /// [`transcribe_verbatim`](Self::transcribe_verbatim), plus when each
    /// word of the raw transcript starts if the speech engine can tell.
    /// The words are exactly the raw transcript's, or there are none.
    pub fn transcribe_verbatim_timed(&mut self, audio: &[f32], context: &str) -> Result<(String, String, Vec<TimedWord>), PipelineError> {
        let sound = sound_check(audio);
        if sound.silent() {
            return Ok((String::new(), String::new(), Vec::new()));
        }
        let read = self.vocab.read_transaction()?;
        let mut hints = self.speech_hints(context)?;
        // A meeting is other people talking, about anything. A contact the
        // meeting has nothing to do with only gives the speech model a name
        // to write that nobody said, so contacts are hinted only when the
        // meeting's own text (title, people invited, notes) mentions them.
        let context_lower = context.to_lowercase();
        let contacts = self.vocab.contact_terms()?;
        drop(read);
        hints.vocabulary.retain(|t| context_lower.contains(&t.to_lowercase()) || !contacts.iter().any(|c| c == t));
        let (heard, mut words) = self.stt.lock().unwrap_or_else(|e| e.into_inner()).transcribe_timed(audio, &hints)?;
        // As `sanitize` does to the text, or the two no longer match.
        words.iter_mut().for_each(|w| w.word = unstar_swears(&w.word));
        // The names the model may still echo are the ones it has ever been
        // shown, not only this turn's.
        let known: Vec<String> = hints.vocabulary.iter().cloned().chain(contacts).collect();
        let raw = sanitize(&heard, &sound);
        let mut words = if words_match(&raw, &words) { words } else { Vec::new() };
        let (raw, dropped) = strip_name_tag(&raw, &known);
        if dropped > 0 && !words.is_empty() {
            words.drain(..dropped.min(words.len()));
            if !words_match(&raw, &words) {
                words.clear();
            }
        }
        let filtered = self.filter_verbatim(&raw)?;
        Ok((raw, filtered, words))
    }

    fn transcribe(&self, audio: &[f32], hints: &SttHints) -> (Result<String, SttError>, Option<f32>) {
        let mut stt = self.stt.lock().unwrap_or_else(|e| e.into_inner());
        let heard = stt.transcribe(audio, hints);
        (heard, stt.last_no_speech())
    }

    fn continuing(
        &self,
        audio: &[f32],
        hints: &SttHints,
        preceding: &str,
        abort: Option<Abort>,
    ) -> (Result<String, SttError>, Option<f32>) {
        let mut stt = self.stt.lock().unwrap_or_else(|e| e.into_inner());
        stt.set_abort(abort);
        let heard = stt.transcribe_continuing(audio, hints, preceding);
        stt.set_abort(None);
        (heard, stt.last_no_speech())
    }

    /// The rule-based part of [`transcribe_verbatim`](Self::transcribe_verbatim)
    /// for text that's already transcribed: the filler filter and vocabulary
    /// fixes. For when a transcript is cut up after the fact.
    pub fn filter_verbatim(&self, raw: &str) -> Result<String, PipelineError> {
        if raw.is_empty() || self.mode == CleanupMode::Raw {
            return Ok(raw.to_string());
        }
        let filtered = filter(raw);
        let _read = self.vocab.read_transaction()?;
        let corrections = self.vocab.corrections()?;
        let filtered = pack_fix(&self.word_packs, &filtered, None, &self.user_vocab(&corrections)?);
        let suggestions = self.vocab.suggest(&filtered)?;
        Ok(apply_suggestions(&filtered, &suggestions, AUTO_APPLY_SCORE))
    }

    /// Terms for the speech engine: the user's vocabulary as ranked by
    /// `relevant_terms`, with word-pack names that are on screen slotted in
    /// after the user's own on-screen terms. Pack names nobody mentioned
    /// aren't sent: the user's vocabulary is a better use of the prompt.
    fn speech_hints(&self, context: &str) -> Result<SttHints, PipelineError> {
        let mut terms = self.vocab.relevant_terms(context, &[], VOCAB_PER_DICTATION)?;
        let on_screen = self.word_packs.terms_in(context);
        if !on_screen.is_empty() {
            let lower = context.to_lowercase();
            // relevant_terms lists the terms found in the context first.
            let mut at = terms.iter().take_while(|t| lower.contains(&t.to_lowercase())).count();
            for term in on_screen {
                if !terms.iter().any(|t| t.eq_ignore_ascii_case(&term)) {
                    terms.insert(at, term);
                    at += 1;
                }
            }
            terms.truncate(VOCAB_PER_DICTATION);
        }
        Ok(SttHints { vocabulary: terms })
    }

    /// What the user taught FnSpeak, which word packs defer to. Not read
    /// when no pack is on.
    fn user_vocab(&self, corrections: &[LearnedCorrection]) -> Result<UserVocab, PipelineError> {
        if self.word_packs.is_empty() {
            return Ok(UserVocab::default());
        }
        Ok(UserVocab { heard: corrections.iter().map(|c| c.heard.clone()).collect(), spellings: self.vocab.spellings()? })
    }

    /// Everything after speech-to-text. Also used by the benchmark to score
    /// transcripts that came from elsewhere.
    pub fn clean(&mut self, raw: &str, ctx: &DictationContext) -> Result<DictationResult, PipelineError> {
        // A password's words never go to a cleanup model elsewhere (FnSpeak
        // Cloud's or the user's own): the offline model or the rules only.
        // The host's own answer, already back, is the exception.
        if ctx.secure && self.mode == CleanupMode::Cloud && !self.host_answering {
            return self.clean_here(raw, ctx);
        }
        self.clean_capturing(raw, ctx, None)
    }

    /// `clean` with only what runs on this computer: the offline cleanup
    /// model if one is loaded, else the filter.
    fn clean_here(&mut self, raw: &str, ctx: &DictationContext) -> Result<DictationResult, PipelineError> {
        let offline = self.offline_cleaner.take();
        let fallback = if offline.is_some() { CleanupMode::Local } else { CleanupMode::FilterOnly };
        let mode = std::mem::replace(&mut self.mode, fallback);
        let remote = offline.map(|local| self.cleaner.replace(local));
        let result = self.clean_capturing(raw, ctx, None);
        self.mode = mode;
        if let Some(remote) = remote {
            self.offline_cleaner = std::mem::replace(&mut self.cleaner, remote);
        }
        result
    }

    fn clean_capturing(
        &mut self,
        raw: &str,
        ctx: &DictationContext,
        captured: Option<&mut Option<OwnedRequest>>,
    ) -> Result<DictationResult, PipelineError> {
        let started = Instant::now();
        let automatic_lists = self.automatic_lists.unwrap_or_else(style_rules::automatic_lists);
        let mut result = DictationResult {
            raw: raw.to_string(),
            filtered: String::new(),
            text: String::new(),
            insert: String::new(),
            delete_before: 0,
            press_enter: false,
            mode: self.mode,
            cleaner: None,
            fallback_reason: None,
            expanded_snippets: 0,
            skipped_cleanup: false,
            app_families: Vec::new(),
            cloud_fallback: None,
            timings: Timings::default(),
            sound: None,
            prompt_terms: None,
            no_speech: None,
        };
        if raw.trim().is_empty() {
            return Ok(result);
        }
        if self.mode == CleanupMode::Raw {
            result.filtered = raw.to_string();
            result.text = raw.to_string();
            result.insert = fit_to_cursor(&result.text, ctx);
            return Ok(result);
        }

        // Whisper's pause marks aren't meant to be typed, in a coding agent
        // as much as anywhere. The rule leaves code's own ellipses (`0...5`,
        // `...args`, `foo(...)`) alone. A chat message needs no stop at the end.
        let style = Some(ctx.style());
        let tidy = |text: &str| if style == Some(Style::Casual) { drop_pause_ellipses_casual(text) } else { drop_pause_ellipses(text) };
        // A pause with more said after it is where a false start sits, and
        // without the mark nothing else shows it: the model has to look.
        let paused = paused_mid_text(raw, ctx);
        // Words broken off at a dash: the model gets to look, and may drop
        // those words, and only those (see `broken_off_at_dashes`).
        let broken = broken_off_at_dashes(raw, ctx);
        let raw = &if style == Some(Style::Code) { raw.to_string() } else { crate::stt::drop_starred_text(raw) };
        let raw = &if style == Some(Style::Code) { raw.to_string() } else { crate::filter::drop_false_starts(raw) };
        let raw = &tidy(raw);
        // Nor are dashes, which the model would only copy.
        let raw = &without_dashes(raw, ctx);
        let raw = &if style == Some(Style::Code) { raw.to_string() } else { crate::filter::drop_restarted_phrases(raw) };
        // "scratch that", "new line" and friends at the end are instructions,
        // not text; the rest goes on as if they were never said.
        let (spoken, trailing) = split_trailing(raw, self.send_command);
        result.press_enter = trailing.press_enter;
        // A lone full stop is what Whisper writes for a press with no words in it.
        if spoken.chars().all(|c| c.is_whitespace() || matches!(c, '.' | '…' | ',' | '-')) {
            result.insert = trailing.breaks;
            return Ok(result);
        }

        // "$345" for "three forty-five": Whisper's, not the speaker's.
        let plain = crate::filter::clock_times(&filter(&spoken));
        // What this app expects: its misheard terms put right, then its
        // commands and symbols written the way it reads them. Done by rule,
        // so it holds with the cleanup model off.
        let profile = self.apps.resolve(ctx);
        result.app_families = profile.ids.clone();
        let applied = apps::rules::apply(&apply_corrections(&plain, &profile.heard), &profile, ctx);
        let filtered = applied.text;
        // Read one version of the vocabulary, without pinning the database
        // snapshot while waiting for the model.
        let read = self.vocab.read_transaction()?;
        let corrections = self.vocab.corrections()?;
        // Known names first, so the sound-alike matcher and the model see
        // "DoorDash", not "door dash". A command is left as the rules wrote it.
        let user = self.user_vocab(&corrections)?;
        let packed = if applied.verbatim { filtered.clone() } else { pack_fix(&self.word_packs, &filtered, style, &user) };
        let protected = relocate(&applied.protected, &filtered, &packed);
        let mut suggestions = self.vocab.suggest(&packed)?;
        // The family's terms are matched by sound like the user's own, which
        // win where both match.
        for s in self.apps.suggest(&profile, &packed) {
            if suggestions.iter().all(|o| s.end <= o.start || s.start >= o.end) {
                suggestions.push(s);
            }
        }
        // Nothing gets respelled inside what the rules wrote.
        suggestions.retain(|s| !protected.iter().any(|r| s.start < r.end && r.start < s.end));
        suggestions.sort_by_key(|s| s.start);
        result.filtered = apply_corrections(&apply_suggestions(&packed, &suggestions, AUTO_APPLY_SCORE), &corrections);
        result.text = result.filtered.clone();

        let wants_model = matches!(self.mode, CleanupMode::Local | CleanupMode::Cloud);
        // Already clean: the model would hand it back unchanged, a few
        // hundred milliseconds later.
        // If the filter took something out it can leave a stray comma behind
        // ("Can you, um, send" → "Can you, send"), which the model tidies.
        let untouched = plain.split_whitespace().eq(spoken.split_whitespace());
        // A command is typed as it stands: there is nothing in it to clean,
        // and a model can only get it wrong.
        // Words the user has swapped for a sound-alike before: the model
        // gets to say which one this sentence means.
        let sound_alikes = if wants_model && !applied.verbatim { self.vocab.sound_alikes_in(&packed)? } else { Vec::new() };
        let nothing_to_do = wants_model
            && (applied.verbatim
                || (!self.always_model
                    && untouched
                    && !paused
                    && broken.is_empty()
                    && sound_alikes.is_empty()
                    && !needs_model(&result.filtered, ctx.style(), &suggestions)));
        let model_inputs = if (self.cleaner.is_some() || captured.is_some()) && wants_model && !nothing_to_do && !filtered.is_empty() {
            let vocabulary = self.vocab.relevant_terms(&ctx.searchable(), &suggestions, VOCAB_PER_DICTATION)?;
            let swaps = allowed_swaps(&sound_alikes, &self.vocab.taught()?);
            Some((vocabulary, swaps))
        } else {
            None
        };
        let instruction_names = if applied.verbatim { None } else { self.vocab.spellings_in(crate::filter::INSTRUCTIONS).ok() };
        drop(read);

        // Snippet triggers the speaker said. The model must leave them
        // alone; they're swapped for their text at the very end.
        let active = self.active_snippets();
        let said = snippets::find(&result.filtered, &active);

        match (self.cleaner.as_mut(), model_inputs) {
            (Some(_), _) if nothing_to_do => result.skipped_cleanup = true,
            (cleaner, Some((mut vocabulary, swaps))) => {
                // Learned spellings in this dictation count as vocabulary, so
                // the guardrail accepts them and the model sees them.
                for c in corrections.iter().filter(|c| result.filtered.contains(c.corrected.as_str())) {
                    if !vocabulary.contains(&c.corrected) {
                        vocabulary.push(c.corrected.clone());
                    }
                }
                for m in &said {
                    let phrase = result.filtered[m.start..m.end].to_string();
                    if !vocabulary.contains(&phrase) {
                        vocabulary.push(phrase);
                    }
                }
                for term in self.word_packs.terms_in(&result.filtered) {
                    if !vocabulary.contains(&term) {
                        vocabulary.push(term);
                    }
                }
                let req = CleanupRequest {
                    transcript: &packed,
                    context: ctx,
                    vocabulary: &vocabulary,
                    suggestions: &suggestions,
                    hints: &profile.hints,
                    sound_alikes: &sound_alikes,
                };
                if let Some(captured) = captured {
                    *captured = Some(OwnedRequest::of(&req, swaps, paused, broken));
                    return Ok(result);
                }
                let cleaner = cleaner.expect("model inputs require a cleaner or a capture");
                // The model's dashes go before its answer is checked against
                // the transcript, which has none.
                let cleaned = cleaner
                    .clean(&req)
                    .map(|out| without_dashes(&out, ctx))
                    .and_then(|out| guardrail_after_breaks(&packed, &out, &vocabulary, &swaps, paused, &broken).map(|_| out));
                match cleaned {
                    Ok(text) => {
                        // Again on the model's output: it works from the
                        // unfixed transcript and may keep what was misheard.
                        let text = trim_expanded_terms(&packed, &tidy(&text), &vocabulary);
                        let text = restore_capitals(&text, &suggestions);
                        let text = apply_corrections(&pack_fix(&self.word_packs, &text, style, &user), &corrections);
                        if snippets::find(&text, &active).len() < said.len() {
                            // The filtered text still has every trigger.
                            result.fallback_reason = Some("cleanup changed a snippet trigger".into());
                        } else {
                            result.text = text;
                            result.cleaner = Some(cleaner.name());
                            // The model, or the host, lays out lists whatever
                            // the setting says.
                            if !automatic_lists {
                                let flat = style_rules::unlist(&result.text, &result.filtered);
                                if snippets::find(&flat, &active).len() == snippets::find(&result.text, &active).len() {
                                    result.text = flat;
                                }
                            }
                        }
                    }
                    Err(e) => result.fallback_reason = Some(e.to_string()),
                }
            }
            (None, _) if wants_model => result.fallback_reason = Some("no cleanup model configured".into()),
            _ => {}
        }

        result.timings.cleanup_ms = started.elapsed().as_millis() as u64;
        // Last, on whatever text won: the recognizer's breath-length
        // sentences joined. Not in code or notes, not in a command, and not
        // if it would touch a snippet trigger.
        if !applied.verbatim && !matches!(style, Some(Style::Code | Style::Notes)) {
            let joined = join_conjunction_sentences(&result.text);
            if snippets::find(&joined, &active).len() == snippets::find(&result.text, &active).len() {
                result.text = joined;
            }
        }
        // Then the style's layout: greetings, bullets, a chat message's
        // stop. Same conditions. Like the app rules it's off when app
        // knowledge is, unless the user picked the style.
        if !applied.verbatim && (self.apps.enabled || ctx.style.is_some()) {
            let styled = style_rules::apply_with(&result.text, ctx.style(), ctx, automatic_lists);
            if snippets::find(&styled, &active).len() == snippets::find(&result.text, &active).len() {
                result.text = styled;
            }
        }
        // Last of all, so nothing after it can bring one back: no dash is
        // typed, whichever step wrote it. Snippet text goes in as saved.
        if !applied.verbatim {
            let plain = without_dashes(&result.text, ctx);
            if snippets::find(&plain, &active).len() == snippets::find(&result.text, &active).len() {
                result.text = plain;
            }
        }
        // Then no sentence ends before a word in lower case, the
        // recognizer's, the model's or a rule's (see `without_stray_stops`).
        if !applied.verbatim {
            let mended = without_stray_stops(&result.text, ctx);
            if snippets::find(&mended, &active).len() == snippets::find(&result.text, &active).len() {
                result.text = mended;
            }
        }
        if !applied.verbatim {
            let is_name =
                |w: &str| profile.vocabulary.iter().any(|t| t == w) || instruction_names.as_ref().is_none_or(|names| names.contains(w));
            let lowered = crate::filter::lower_instructions(&result.text, is_name);
            if snippets::find(&lowered, &active).len() == snippets::find(&result.text, &active).len() {
                result.text = lowered;
            }
        }
        let (expanded, ranges) = snippets::expand(&result.text, &active);
        result.expanded_snippets = ranges.len() as u32;
        // Snippet text is inserted as saved, capital letter included.
        let starts_with_snippet = ranges.first().is_some_and(|r| r.start == 0);
        let fitted = crate::cursor::fit_dictation(&expanded, &trailing.breaks, &result.raw, ctx, !starts_with_snippet);
        (result.insert, result.delete_before) = (fitted.insert, fitted.delete_before as u32);
        Ok(result)
    }

    /// The last step of `clean` on its own: snippet triggers in `text`
    /// swapped for their text, and the result fitted to the cursor. For a
    /// shell that puts rules of its own between cleanup and insertion.
    /// `raw` is the recognizer's transcript, or "" if the shell doesn't
    /// have it. Returns the fitted text and the triggers that were
    /// expanded, in order.
    pub fn expand_and_fit(&self, text: &str, raw: &str, ctx: &DictationContext) -> (crate::cursor::Fitted, Vec<String>) {
        let active = self.active_snippets();
        let triggers = snippets::find(text, &active).iter().map(|m| active[m.snippet].trigger.clone()).collect();
        let (expanded, ranges) = snippets::expand(text, &active);
        let starts_with_snippet = ranges.first().is_some_and(|r| r.start == 0);
        (crate::cursor::fit_dictation(&expanded, "", raw, ctx, !starts_with_snippet), triggers)
    }

    /// What `clean` would ask the cleanup model for this text, without
    /// asking it: the request, or the text as it stands when the model
    /// would be left out.
    fn capture(&mut self, raw: &str, ctx: &DictationContext) -> Result<Captured, PipelineError> {
        let mut request = None;
        let result = self.clean_capturing(raw, ctx, Some(&mut request))?;
        Ok(match request {
            Some(request) => Captured::Model(Box::new(request)),
            None => Captured::Plain(result.filtered),
        })
    }

    fn active_snippets(&self) -> Vec<snippets::Snippet> {
        self.snippets()
            .and_then(|store| store.active().map_err(|e| log::warn!("couldn't read snippet triggers: {e}")).ok())
            .unwrap_or_default()
    }

    fn record(&mut self, result: &DictationResult, ctx: &DictationContext, duration_ms: i64) {
        // A password, or near one: typed, never kept.
        if result.text.is_empty() || ctx.secure {
            return;
        }
        // Bookkeeping must never fail a dictation.
        let _ = self.vocab.record_usage(&result.text);
        if let Some(history) = self.history() {
            let mode = serde_json::to_value(result.mode).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
            if let Err(e) = history.save(now(), &ctx.app_id, &result.raw, &result.text, &mode, duration_ms) {
                log::warn!("couldn't save dictation history: {e}");
            }
        }
    }
}

fn reopen_store<T>(store: &Arc<Mutex<T>>, name: &str, reopen: impl FnOnce(&T) -> rusqlite::Result<T>) -> Arc<Mutex<T>> {
    match reopen(&store.lock().unwrap_or_else(|e| e.into_inner())) {
        Ok(opened) => Arc::new(Mutex::new(opened)),
        Err(e) => {
            log::warn!("couldn't reopen {name} for dictation, using the original connection: {e}");
            store.clone()
        }
    }
}

/// A dictation transcribed while it's being recorded. At each pause the audio
/// so far is transcribed ahead of time, so if the speaker lets go there the
/// text is already done. A long dictation is also split at its longer pauses,
/// so on release only the last stretch is left. Audio is only ever cut inside
/// a pause, never mid-word; with cleaning while talking on, a long run with
/// no pause at all is cut at a gap between words.
pub struct DictationSession {
    /// Going to FnSpeak Cloud: the audio is only collected, and streamed
    /// to the host as it comes if the host takes that; otherwise sent as
    /// one clip when the dictation finishes.
    hosted: bool,
    /// Cleaning up finished sentences while the speaker talks, when on.
    stitch: Option<Stitch>,
    /// The stream to the host. Dropped unfinished, it cancels the
    /// dictation there.
    stream: Option<HostedStream>,
    ctx: DictationContext,
    hints: SttHints,
    audio: Vec<f32>,
    /// Start of the audio not transcribed yet.
    cut: usize,
    /// How far pause detection has looked.
    scanned: usize,
    /// The loudest frame so far, which sets what counts as quiet.
    peak: f32,
    /// First loud frame since `cut`.
    speech_from: Option<usize>,
    /// Start of the quiet run after that speech, if we're in one.
    quiet_from: Option<usize>,
    /// What's been transcribed so far, up to `cut`.
    committed: String,
    /// A transcript of the audio from `cut` to the current pause. Dropped as
    /// soon as the speaker says more.
    ahead: Option<Ahead>,
    /// The last early transcript, kept for showing after `ahead` is dropped
    /// because the speaker carried on. Cleared once its words are settled.
    last_heard: String,
    /// The current pause has had its go at `ahead`, whether or not it worked.
    tried_ahead: bool,
    /// No forced split before this far into the audio (after one failed).
    force_after: usize,
    /// Listens to the audio as it's recorded, ahead of `push`, so a pass
    /// can stop when the speaker carries on.
    watch: Arc<SpeechWatch>,
    /// Transcribe for the pill during speech with no pause in it; see
    /// [`Pipeline::show_while_talking`].
    show_while_talking: bool,
    /// Where the latest pass of any kind stopped in the audio, which spaces
    /// out the passes for show.
    shown_upto: usize,
    live_stt: Duration,
    /// The highest no-speech reading from the speech engine so far.
    no_speech: Option<f32>,
}

struct Ahead {
    /// Where in the audio the transcript stops, inside the pause.
    end: usize,
    text: String,
}

/// What a dictation has heard so far, for showing while the speaker talks.
/// Rule-filtered, never cleaned by a model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveText {
    /// Settled: these words won't be transcribed again.
    pub settled: String,
    /// Transcribed at the latest pause, and redone if the speaker carries on.
    pub pending: String,
}

/// Hears a dictation's audio on the thread that records it, before `push`
/// does on the engine's. `push` blocks while a pass runs, and the audio
/// that arrives meanwhile is what says whether the pass is still wanted.
#[derive(Default)]
pub struct SpeechWatch {
    /// End of the last loud frame heard, in samples from the start of the
    /// recording: the same place in the audio `push` gets.
    loud_until: AtomicUsize,
    /// End of all the audio heard, loud or not.
    heard_until: AtomicUsize,
    /// `push`'s loudest frame so far (f32 bits), which sets what's loud.
    peak: AtomicU32,
    /// The key came up: the recording is over.
    let_go: AtomicBool,
    /// What the shell last said about passwords (`Privacy`, as a number):
    /// it can come at any time, without waiting for the session.
    privacy: AtomicU8,
}

/// What the shell decided about a running dictation and passwords, after it
/// began (see `SpeechWatch::set_privacy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Privacy {
    /// Not near a password after all: kept as usual.
    Ordinary = 1,
    /// Kept nowhere, but may still go to the host (marked private): only
    /// suspected, and nothing here can transcribe it.
    PrivateMayUseHost = 2,
    /// Kept nowhere and never sent anywhere.
    Private = 3,
}

impl SpeechWatch {
    /// Say what the dictation is, privacy-wise. Cheap, from any thread; the
    /// session acts on it at its next piece of audio, or at the end. A
    /// stream to the host is dropped as soon as it's private.
    pub fn set_privacy(&self, privacy: Privacy) {
        self.privacy.store(privacy as u8, Ordering::SeqCst);
    }

    pub fn privacy(&self) -> Option<Privacy> {
        match self.privacy.load(Ordering::SeqCst) {
            1 => Some(Privacy::Ordinary),
            2 => Some(Privacy::PrivateMayUseHost),
            3 => Some(Privacy::Private),
            _ => None,
        }
    }

    /// Listen to a piece of the recording that starts `at` samples in.
    /// Cheap; call it from any thread, before the piece goes to `push`. A
    /// piece it never hears only means a pass that isn't stopped early.
    pub fn hear(&self, at: usize, audio: &[f32]) {
        let start = at;
        let peak = f32::from_bits(self.peak.load(Ordering::SeqCst));
        let loud = (peak / 10.0).clamp(PAUSE_RMS_FLOOR, PAUSE_RMS);
        let last = audio.chunks(FRAME_SAMPLES).enumerate().rev().find(|(_, f)| rms(f) >= loud).map(|(i, f)| i * FRAME_SAMPLES + f.len());
        if let Some(end) = last {
            self.loud_until.fetch_max(start + end, Ordering::SeqCst);
        }
        self.heard_until.fetch_max(start + audio.len(), Ordering::SeqCst);
    }

    /// The key came up. Call it from any thread, before finishing the
    /// session: a pass that's only for show stops, so it doesn't hold up
    /// the one that makes the text.
    pub fn let_go(&self) {
        self.let_go.store(true, Ordering::SeqCst);
    }

    /// Speech was heard past the first `upto` samples.
    fn spoke_after(&self, upto: usize) -> bool {
        self.loud_until.load(Ordering::SeqCst) > upto
    }

    /// Every piece heard so far has reached `push`, which has `len`
    /// samples, and nothing more is queued. False when the recorder isn't
    /// telling the watch what it hears, or started before the session did:
    /// then nothing can stop a pass early either.
    fn caught_up(&self, len: usize) -> bool {
        self.heard_until.load(Ordering::SeqCst) == len
    }

    /// The engine is about to be wanted for something that counts: the key
    /// came up, or the speaker has gone quiet long enough for a pass at a
    /// pause.
    fn wanted(&self) -> bool {
        let loud = self.loud_until.load(Ordering::SeqCst);
        self.let_go.load(Ordering::SeqCst) || (loud > 0 && self.heard_until.load(Ordering::SeqCst) >= loud + AHEAD_SAMPLES)
    }
}

impl DictationSession {
    /// Keep nothing of this dictation (see `DictationContext::secure`),
    /// once it turns out to be near a password after it started.
    pub fn keep_private(&mut self) {
        self.watch.set_privacy(Privacy::Private);
        self.apply_privacy();
    }

    /// Act on what the shell last said: the context that decides history
    /// and where it goes, and no more audio to the host once it's private.
    pub fn apply_privacy(&mut self) {
        match self.watch.privacy() {
            None => return,
            Some(Privacy::Ordinary) => {
                self.ctx.secure = false;
                self.ctx.secure_may_use_host = false;
            }
            Some(Privacy::PrivateMayUseHost) => {
                // Known private earlier stays known.
                self.ctx.secure_may_use_host = !self.ctx.secure || self.ctx.secure_may_use_host;
                self.ctx.secure = true;
            }
            Some(Privacy::Private) => {
                self.ctx.secure = true;
                self.ctx.secure_may_use_host = false;
            }
        }
        if self.ctx.secure {
            // Dropped unfinished, it's cancelled on the host. Whatever may
            // still go there goes whole at the end, marked private.
            self.stream = None;
        }
    }

    /// Add 16 kHz mono samples. Transcribes the audio since the last cut when
    /// they complete a pause, so call it off the main thread.
    pub fn push(&mut self, pipeline: &mut Pipeline, audio: &[f32]) -> Result<(), PipelineError> {
        self.apply_privacy();
        self.audio.extend_from_slice(audio);
        if self.hosted {
            if let Some(stream) = &self.stream {
                stream.push(audio);
            }
            return Ok(());
        }
        // A pass is only started once everything already here has been
        // looked at: if the speaker carries on later in the same piece,
        // the pause is over and the pass would be thrown away.
        let mut pass_to = None;
        while self.scanned + FRAME_SAMPLES <= self.audio.len() {
            let at = self.scanned;
            self.scanned += FRAME_SAMPLES;
            let level = rms(&self.audio[at..self.scanned]);
            self.peak = self.peak.max(level);
            if level >= (self.peak / 10.0).clamp(PAUSE_RMS_FLOOR, PAUSE_RMS) {
                self.speech_from.get_or_insert(at);
                self.quiet_from = None;
                // More speech: whatever was transcribed ahead is out of date.
                self.ahead = None;
                self.tried_ahead = false;
                pass_to = None;
                continue;
            }
            let Some(speech_from) = self.speech_from else { continue };
            let quiet_from = *self.quiet_from.get_or_insert(at);
            let (quiet, speech) = (self.scanned - quiet_from, quiet_from - speech_from);
            if speech < MIN_CHUNK_SAMPLES {
                continue;
            }
            if !self.tried_ahead && quiet >= AHEAD_SAMPLES {
                self.tried_ahead = true;
                pass_to = Some(quiet_from);
            }
            self.commit_if_long_enough(pipeline);
        }
        self.watch.peak.store(self.peak.to_bits(), Ordering::SeqCst);
        if let Some(quiet_from) = pass_to {
            // Still the same pause: anything loud since would have cleared it.
            let end = quiet_from + (self.scanned - quiet_from).min(AHEAD_CUT_SAMPLES);
            self.transcribe_ahead(pipeline, end)?;
            self.commit_if_long_enough(pipeline);
        } else if self.stitch.is_some()
            && self.ahead.is_none()
            && self.scanned - self.cut >= FORCE_SAMPLES
            && self.scanned >= self.force_after
        {
            self.force_split(pipeline)?;
        } else if self.show_due() {
            self.transcribe_for_show(pipeline);
        }
        Ok(())
    }

    /// Time for a pass for show: showing is on, the speaker has talked for
    /// a while since the last pass without a pause, and nothing that counts
    /// wants the engine. Only when the watch has heard exactly what `push`
    /// has: behind the recording, the words would be out of date by the
    /// time they showed and the queued audio may hold the pause that needs
    /// the engine; and with a watch that isn't hearing (the session started
    /// late, or a shell that doesn't feed it) nothing could stop the pass.
    fn show_due(&self) -> bool {
        let Some(speech_from) = self.speech_from.filter(|_| self.show_while_talking && self.ahead.is_none()) else { return false };
        let pausing = self.quiet_from.is_some_and(|q| self.scanned - q >= SHOW_QUIET_SAMPLES);
        let since = speech_from.max(self.shown_upto);
        !pausing
            && self.scanned >= since + SHOW_EVERY_SAMPLES
            && self.scanned - self.cut <= SHOW_MAX_SAMPLES
            && self.watch.caught_up(self.audio.len())
            && !self.watch.wanted()
    }

    /// Transcribe from the last cut to the newest audio, for showing only.
    /// The cut can land mid-word, so the result is never settled or used
    /// as the transcript, and its last word isn't shown. Stops as soon as
    /// the key comes up or a pause is heard. A failure only means nothing
    /// new to show.
    fn transcribe_for_show(&mut self, pipeline: &mut Pipeline) {
        // The quietest frame of the newest few hundred ms, a gap between
        // words if there is one. Frames start at multiples of their length.
        let first = self.scanned.saturating_sub(SHOW_CUT_SEARCH_SAMPLES).max(self.cut).div_ceil(FRAME_SAMPLES) * FRAME_SAMPLES;
        let level = |at: &usize| rms(&self.audio[*at..at + FRAME_SAMPLES]);
        let quietest = (first..=self.scanned - FRAME_SAMPLES).step_by(FRAME_SAMPLES).min_by(|a, b| level(a).total_cmp(&level(b)));
        let end = quietest.map_or(self.scanned, |at| at + FRAME_SAMPLES / 2);
        // Spaced from here whether it works or not.
        self.shown_upto = end;
        let chunk = &self.audio[self.cut..end];
        let sound = sound_check(chunk);
        if sound.silent() {
            return;
        }
        let watch = Arc::clone(&self.watch);
        let started = Instant::now();
        let (heard, _) = pipeline.continuing(chunk, &self.hints, &self.committed, Some(Arc::new(move || watch.wanted())));
        log::debug!("live: pass for show on {:.1} s took {} ms", seconds(chunk), started.elapsed().as_millis());
        if self.watch.wanted() {
            // Stopped, or done too late to matter.
            return;
        }
        let Ok(heard) = heard else { return };
        let shown = without_last_word(&without_echo(&sanitize(&heard, &sound), &self.committed));
        if !shown.is_empty() {
            self.last_heard = shown;
        }
    }

    /// Settle on `ahead` once the chunk has enough speech and a long enough
    /// pause after it.
    fn commit_if_long_enough(&mut self, pipeline: &mut Pipeline) {
        let (Some(speech_from), Some(quiet_from)) = (self.speech_from, self.quiet_from) else { return };
        let (quiet, speech) = (self.scanned - quiet_from, quiet_from - speech_from);
        let long_enough = speech >= MAX_CHUNK_SAMPLES || (speech >= CHUNK_SAMPLES && quiet >= CHUNK_PAUSE_SAMPLES);
        if long_enough {
            if let Some(piece) = self.commit() {
                self.settle(pipeline, &piece, quiet >= CHUNK_PAUSE_SAMPLES);
            }
        }
    }

    /// Cut a long run of speech with no pause in it at its quietest moment,
    /// and transcribe up to there now. Only a gap between words will do (a
    /// frame near the quiet level): with none yet it waits for one. The cut
    /// is mid-sentence as often as not, so what it gives is never cleaned on
    /// its own.
    fn force_split(&mut self, pipeline: &mut Pipeline) -> Result<(), PipelineError> {
        let first = (self.cut + FORCE_SEARCH_FROM).div_ceil(FRAME_SAMPLES) * FRAME_SAMPLES;
        let level = |at: &usize| rms(&self.audio[*at..at + FRAME_SAMPLES]);
        let quietest =
            (first..self.scanned.saturating_sub(FRAME_SAMPLES)).step_by(FRAME_SAMPLES).min_by(|a, b| level(a).total_cmp(&level(b)));
        let gap = 2.0 * (self.peak / 10.0).clamp(PAUSE_RMS_FLOOR, PAUSE_RMS);
        let Some(quietest) = quietest.filter(|at| level(at) < gap) else { return Ok(()) };
        let split = quietest + FRAME_SAMPLES / 2;
        let chunk = &self.audio[self.cut..split];
        let sound = sound_check(chunk);
        let mut text = String::new();
        if !sound.silent() {
            let started = Instant::now();
            let (heard, reading) = pipeline.continuing(chunk, &self.hints, &self.committed, None);
            self.live_stt += started.elapsed();
            self.note_no_speech(reading);
            match heard {
                Ok(heard) => text = without_echo(&sanitize(&heard, &sound), &self.committed),
                Err(e) => {
                    // Not again for a while; `finish` has the audio either way.
                    self.force_after = self.scanned + FORCE_SAMPLES - FORCE_SEARCH_FROM;
                    return Err(e.into());
                }
            }
        }
        join(&mut self.committed, &text);
        self.cut = split;
        self.shown_upto = split;
        // What was shown came from the audio just settled.
        self.last_heard.clear();
        // Still mid-speech, unless there was nothing to hear.
        self.speech_from = (!sound.silent()).then_some(split);
        self.quiet_from = None;
        self.tried_ahead = false;
        self.settle(pipeline, &text, false);
        Ok(())
    }

    /// A piece of the dictation was just settled. With cleaning up while
    /// talking on, close the sentences it finished and start cleaning them.
    fn settle(&mut self, pipeline: &mut Pipeline, piece: &str, paused: bool) {
        let Some(stitch) = self.stitch.as_mut() else { return };
        if stitch.whole || piece.trim().is_empty() {
            return;
        }
        let open_after = |stitch: &Stitch, committed: &str| -> Option<usize> {
            let closed = stitch.parts.last().map_or("", |p| p.upto.as_str());
            committed.starts_with(closed).then_some(closed.len())
        };
        // A piece in lower case carries on the sentence before it, which
        // wasn't finished after all: it's cleaned again with this one.
        if carries_on(piece) {
            let reopen = match open_after(stitch, &self.committed) {
                Some(at) => self.committed[at..].trim() == piece.trim(),
                None => true,
            };
            if reopen {
                stitch.parts.pop();
            }
        }
        let Some(at) = open_after(stitch, &self.committed) else {
            stitch.whole = true;
            return;
        };
        let (closed, open) = (&self.committed[..at], self.committed[at..].trim());
        // A correction may reach back into a part already cleaned: only a
        // model that sees all of it can make it.
        if !stitch.parts.is_empty() && reaches_back(closed, open) {
            stitch.whole = true;
            return;
        }
        if !(paused && ends_sentence(piece)) {
            return;
        }
        let ctx = with_text_before(&self.ctx, &filter(closed));
        match start_part(pipeline, open, &ctx) {
            Some(job) => stitch.parts.push(Part { upto: self.committed.clone(), job }),
            None => stitch.whole = true,
        }
    }

    /// Hears the recording ahead of `push`; see [`SpeechWatch`].
    pub fn watch(&self) -> Arc<SpeechWatch> {
        Arc::clone(&self.watch)
    }

    /// The words heard so far, for showing while the speaker talks.
    pub fn live_text(&self) -> LiveText {
        // No dashes either, as in what's typed, and no stop added at the
        // end, which may still carry on.
        let keeps = keeps_dashes(&self.ctx);
        let shown = |text: &str| {
            if text.trim().is_empty() {
                String::new()
            } else {
                let text = filter(&drop_pause_ellipses(text));
                if keeps {
                    text
                } else {
                    drop_dashes_casual(&text)
                }
            }
        };
        // With `ahead` dropped (more was said), the last early transcript is
        // still what was heard; showing nothing would blank the pill.
        let heard = self.ahead.as_ref().map(|a| a.text.as_str()).filter(|t| !t.trim().is_empty()).unwrap_or(&self.last_heard);
        LiveText { settled: self.settled_text(&shown), pending: shown(heard) }
    }

    /// Settled text for showing: parts already cleaned as the model wrote
    /// them, the rest filtered.
    fn settled_text(&self, shown: &dyn Fn(&str) -> String) -> String {
        let Some(stitch) = self.stitch.as_ref().filter(|s| !s.parts.is_empty()) else { return shown(&self.committed) };
        let mut pieces = Vec::new();
        let mut from = 0;
        for part in &stitch.parts {
            let Some(raw) = part.upto.get(from..).filter(|_| self.committed.starts_with(&part.upto)) else { return shown(&self.committed) };
            pieces.push(match part.job.peek() {
                Some(Ok(text)) => text,
                _ => shown(raw),
            });
            from = part.upto.len();
        }
        pieces.push(shown(&self.committed[from..]));
        pieces.retain(|p| !p.trim().is_empty());
        pieces.join(" ")
    }

    /// Text transcribed and settled so far, before cleanup.
    pub fn committed(&self) -> &str {
        &self.committed
    }

    /// Transcribe what's left and run the result through the rest of the
    /// pipeline, exactly as `Pipeline::dictate` does.
    pub fn finish(mut self, pipeline: &mut Pipeline) -> Result<DictationResult, PipelineError> {
        self.apply_privacy();
        if self.hosted {
            // Nothing was transcribed along the way. Goes through the host
            // if the pipeline still uses one, otherwise here (and the
            // stream is cancelled).
            if pipeline.uses_host() {
                return pipeline.dictate_hosted(&self.audio, &self.ctx, self.stream.take());
            }
            self.stream = None;
            return pipeline.dictate(&self.audio, &self.ctx);
        }
        let started = Instant::now();
        // Nothing was said after the pause `ahead` was made in, so it covers
        // everything; otherwise the rest still has to be transcribed.
        // Whispered words can sit under the pause line and still be speech:
        // only if nothing audible came after it does `ahead` cover it all.
        if self.ahead.as_ref().is_some_and(|a| !sound_check(&self.audio[a.end..]).silent()) {
            self.ahead = None;
        }
        let done_ahead = self.ahead.is_some();
        self.commit();
        let tail = &self.audio[self.cut..];
        let mut raw = self.committed.clone();
        let tail_sound = sound_check(tail);
        if !done_ahead && !tail_sound.silent() {
            let (text, reading) = pipeline.continuing(tail, &self.hints, &raw, None);
            let text = text?;
            self.note_no_speech(reading);
            let heard = without_echo(&sanitize(&text, &tail_sound), &raw);
            join(&mut raw, &heard);
        }
        let stt_ms = started.elapsed().as_millis() as u64;

        let in_parts = match self.stitch.take() {
            Some(stitch) if !stitch.whole && !stitch.parts.is_empty() => clean_in_parts(pipeline, stitch, &raw, &self.ctx)?,
            _ => None,
        };
        let mut result = match in_parts {
            Some(result) => result,
            None => pipeline.clean(&raw, &self.ctx)?,
        };
        result.sound = Some(sound_check(&self.audio));
        result.prompt_terms = Some(self.hints.vocabulary.len());
        result.no_speech = self.no_speech;
        result.timings.stt_ms = stt_ms;
        result.timings.stt_live_ms = self.live_stt.as_millis() as u64;
        result.timings.total_ms = started.elapsed().as_millis() as u64;
        pipeline.record(&result, &self.ctx, (seconds(&self.audio) * 1000.0) as i64);
        Ok(result)
    }

    /// Transcribe the audio from the last cut up to `end`, without settling
    /// on it yet.
    fn transcribe_ahead(&mut self, pipeline: &mut Pipeline, end: usize) -> Result<(), PipelineError> {
        let chunk = &self.audio[self.cut..end];
        let sound = sound_check(chunk);
        if sound.silent() {
            self.ahead = Some(Ahead { end, text: String::new() });
            return Ok(());
        }
        let started = Instant::now();
        // Everything pushed so far has been looked at and ends in quiet.
        // Speech the watch hears past it means the pass is out of date.
        // Under ten seconds of speech the pass is only any use if the
        // speaker stops here, so it's dropped the moment they carry on.
        // Past that it's what settles the chunk once the pause is long
        // enough, and speech after that pause doesn't make it stale.
        let speech = self.quiet_from.zip(self.speech_from).map_or(0, |(q, s)| q - s);
        let may_stop = speech < CHUNK_SAMPLES;
        let (watch, upto) = (Arc::clone(&self.watch), self.audio.len());
        if may_stop && watch.spoke_after(upto) {
            // The recorder has already heard the speaker carry on, in audio
            // still on its way here.
            self.tried_ahead = false;
            return Ok(());
        }
        let abort = may_stop.then(|| -> Abort { Arc::new(move || watch.spoke_after(upto)) });
        let (text, reading) = pipeline.continuing(chunk, &self.hints, &self.committed, abort);
        self.live_stt += started.elapsed();
        if may_stop && self.watch.spoke_after(upto) {
            // Stopped, or finished too late to matter: the pause can have
            // another go once `push` has caught up with the audio.
            self.tried_ahead = false;
            return Ok(());
        }
        self.note_no_speech(reading);
        // On failure nothing is kept, and `finish` tries the audio again.
        let text = without_echo(&sanitize(&text?, &sound), &self.committed);
        if !text.trim().is_empty() {
            self.last_heard.clone_from(&text);
        }
        self.shown_upto = end;
        self.ahead = Some(Ahead { end, text });
        Ok(())
    }

    fn note_no_speech(&mut self, reading: Option<f32>) {
        if let Some(reading) = reading {
            self.no_speech = Some(self.no_speech.map_or(reading, |n| n.max(reading)));
        }
    }

    /// Settle on what was transcribed ahead: the next chunk starts after it.
    /// Returns the piece that was added.
    fn commit(&mut self) -> Option<String> {
        let ahead = self.ahead.take()?;
        self.last_heard.clear();
        join(&mut self.committed, &ahead.text);
        self.cut = ahead.end;
        self.speech_from = None;
        self.quiet_from = None;
        self.tried_ahead = false;
        Some(ahead.text)
    }
}

/// `text` without its last word, and the comma or the like it leaves
/// hanging. Empty for a single word.
fn without_last_word(text: &str) -> String {
    let Some((rest, _)) = text.trim_end().rsplit_once(char::is_whitespace) else { return String::new() };
    rest.trim_end().trim_end_matches([',', ';', ':', '-', '\u{2013}', '\u{2014}']).trim_end().to_string()
}

/// A dictation being cleaned up in parts while it's spoken.
#[derive(Default)]
struct Stitch {
    /// Finished sentences, closed at long pauses, in order.
    parts: Vec<Part>,
    /// Release has to clean the whole dictation at once, as with this off:
    /// a correction came after the first part, or a part couldn't be
    /// started.
    whole: bool,
}

struct Part {
    /// The session's `committed` text when this part was closed: every
    /// part so far, this one last.
    upto: String,
    /// The cleanup model's text for this part alone.
    job: Job,
}

/// A part's cleaned text once it's ready, and the signal that it is.
type JobSlot = (Mutex<Option<Result<String, String>>>, Condvar);

/// A part being cleaned on another thread.
#[derive(Clone, Default)]
struct Job(Arc<JobSlot>);

impl Job {
    fn ready(result: Result<String, String>) -> Job {
        let job = Job::default();
        job.set(result);
        job
    }

    fn spawn(model: &CleanupModel, request: OwnedRequest, model_user: Arc<()>) -> Option<Job> {
        let mut cleaner = model.fork()?;
        // The fork is a client of the original model's server.
        let model = model.clone();
        let job = Job::default();
        let slot = job.clone();
        std::thread::spawn(move || {
            // Whatever happens the slot is filled, or release would wait forever.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_model(cleaner.as_mut(), &request)))
                .unwrap_or_else(|_| Err(CleanupError::Request("cleanup stopped".into())));
            drop(cleaner);
            drop(model);
            drop(model_user);
            slot.set(result.map_err(|e| e.to_string()));
        });
        Some(job)
    }

    fn set(&self, result: Result<String, String>) {
        let (slot, ready) = &*self.0;
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        ready.notify_all();
    }

    fn peek(&self) -> Option<Result<String, String>> {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn wait(&self) -> Result<String, String> {
        let (slot, ready) = &*self.0;
        let mut done = slot.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(result) = done.as_ref() {
                return result.clone();
            }
            done = ready.wait(done).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// A `CleanupRequest` that owns its parts, to send to another thread.
struct OwnedRequest {
    transcript: String,
    context: DictationContext,
    vocabulary: Vec<String>,
    suggestions: Vec<Suggestion>,
    hints: Vec<String>,
    sound_alikes: Vec<(String, String)>,
    /// Words the guardrail lets the model swap (see `allowed_swaps`).
    swaps: Vec<(String, String)>,
    /// A pause mid-text: the guardrail lets a false start go.
    restarted: bool,
    /// Words broken off at a dash, which the guardrail lets go.
    broken_off: Vec<String>,
}

impl OwnedRequest {
    fn of(req: &CleanupRequest<'_>, swaps: Vec<(String, String)>, restarted: bool, broken_off: Vec<String>) -> Self {
        OwnedRequest {
            transcript: req.transcript.to_string(),
            context: req.context.clone(),
            vocabulary: req.vocabulary.to_vec(),
            suggestions: req.suggestions.to_vec(),
            hints: req.hints.to_vec(),
            sound_alikes: req.sound_alikes.to_vec(),
            swaps,
            restarted,
            broken_off,
        }
    }

    fn request(&self) -> CleanupRequest<'_> {
        CleanupRequest {
            transcript: &self.transcript,
            context: &self.context,
            vocabulary: &self.vocabulary,
            suggestions: &self.suggestions,
            hints: &self.hints,
            sound_alikes: &self.sound_alikes,
        }
    }
}

enum Captured {
    /// What the cleanup model would be asked.
    Model(Box<OwnedRequest>),
    /// The model would be left out; this is the text as it stands.
    Plain(String),
}

/// The parts cleaned while the speaker talked, joined, handed to `clean`
/// for the whole dictation as if the model had written them in one go.
/// They pass the same guardrail, against the whole transcript.
struct Stitched {
    text: String,
    name: String,
}

impl Cleaner for Stitched {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn clean(&mut self, _req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        Ok(self.text.clone())
    }
}

/// Words the model may swap for another: the user's sound-alikes, and the
/// spellings they taught (see `VocabIndex::taught`).
fn allowed_swaps(sound_alikes: &[(String, String)], taught: &[LearnedCorrection]) -> Vec<(String, String)> {
    let mut swaps: Vec<(String, String)> = sound_alikes.iter().map(|(h, m)| (h.to_lowercase(), m.to_lowercase())).collect();
    for c in taught {
        // The guardrail compares word by word: "whisper flow" → "Wispr Flow"
        // is "whisper" for "wispr".
        let (heard, meant) = (c.heard.to_lowercase(), c.corrected.to_lowercase());
        let (heard, meant): (Vec<&str>, Vec<&str>) = (heard.split_whitespace().collect(), meant.split_whitespace().collect());
        if heard.len() == meant.len() {
            swaps.extend(heard.iter().zip(&meant).filter(|(h, m)| h != m).map(|(h, m)| (h.to_string(), m.to_string())));
        }
    }
    swaps
}

/// The model works from the transcript as it was before sure matches were
/// put in, and may hand "Github" back. Puts those right again where only the
/// capitals differ; anything more was the model's to decide.
fn restore_capitals(text: &str, suggestions: &[Suggestion]) -> String {
    let mut out = text.to_string();
    for s in suggestions.iter().filter(|s| s.score >= AUTO_APPLY_SCORE && s.heard.to_lowercase() == s.term.to_lowercase()) {
        for (start, end) in crate::vocab::learn::match_spans(&out.clone()).into_iter().rev() {
            if out[start..end] == s.heard {
                out.replace_range(start..end, &s.term);
            }
        }
    }
    out
}

/// The model step of `clean`: ask, then check the answer against what was asked.
fn run_model(cleaner: &mut dyn Cleaner, request: &OwnedRequest) -> Result<String, CleanupError> {
    cleaner.clean(&request.request()).and_then(|out| {
        guardrail_after_breaks(&request.transcript, &out, &request.vocabulary, &request.swaps, request.restarted, &request.broken_off)
            .map(|_| out)
    })
}

/// Start cleaning a finished part of a dictation. None when it can't be
/// cleaned on its own: it ends in a spoken command (which only counts at
/// the very end), or there's no model to share.
fn start_part(pipeline: &mut Pipeline, raw: &str, ctx: &DictationContext) -> Option<Job> {
    let tidied = drop_pause_ellipses(raw);
    let (spoken, trailing) = split_trailing(&tidied, pipeline.send_command);
    if trailing.press_enter || !trailing.breaks.is_empty() || spoken.split_whitespace().ne(tidied.split_whitespace()) {
        return None;
    }
    match pipeline.capture(raw, ctx).ok()? {
        Captured::Plain(text) => Some(Job::ready(Ok(text))),
        Captured::Model(request) => Job::spawn(pipeline.cleaner.as_ref()?, *request, pipeline.model_user()),
    }
}

/// Clean a dictation whose finished parts were cleaned while it was spoken:
/// the parts as the model wrote them, then the rest, cleaned now, then the
/// whole through `clean`'s checks and finishing. None when the whole has
/// to be cleaned at once instead (a correction could reach back across the
/// parts, a part failed, or the guardrail turned down the joined text).
fn clean_in_parts(
    pipeline: &mut Pipeline,
    mut stitch: Stitch,
    raw: &str,
    ctx: &DictationContext,
) -> Result<Option<DictationResult>, PipelineError> {
    // What came after the last part may carry its sentence on.
    let at = loop {
        let Some(last) = stitch.parts.last() else { return Ok(None) };
        if raw.starts_with(&last.upto) && !carries_on(raw[last.upto.len()..].trim_start()) {
            break last.upto.len();
        }
        stitch.parts.pop();
    };
    let rest = raw[at..].trim();
    if reaches_back(&raw[..at], rest) {
        return Ok(None);
    }
    let mut pieces = Vec::new();
    for part in &stitch.parts {
        match part.job.wait() {
            Ok(text) => pieces.push(text),
            Err(_) => return Ok(None),
        }
    }
    if !rest.is_empty() {
        let before = with_text_before(ctx, &pieces.join(" "));
        match pipeline.capture(rest, &before)? {
            Captured::Plain(text) => pieces.push(text),
            Captured::Model(request) => {
                let Some(cleaner) = pipeline.cleaner.as_mut() else { return Ok(None) };
                match run_model(cleaner, &request) {
                    Ok(text) => pieces.push(text),
                    Err(_) => return Ok(None),
                }
            }
        }
    }
    pieces.retain(|p| !p.trim().is_empty());
    let name = pipeline.cleaner.as_ref().map(|c| c.name()).unwrap_or_default();
    let previous = pipeline.cleaner.replace(CleanupModel::new(Box::new(Stitched { text: pieces.join(" "), name })));
    let result = pipeline.clean(raw, ctx);
    pipeline.cleaner = previous;
    let mut result = result?;
    result.timings.parts_reused = stitch.parts.len() as u32;
    Ok(result.fallback_reason.is_none().then_some(result))
}

/// `ctx` with `text` added to what's before the cursor, so the model sees
/// the dictation so far the way it sees text already in the field.
fn with_text_before(ctx: &DictationContext, text: &str) -> DictationContext {
    let mut ctx = ctx.clone();
    let text = text.trim();
    if !text.is_empty() {
        if !ctx.text_before.is_empty() && !ctx.text_before.ends_with(char::is_whitespace) {
            ctx.text_before.push(' ');
        }
        ctx.text_before.push_str(text);
    }
    ctx
}

/// `after` may change something in `before`: it has a correction in it
/// ("actually", "scratch that", "no, I meant"), or it starts over a
/// sentence `before` ended with.
fn reaches_back(before: &str, after: &str) -> bool {
    needs_repair(after) || REACHES_BACK.is_match(after) || has_repeated_sentence(&format!("{} {after}", last_sentence(before)))
}

/// Words that can point back at something already said, beyond the
/// correction cues that route a dictation to the heavier model. Wider on
/// purpose: a false alarm only costs cleaning the whole dictation at
/// release, as with cleaning while talking off. "No" and "wait" only count
/// opening a clause ("No, I meant", "Monday, no, Tuesday"); in the middle of
/// one they're usually just words ("no one", "can't wait").
static REACHES_BACK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?ix)
        (?: ^ | [.!?,;:] ) \s* (?: no | nope | wait | oops ) \b
        | \b (?:
            meant | undo | forget | ignore | delete | remove | cancel |
            (?:make|change|switch|move) \s+ (?:it|that|this|them) |
            the \s+ (?:first|last|previous|other|earlier) \s+ one | not \s+ that
        ) \b",
    )
    .unwrap()
});

/// Whether `clean` takes `raw` to have a pause mid-text, where a false
/// start may sit (see `guardrail_with`'s `restarted`).
fn paused_mid_text(raw: &str, ctx: &DictationContext) -> bool {
    let raw = if ctx.style() == Style::Code { raw.to_string() } else { crate::stt::drop_starred_text(raw) };
    has_pause_mid_text(&raw)
}

/// The words `clean` takes the speaker to have broken off at a dash and
/// started over from (see [`broken_off`](crate::filter::broken_off)): the
/// cleanup model is asked, and may drop those words and no others. An
/// aside or a dash the sentence carries on through gives none, so neither
/// sends the dictation to the model nor loosens its check. None in a coding
/// tool, where dashes are typed.
fn broken_off_at_dashes(raw: &str, ctx: &DictationContext) -> Vec<String> {
    if keeps_dashes(ctx) {
        return Vec::new();
    }
    broken_off(&crate::stt::drop_starred_text(raw))
}

/// `text` without the dashes nobody dictates (see
/// [`drop_dashes`](crate::filter::drop_dashes)), except in a coding tool,
/// where the user says the symbols they want: by the style, or by the app's
/// family whatever style the user picked. A chat message or notes get no
/// full stop at the end.
pub fn without_dashes(text: &str, ctx: &DictationContext) -> String {
    if keeps_dashes(ctx) {
        return text.to_string();
    }
    if matches!(ctx.style(), Style::Casual | Style::Notes) {
        drop_dashes_casual(text)
    } else {
        drop_dashes(text)
    }
}

/// `text` with no full stop, question mark or exclamation mark before a
/// word in lower case (see
/// [`mend_stray_stops`](crate::filter::mend_stray_stops)), except in a
/// coding tool, by style or by family, where text is typed as spoken.
pub fn without_stray_stops(text: &str, ctx: &DictationContext) -> String {
    if keeps_dashes(ctx) {
        return text.to_string();
    }
    crate::filter::mend_stray_stops(text)
}

/// A coding tool, by style or by family: dashes stay.
fn keeps_dashes(ctx: &DictationContext) -> bool {
    ctx.style() == Style::Code || apps::builtin_style(&ctx.app_id, ctx.url.as_deref()) == Some(Style::Code)
}

/// A piece in lower case carries on the sentence before it.
fn carries_on(piece: &str) -> bool {
    piece.starts_with(|c: char| c.is_lowercase())
}

/// Ends like a sentence, not trailing off.
fn ends_sentence(piece: &str) -> bool {
    let piece = piece.trim_end();
    piece.ends_with(['.', '?', '!']) && !piece.ends_with("..")
}

/// The last sentence of `text`.
fn last_sentence(text: &str) -> &str {
    let text = text.trim_end();
    let body = text.trim_end_matches(['.', '?', '!']);
    match body.rfind(['.', '?', '!']) {
        Some(at) => text[at + 1..].trim_start(),
        None => text,
    }
}

/// The speech host's cleaned text, handed to `clean` as if a cleanup model
/// had written it, so it passes the same guardrail as a local model's.
struct HostCleaner {
    /// None when the host sent the transcript back uncleaned.
    text: Option<String>,
    send: bool,
}

impl Cleaner for HostCleaner {
    fn name(&self) -> String {
        "fnspeak-cloud".into()
    }

    fn clean(&mut self, _req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        match &self.text {
            // The transcript the guardrail checks against has had its
            // trailing commands taken off; the host's text has to match.
            Some(text) => Ok(split_trailing(text, self.send).0),
            None => Err(CleanupError::Request("FnSpeak Cloud sent the transcript back uncleaned".into())),
        }
    }
}

/// Word-pack fixes. Skipped for code, where `youtube` may well be an identifier.
/// Where the rules' ranges are once word packs have respelled the text
/// around them. A range a pack wrote into is dropped.
fn relocate(ranges: &[std::ops::Range<usize>], before: &str, after: &str) -> Vec<std::ops::Range<usize>> {
    if before == after {
        return ranges.to_vec();
    }
    let mut from = 0;
    let mut moved = Vec::new();
    for range in ranges {
        if let Some(at) = after[from..].find(&before[range.clone()]) {
            let start = from + at;
            from = start + range.len();
            moved.push(start..from);
        }
    }
    moved
}

/// The speech model is handed the user's names so it can spell them, and in a
/// meeting it sometimes writes one back as if it were a script: "Sam Rivera:
/// and then this is the portal." Nobody said the name. This takes a hinted
/// name followed by a colon off the front, and says how many words went.
fn strip_name_tag(text: &str, hints: &[String]) -> (String, usize) {
    let Some((tag, rest)) = text.split_once(':') else { return (text.to_string(), 0) };
    let tag = tag.trim();
    let said_as_time = rest.starts_with(|c: char| c.is_ascii_digit());
    // The name alone, or with a title after a comma ("Sam Rivera, M.D.").
    let name = tag.split(',').next().unwrap_or(tag).trim();
    if name.is_empty() || said_as_time || !hints.iter().any(|h| h.eq_ignore_ascii_case(name)) {
        return (text.to_string(), 0);
    }
    let rest = rest.trim_start();
    let mut chars = rest.chars();
    let rest = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    };
    (rest, tag.split_whitespace().count())
}

fn pack_fix(packs: &WordPacks, text: &str, style: Option<Style>, user: &UserVocab) -> String {
    if packs.is_empty() || style == Some(Style::Code) {
        return text.to_string();
    }
    packs.apply(text, user)
}

fn rms(audio: &[f32]) -> f32 {
    (audio.iter().map(|s| s * s).sum::<f32>() / audio.len().max(1) as f32).sqrt()
}

fn seconds(audio: &[f32]) -> f32 {
    audio.len() as f32 / SAMPLE_RATE as f32
}

/// Append a chunk's transcript, skipping empty ones (silence, phantoms).
fn join(text: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if !text.is_empty() {
        // A piece that trails off in an ellipsis is the recognizer marking
        // the pause it was cut at.
        settle_pause_before(text, piece);
        // The recognizer ends every piece with a full stop, and starts the
        // next in lower case when it heard the sentence carry on: "for
        // customers. that have agreed to sign." The lower case is the truer
        // signal, so the stop goes.
        let carries_on = piece.starts_with(|c: char| c.is_lowercase());
        if carries_on && text.ends_with('.') && !text.ends_with("..") {
            text.pop();
        }
        text.push(' ');
    }
    text.push_str(piece);
}

/// Adjust cleaned text to where it's being inserted: add a separating space
/// after existing text, and don't capitalize a continuation mid-sentence.
/// Only the start; `cursor::fit_dictation` does the rest.
pub fn fit_to_cursor(text: &str, ctx: &DictationContext) -> String {
    crate::cursor::fit_start(text, &ctx.text_before, ctx.style(), true)
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::CleanupError;
    use crate::stt::FixedTranscript;
    use crate::vocab::Source;

    struct Echo(&'static str);
    impl Cleaner for Echo {
        fn name(&self) -> String {
            "echo".into()
        }
        fn clean(&mut self, _req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
            Ok(self.0.to_string())
        }
    }

    fn pipeline(transcript: &str, mode: CleanupMode) -> Pipeline {
        let mut vocab = VocabIndex::in_memory().unwrap();
        vocab.add_terms(Source::Project, ["Binju"]).unwrap();
        Pipeline::new(Box::new(FixedTranscript(transcript.into())), vocab, mode)
    }

    /// Four seconds of something voice-like, enough sound for the longest
    /// test sentence: a tone that dips between syllables. A steady tone
    /// with no dips counts as the room.
    fn speech() -> Vec<f32> {
        tone(4.0)
    }

    fn with_snippet(mut p: Pipeline, trigger: &str, text: &str) -> Pipeline {
        let mut store = crate::snippets::SnippetStore::in_memory().unwrap();
        store.add(trigger, text).unwrap();
        p.set_snippets(Some(store));
        p
    }

    #[test]
    fn a_lone_full_stop_is_not_typed() {
        for heard in [".", "...", " . "] {
            let mut p = pipeline(heard, CleanupMode::Local).with_cleaner(Box::new(Echo(".")));
            let r = p.dictate(&speech(), &in_app("com.anthropic.claudefordesktop")).unwrap();
            assert_eq!((r.text.as_str(), r.insert.as_str()), ("", ""), "{heard:?}");
        }
    }

    #[test]
    fn a_spelling_put_right_stays_right_after_the_model() {
        let said = "So what should I tell it? Github releases are slow.";
        let mut p = pipeline(said, CleanupMode::Local).with_cleaner(Box::new(Echo("What should I tell it? Github releases are slow.")));
        let r = p.dictate(&speech(), &in_app("com.anthropic.claudefordesktop")).unwrap();
        assert_eq!(r.text, "What should I tell it? GitHub releases are slow.");
    }

    #[test]
    fn a_taught_spelling_of_an_ordinary_word_passes_the_guardrail() {
        for (said, answer, heard, meant) in [
            ("So open whisper now.", "Open Wispr now.", "whisper", "Wispr"),
            ("So open whisper flow now.", "Open Wispr Flow now.", "whisper flow", "Wispr Flow"),
        ] {
            let mut p = pipeline(said, CleanupMode::Local).with_cleaner(Box::new(Echo(answer)));
            for _ in 0..2 {
                p.vocab.record_correction(heard, meant).unwrap();
            }
            let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
            assert_eq!((r.text.as_str(), r.fallback_reason), (answer, None));
        }
    }

    #[test]
    fn an_instruction_after_a_lead_in_loses_its_capital() {
        let typed = |said: &'static str| {
            let mut p = pipeline(said, CleanupMode::FilterOnly);
            p.vocab.add_terms(Source::Contact, ["Rose"]).unwrap();
            p.dictate(&speech(), &DictationContext::default()).unwrap().text
        };
        assert_eq!(typed("Okay, Echo back the full plan."), "Okay, echo back the full plan.");
        assert_eq!(typed("Can you Echo the full script?"), "Can you echo the full script?");
        assert_eq!(typed("It broke. So, Mark it as done."), "It broke. So, mark it as done.");
        for same in [
            "Echo back the full plan.",
            "Okay, Rose the florist called.",
            "Okay, Binju the app is ready.",
            "I gave it to Mark the other day.",
            "Turn off Apple Echo Cancellation.",
            "Okay, Mark is here.",
            "Okay, Paris it is.",
            "Can you Slack me the file?",
        ] {
            assert_eq!(typed(same), same);
        }
    }

    #[test]
    fn filter_only_applies_filter_and_vocab() {
        let mut p = pipeline("um so the bin ju build is is green", CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "So the Binju build is green");
        assert!(r.fallback_reason.is_none());
    }

    #[test]
    fn uses_model_output_when_guardrail_passes() {
        let mut p = pipeline("send it to Sam actually Priya", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Send it to Priya.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "Send it to Priya.");
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
    }

    #[test]
    fn a_model_may_take_out_an_opener_the_speaker_gave_up_on() {
        let said = "So I was going to, I wanted to ask if you could cover my shift on Saturday.";
        let mut p =
            pipeline(said, CleanupMode::Cloud).with_cleaner(Box::new(Echo("I wanted to ask if you could cover my shift on Saturday.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "I wanted to ask if you could cover my shift on Saturday.");
        assert_eq!(r.fallback_reason, None);
    }

    #[test]
    fn falls_back_when_model_invents_text() {
        let mut p = pipeline("what's the weather like in Paris today", CleanupMode::Cloud)
            .with_cleaner(Box::new(Echo("It is sunny and warm in Paris with highs around twenty five degrees all week.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "what's the weather like in Paris today");
        assert!(r.fallback_reason.unwrap().contains("rejected"));
    }

    /// Echoes the prompt it was given back through a shared slot.
    struct Asked(std::sync::Arc<std::sync::Mutex<String>>, &'static str);
    impl Cleaner for Asked {
        fn name(&self) -> String {
            "asked".into()
        }
        fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
            *self.0.lock().unwrap() = crate::cleanup::build_user_message(req);
            Ok(self.1.to_string())
        }
    }

    #[test]
    fn a_sound_alike_fix_is_left_to_the_model() {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        // A sentence clean enough to skip the model, but for the swap.
        let mut p = pipeline("Plug the mike into the mixer.", CleanupMode::Cloud)
            .with_cleaner(Box::new(Asked(asked.clone(), "Plug the mic into the mixer.")));
        let fixes = p.vocab.learn_from_fix("Hand me the mike please.", "Hand me the mic please.", &[]).unwrap();
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].outcome, crate::vocab::FixOutcome::SoundAlike);
        // Not a rule, and not a vocabulary term.
        assert!(p.vocab.corrections().unwrap().is_empty());
        assert!(p.vocab.terms(Some(Source::Learned)).unwrap().is_empty());

        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "Plug the mic into the mixer.");
        assert!(asked.lock().unwrap().contains("\"mike\" or \"mic\""));

        // Without a model, Mike stays Mike.
        let mut p = pipeline("Ask mike about the mixer.", CleanupMode::FilterOnly);
        p.vocab.record_sound_alike("mike", "mic").unwrap();
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "Ask mike about the mixer.");
    }

    #[test]
    fn applies_learned_corrections_without_a_model() {
        let mut p = pipeline("ask priya to review the PG vector change", CleanupMode::FilterOnly);
        p.vocab.learn_from_edit("Ask Priya to review it.", "Ask Pria to review it.").unwrap();
        p.vocab.record_correction("pg vector", "pgvector").unwrap();
        p.vocab.record_correction("pg vector", "pgvector").unwrap();
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "ask Pria to review the pgvector change");
    }

    #[test]
    fn learned_corrections_survive_the_model() {
        let mut p =
            pipeline("um tell benju the build is green", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Tell Benju the build is green.")));
        p.vocab.learn_from_edit("Tell Benju hi.", "Tell Binju hi.").unwrap();
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "Tell Binju the build is green.");
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
    }

    #[test]
    fn spoken_commands_at_the_end() {
        let mut p = pipeline("Thanks for the update. Um wrong part. Scratch that. New paragraph.", CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.text.as_str(), r.insert.as_str(), r.press_enter), ("Thanks for the update.", "Thanks for the update.\n\n", false));

        // "send it" only when the app allows it.
        let mut p = pipeline("On my way. Send it.", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().text, "On my way. Send it.");
        p.send_command = true;
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.press_enter), ("On my way.", true));

        // Without a pause before it, it's just words.
        let mut p = pipeline("add a new line", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().insert, "add a new line");

        // The model never sees the command.
        let mut p = pipeline("So ship it Friday. New line.", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Ship it Friday.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.cleaner.as_deref()), ("Ship it Friday.\n", Some("echo")));

        // A command on its own still does something.
        let mut p = pipeline("Send it.", CleanupMode::FilterOnly);
        p.send_command = true;
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.press_enter), ("", true));
    }

    #[test]
    fn raw_mode_skips_everything() {
        let mut p = pipeline("um hello", CleanupMode::Raw);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().text, "um hello");
    }

    #[test]
    fn silence_produces_nothing() {
        let mut p = pipeline("Thank you.", CleanupMode::FilterOnly);
        let r = p.dictate(&vec![0.0; 16_000], &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "");
    }

    #[test]
    fn a_starred_out_swear_word_keeps_the_word_times() {
        struct Timed;
        impl SttEngine for Timed {
            fn name(&self) -> &'static str {
                "timed"
            }
            fn transcribe(&mut self, _: &[f32], _: &SttHints) -> Result<String, SttError> {
                Ok("That's bullsh*t, mate.".into())
            }
            fn transcribe_timed(&mut self, audio: &[f32], hints: &SttHints) -> Result<(String, Vec<TimedWord>), SttError> {
                let text = self.transcribe(audio, hints)?;
                let words = text.split_whitespace().zip([0.0, 0.5, 1.0]).map(|(w, start)| TimedWord { word: w.into(), start }).collect();
                Ok((text, words))
            }
        }
        let mut p = Pipeline::new(Box::new(Timed), VocabIndex::in_memory().unwrap(), CleanupMode::FilterOnly);
        let (raw, _, words) = p.transcribe_verbatim_timed(&speech(), "").unwrap();
        assert_eq!(raw, "That's bullshit, mate.");
        assert_eq!(words.len(), 3);
    }

    #[test]
    fn verbatim_transcription_skips_the_model() {
        let mut p = pipeline("um so the bin ju build is is green", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Rewritten.")));
        let (raw, text) = p.transcribe_verbatim(&speech(), "").unwrap();
        assert_eq!(raw, "um so the bin ju build is is green");
        assert_eq!(text, "So the Binju build is green");
        assert_eq!(p.transcribe_verbatim(&vec![0.0; 16_000], "").unwrap().0, "");
    }

    #[test]
    fn records_history() {
        let mut p = pipeline("ship it", CleanupMode::FilterOnly).with_history(History::in_memory().unwrap());
        p.dictate(&speech(), &DictationContext { app_id: "com.apple.mail".into(), ..Default::default() }).unwrap();
        let last = p.history().unwrap().last().unwrap().unwrap();
        assert_eq!((last.raw.as_str(), last.mode.as_str()), ("ship it", "filter_only"));
    }

    #[test]
    fn keeps_no_history_or_usage_of_a_private_dictation() {
        let mut p = pipeline("ship it", CleanupMode::FilterOnly).with_history(History::in_memory().unwrap());
        p.vocab.add_terms(crate::vocab::Source::User, ["ship"]).unwrap();
        let ctx = DictationContext { app_id: "com.google.Chrome".into(), secure: true, ..Default::default() };
        let result = p.dictate(&speech(), &ctx).unwrap();
        assert_eq!(result.raw, "ship it", "still typed");
        assert!(p.history().unwrap().last().unwrap().is_none());
        assert!(p.vocab.terms(None).unwrap().iter().all(|t| t.hits == 0));
    }

    #[test]
    fn a_session_marked_private_after_it_began_keeps_no_history() {
        let mut p = pipeline("ship it", CleanupMode::FilterOnly).with_history(History::in_memory().unwrap());
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        s.push(&mut p, &speech()).unwrap();
        s.keep_private();
        assert_eq!(s.finish(&mut p).unwrap().raw, "ship it");
        assert!(p.history().unwrap().last().unwrap().is_none());
    }

    #[test]
    fn snapshot_keeps_using_stores_that_cannot_be_reopened() {
        let dir = tempfile::tempdir().unwrap();
        let vocab = VocabIndex::open(dir.path().join("vocab.db")).unwrap();
        let p = Pipeline::new(Box::new(FixedTranscript("my link".into())), vocab, CleanupMode::FilterOnly)
            .with_history(History::in_memory().unwrap());
        let p = with_snippet(p, "my link", "https://example.com");
        let mut snapshot = p.snapshot(true, true).unwrap();

        let result = snapshot.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(result.insert, "https://example.com");
        assert_eq!(p.history().unwrap().last().unwrap().unwrap().raw, "my link");
    }

    #[test]
    fn cleanup_keeps_the_same_vocabulary_after_the_model_returns() {
        struct ForgetName(VocabIndex);

        impl Cleaner for ForgetName {
            fn name(&self) -> String {
                "forget-name".into()
            }

            fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
                assert!(self.0.remove_term("Echo").unwrap());
                Ok(req.transcript.to_string())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let mut vocab = VocabIndex::open(dir.path().join("vocab.db")).unwrap();
        vocab.add_terms(crate::vocab::Source::User, ["Echo"]).unwrap();
        let writer = vocab.reopen().unwrap();
        let mut p =
            Pipeline::new(Box::new(FixedTranscript(String::new())), vocab, CleanupMode::Local).with_cleaner(Box::new(ForgetName(writer)));
        p.always_model = true;
        let result = p.clean("Okay, Echo back the full plan.", &DictationContext::default()).unwrap();
        assert_eq!(result.text, "Okay, Echo back the full plan.");
        assert!(!p.vocab.is_spelling("Echo").unwrap());
    }

    /// Hands out one transcript per call and remembers the text each call
    /// was told came before it.
    struct Chunks {
        texts: Vec<&'static str>,
        preceding: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl crate::stt::SttEngine for Chunks {
        fn name(&self) -> &'static str {
            "chunks"
        }
        fn transcribe(&mut self, audio: &[f32], hints: &SttHints) -> Result<String, SttError> {
            self.transcribe_continuing(audio, hints, "")
        }
        fn transcribe_continuing(&mut self, _audio: &[f32], _hints: &SttHints, preceding: &str) -> Result<String, SttError> {
            let mut seen = self.preceding.lock().unwrap();
            let text = self.texts.get(seen.len()).copied().unwrap_or("");
            seen.push(preceding.to_string());
            Ok(text.to_string())
        }
    }

    fn chunked(texts: Vec<&'static str>) -> (Pipeline, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let preceding = std::sync::Arc::default();
        let stt = Chunks { texts, preceding: std::sync::Arc::clone(&preceding) };
        (Pipeline::new(Box::new(stt), VocabIndex::in_memory().unwrap(), CleanupMode::Raw), preceding)
    }

    /// Dips to a fifth between syllables (120 ms on, 80 ms down): never
    /// quiet enough to read as a pause, but not steady like a fan either.
    fn tone(seconds: f32) -> Vec<f32> {
        (0..(seconds * 16_000.0) as usize).map(|i| (i as f32 * 0.05).sin() * if i % 3_200 < 1_920 { 0.2 } else { 0.04 }).collect()
    }

    fn quiet(seconds: f32) -> Vec<f32> {
        vec![0.0; (seconds * 16_000.0) as usize]
    }

    /// Feed a session the way the app does, a quarter second at a time.
    fn feed(p: &mut Pipeline, s: &mut DictationSession, audio: &[f32]) {
        for piece in audio.chunks(4_000) {
            s.push(p, piece).unwrap();
        }
    }

    #[test]
    fn session_splits_a_long_dictation_at_a_real_pause() {
        let (mut p, preceding) = chunked(vec!["Ship the build today.", "Then tell Sam."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8)].concat());
        assert_eq!(s.committed(), "Ship the build today.");
        feed(&mut p, &mut s, &tone(1.0));
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "Ship the build today. Then tell Sam.");
        assert_eq!(*preceding.lock().unwrap(), ["", "Ship the build today."]);
    }

    #[test]
    fn session_drops_a_sentence_the_recognizer_echoed_from_earlier() {
        // Given what came before as context, the recognizer sometimes writes
        // one of its sentences out again over the next piece.
        let (mut p, _) = chunked(vec![
            "I have the app. I'm not really sure how to refresh it on a regular interval.",
            "But I don't get it. I'm not sure how to refresh it on a regular interval.",
        ]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8)].concat());
        feed(&mut p, &mut s, &tone(4.0));
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "I have the app. I'm not really sure how to refresh it on a regular interval. But I don't get it.");
    }

    #[test]
    fn session_is_done_ahead_of_time_when_nothing_follows_a_pause() {
        let (mut p, preceding) = chunked(vec!["Ship the build today."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.5), quiet(0.5)].concat());
        // Transcribed during the pause, but not settled: more could follow.
        assert_eq!(s.committed(), "");
        assert_eq!(preceding.lock().unwrap().len(), 1);
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "Ship the build today.");
        // Letting go cost no more speech-to-text.
        assert_eq!(preceding.lock().unwrap().len(), 1);
    }

    #[test]
    fn session_hears_a_quiet_ending() {
        // Trailing off: the last words are far quieter than the first, but
        // well above the room. They aren't a pause.
        let normal: Vec<f32> = tone(1.5).iter().map(|s| s * 0.15).collect();
        let soft: Vec<f32> = tone(1.0).iter().map(|s| s * 0.03).collect();
        let (mut p, preceding) = chunked(vec!["It works, but", "It works, but it hasn't been tested."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[normal, quiet(0.4), soft, quiet(0.1)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "It works, but it hasn't been tested.");
        assert_eq!(preceding.lock().unwrap().len(), 2);
    }

    #[test]
    fn session_keeps_a_short_dictation_in_one_piece() {
        // A breath mid-sentence must not split it into two "sentences".
        let (mut p, preceding) = chunked(vec!["It works.", "It works, but it hasn't been tested."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.5), quiet(0.5), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "It works, but it hasn't been tested.");
        // Both passes started from nothing: the whole dictation was redone.
        assert_eq!(*preceding.lock().unwrap(), ["", ""]);
    }

    #[test]
    fn session_never_cuts_the_first_second_of_speech() {
        let (mut p, preceding) = chunked(vec!["Yes, ship it."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[quiet(1.0), tone(0.6), quiet(0.6), tone(0.6)].concat());
        assert_eq!(s.committed(), "");
        assert_eq!(s.finish(&mut p).unwrap().raw, "Yes, ship it.");
        assert_eq!(preceding.lock().unwrap().len(), 1);
    }

    #[test]
    fn session_transcribes_ahead_after_a_short_pause() {
        let (mut p, preceding) = chunked(vec!["Ship the build today."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.5), quiet(0.2)].concat());
        assert_eq!(preceding.lock().unwrap().len(), 1, "a fifth of a second of quiet is enough to start");
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship the build today.");
        assert_eq!(preceding.lock().unwrap().len(), 1);
    }

    #[test]
    fn session_hears_soft_words_after_its_pass() {
        // Whispered words sit under the pause line but are still sound: the
        // transcript made at the "pause" isn't the whole dictation.
        let soft: Vec<f32> = tone(0.4).iter().map(|s| s * 0.03).collect();
        let (mut p, preceding) = chunked(vec!["Who touches me?", "Who touches me? Am I in bed?"]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.5), quiet(0.2), soft, quiet(0.2)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "Who touches me? Am I in bed?");
        assert_eq!(preceding.lock().unwrap().len(), 2);
    }

    #[test]
    fn session_keeps_a_fading_last_word_whole() {
        // A soft ending reads as quiet before the word is over, so the pass
        // takes as much of the pause as has arrived, up to a fifth of a second.
        let (mut p, _) = chunked(vec!["Ship the build today."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        s.push(&mut p, &[tone(1.5), quiet(0.3)].concat()).unwrap();
        assert_eq!(s.ahead.as_ref().unwrap().end, 24_000 + 3_200);
        // With only 0.16 s of the pause here yet, it takes all of it.
        let (mut p, _) = chunked(vec!["Ship the build today."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        s.push(&mut p, &[tone(1.5), quiet(0.16)].concat()).unwrap();
        assert_eq!(s.ahead.as_ref().unwrap().end, 24_000 + 2_560);
    }

    #[test]
    fn session_skips_a_pass_when_speech_carries_on_in_audio_it_already_has() {
        let (mut p, preceding) = chunked(vec!["It works, but it hasn't been tested."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        // One big piece: the breath and the words after it arrive together.
        s.push(&mut p, &[tone(1.5), quiet(0.2), tone(1.0)].concat()).unwrap();
        assert!(preceding.lock().unwrap().is_empty(), "no pass for a pause that's already over");
        assert_eq!(s.finish(&mut p).unwrap().raw, "It works, but it hasn't been tested.");
    }

    #[test]
    fn session_shows_the_words_heard_so_far() {
        let (mut p, _) = chunked(vec!["Um, ship the build today.", "Then tell Sam."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        assert_eq!(s.live_text(), LiveText::default());
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.35)].concat());
        // Heard at the pause, but more could follow: still being worked on.
        assert_eq!(s.live_text(), LiveText { settled: String::new(), pending: "Ship the build today.".into() });
        feed(&mut p, &mut s, &quiet(0.45));
        // A long pause after ten seconds settles it.
        assert_eq!(s.live_text(), LiveText { settled: "Ship the build today.".into(), pending: String::new() });
        feed(&mut p, &mut s, &[tone(1.2), quiet(0.2)].concat());
        assert_eq!(s.live_text(), LiveText { settled: "Ship the build today.".into(), pending: "Then tell Sam.".into() });
    }

    /// Like `Chunks`, but while it transcribes the speaker carries on: it
    /// hears more speech on the session's watch, as the app's microphone
    /// would from another thread, and stops if it's told to.
    struct Interrupted {
        watch: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<SpeechWatch>>>>,
        abort: Option<crate::stt::Abort>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stopped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// Where in the recording the speech it hears starts.
        hear_at: usize,
    }
    impl crate::stt::SttEngine for Interrupted {
        fn name(&self) -> &'static str {
            "interrupted"
        }
        fn transcribe(&mut self, _audio: &[f32], _hints: &SttHints) -> Result<String, SttError> {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if call == 0 {
                if let Some(watch) = self.watch.lock().unwrap().as_ref() {
                    watch.hear(self.hear_at, &tone(0.25));
                }
            }
            if self.abort.as_ref().is_some_and(|a| a()) {
                self.stopped.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Err(SttError::Transcribe("aborted".into()));
            }
            Ok("Ship it.".into())
        }
        fn set_abort(&mut self, abort: Option<crate::stt::Abort>) {
            self.abort = abort;
        }
    }

    #[test]
    fn session_stops_a_pass_when_the_speaker_carries_on() {
        let watch = std::sync::Arc::default();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stt = Interrupted {
            watch: std::sync::Arc::clone(&watch),
            abort: None,
            calls: calls.clone(),
            stopped: stopped.clone(),
            hear_at: 28_000,
        };
        let mut p = Pipeline::new(Box::new(stt), VocabIndex::in_memory().unwrap(), CleanupMode::Raw);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        *watch.lock().unwrap() = Some(s.watch());
        let first = [tone(1.5), quiet(0.25)].concat();
        for (i, piece) in first.chunks(4_000).enumerate() {
            s.watch().hear(i * 4_000, piece);
            s.push(&mut p, piece).unwrap();
        }
        // The pass was stopped, and stopping it is not a failure.
        assert_eq!(stopped.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(s.live_text(), LiveText::default());
        // The speech it heard arrives (the watch already has it), then a
        // real pause: a fresh pass.
        s.push(&mut p, &tone(0.25)).unwrap();
        s.watch().hear(32_000, &quiet(0.25));
        s.push(&mut p, &quiet(0.25)).unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(s.live_text().pending, "Ship it.");
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship it.");
    }

    #[test]
    fn live_words_stay_up_when_the_speaker_carries_on() {
        // The early transcript is out of date once more is said, but it is
        // still what was heard: the pill keeps it until a fresh one replaces
        // it, and never drops back to nothing mid-dictation.
        let (mut p, _) = chunked(vec!["Ship the build today.", "Ship the build today and tell Sam."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.5), quiet(0.5)].concat());
        assert_eq!(s.live_text().pending, "Ship the build today.");
        feed(&mut p, &mut s, &tone(0.5));
        assert_eq!(s.live_text().pending, "Ship the build today.");
        feed(&mut p, &mut s, &[tone(1.0), quiet(0.5)].concat());
        assert_eq!(s.live_text().pending, "Ship the build today and tell Sam.");
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship the build today and tell Sam.");
    }

    #[test]
    fn session_keeps_a_pass_that_can_settle_a_long_chunk() {
        // Ten seconds in, the pass is what settles the chunk once the pause
        // is long enough, so speech after it doesn't stop it.
        let watch = std::sync::Arc::default();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stt = Interrupted {
            watch: std::sync::Arc::clone(&watch),
            abort: None,
            calls: calls.clone(),
            stopped: stopped.clone(),
            hear_at: 200_000,
        };
        let mut p = Pipeline::new(Box::new(stt), VocabIndex::in_memory().unwrap(), CleanupMode::Raw);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        *watch.lock().unwrap() = Some(s.watch());
        s.push(&mut p, &[tone(10.5), quiet(0.35)].concat()).unwrap();
        assert_eq!(stopped.load(std::sync::atomic::Ordering::SeqCst), 0);
        s.push(&mut p, &quiet(0.5)).unwrap();
        assert_eq!(s.committed(), "Ship it.");
    }

    #[test]
    fn session_never_starts_a_pass_the_watch_knows_is_stale() {
        let (mut p, preceding) = chunked(vec!["Ship it now please."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        let audio = [tone(1.5), quiet(0.25), tone(0.5)].concat();
        // The recorder is a piece ahead of the engine: it has heard the
        // speaker carry on before `push` reaches the pause.
        for (i, piece) in audio.chunks(4_000).enumerate() {
            s.watch().hear(i * 4_000, piece);
        }
        for piece in audio[..28_000].chunks(4_000) {
            s.push(&mut p, piece).unwrap();
        }
        assert!(preceding.lock().unwrap().is_empty(), "no pass for a pause the recorder already heard end");
        s.push(&mut p, &audio[28_000..]).unwrap();
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship it now please.");
    }

    // Showing words while the speaker talks without a pause.

    fn showing(texts: Vec<&'static str>) -> (Pipeline, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let (mut p, preceding) = chunked(texts);
        p.show_while_talking = true;
        (p, preceding)
    }

    /// `feed`, with the watch hearing each piece first, as the app's
    /// recorder does.
    fn feed_heard(p: &mut Pipeline, s: &mut DictationSession, audio: &[f32]) {
        for piece in audio.chunks(4_000) {
            s.watch().hear(s.audio.len(), piece);
            s.push(p, piece).unwrap();
        }
    }

    #[test]
    fn session_shows_words_before_the_first_pause() {
        let (mut p, preceding) = showing(vec!["Ship the build today and tell", "Ship the build today and tell Sam."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed_heard(&mut p, &mut s, &tone(1.25));
        assert!(preceding.lock().unwrap().is_empty());
        feed_heard(&mut p, &mut s, &tone(0.5));
        assert_eq!(preceding.lock().unwrap().len(), 1, "a pass a second and a half into unbroken speech");
        // The last word is the one most likely cut off: it isn't shown.
        assert_eq!(s.live_text(), LiveText { settled: String::new(), pending: "Ship the build today and".into() });
        assert_eq!(s.committed(), "");
        // Never the transcript: release transcribes all of it again.
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.raw, "Ship the build today and tell Sam.");
        assert_eq!(*preceding.lock().unwrap(), ["", ""]);
    }

    #[test]
    fn session_spaces_out_its_passes_for_show() {
        let (mut p, preceding) = showing(vec!["Ship the build", "Ship the build today and"]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed_heard(&mut p, &mut s, &tone(2.75));
        assert_eq!(preceding.lock().unwrap().len(), 1);
        assert_eq!(s.live_text().pending, "Ship the");
        feed_heard(&mut p, &mut s, &tone(0.5));
        assert_eq!(preceding.lock().unwrap().len(), 2);
        assert_eq!(s.live_text().pending, "Ship the build today");
    }

    #[test]
    fn session_shows_nothing_early_with_showing_off() {
        let (mut p, preceding) = chunked(vec!["Ship it."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed_heard(&mut p, &mut s, &tone(4.0));
        assert!(preceding.lock().unwrap().is_empty());
        assert_eq!(s.live_text(), LiveText::default());
    }

    #[test]
    fn no_pass_for_show_when_the_watch_hears_nothing() {
        // The recorder started before the session (the engine was busy), or
        // the shell doesn't feed the watch: no pass could be stopped.
        let (mut p, preceding) = showing(vec!["Ship the build today and tell"]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(4.0));
        assert!(preceding.lock().unwrap().is_empty());
    }

    #[test]
    fn a_pass_for_show_hides_a_lone_word() {
        let (mut p, _) = showing(vec!["Ship"]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed_heard(&mut p, &mut s, &tone(1.75));
        assert_eq!(s.live_text(), LiveText::default());
    }

    #[test]
    fn a_pause_still_gets_its_own_pass() {
        let (mut p, preceding) = showing(vec!["Ship the build", "Ship the build today."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed_heard(&mut p, &mut s, &[tone(1.75), quiet(0.3)].concat());
        assert_eq!(preceding.lock().unwrap().len(), 2);
        assert_eq!(s.live_text().pending, "Ship the build today.");
        // The pass at the pause is the answer, as with showing off.
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship the build today.");
        assert_eq!(preceding.lock().unwrap().len(), 2);
    }

    /// Does something to the session's watch while it transcribes, as the
    /// app's recorder would from another thread, then stops if told to.
    struct Meanwhile {
        watch: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<SpeechWatch>>>>,
        abort: Option<crate::stt::Abort>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stopped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        act: fn(&SpeechWatch),
    }
    impl crate::stt::SttEngine for Meanwhile {
        fn name(&self) -> &'static str {
            "meanwhile"
        }
        fn transcribe(&mut self, _audio: &[f32], _hints: &SttHints) -> Result<String, SttError> {
            if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                if let Some(watch) = self.watch.lock().unwrap().as_ref() {
                    (self.act)(watch);
                }
            }
            if self.abort.as_ref().is_some_and(|a| a()) {
                self.stopped.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Err(SttError::Transcribe("aborted".into()));
            }
            Ok("Ship the build today.".into())
        }
        fn set_abort(&mut self, abort: Option<crate::stt::Abort>) {
            self.abort = abort;
        }
    }

    /// A pass for show is started on 1.75 s of unbroken speech, heard and
    /// pushed a piece at a time, and `act` happens while it runs. Returns
    /// how many passes were stopped and the session.
    fn show_and(act: fn(&SpeechWatch)) -> (usize, usize, Pipeline, DictationSession) {
        let watch = std::sync::Arc::default();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stt = Meanwhile { watch: std::sync::Arc::clone(&watch), abort: None, calls: calls.clone(), stopped: stopped.clone(), act };
        let mut p = Pipeline::new(Box::new(stt), VocabIndex::in_memory().unwrap(), CleanupMode::Raw);
        p.show_while_talking = true;
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        *watch.lock().unwrap() = Some(s.watch());
        for (i, piece) in tone(1.5).chunks(4_000).enumerate() {
            s.watch().hear(i * 4_000, piece);
            s.push(&mut p, piece).unwrap();
        }
        (calls.load(std::sync::atomic::Ordering::SeqCst), stopped.load(std::sync::atomic::Ordering::SeqCst), p, s)
    }

    #[test]
    fn a_pass_for_show_stops_when_the_key_comes_up() {
        let (calls, stopped, mut p, s) = show_and(|w| w.let_go());
        assert_eq!((calls, stopped), (1, 1));
        assert_eq!(s.live_text(), LiveText::default());
        // Release isn't held up, and still transcribes it all.
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship the build today.");
    }

    #[test]
    fn a_pass_for_show_stops_when_a_pause_is_heard() {
        let (calls, stopped, mut p, mut s) = show_and(|w| w.hear(24_000, &quiet(0.25)));
        assert_eq!((calls, stopped), (1, 1));
        // The pause arrives: its own pass runs.
        s.push(&mut p, &quiet(0.25)).unwrap();
        assert_eq!(s.live_text().pending, "Ship the build today.");
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship the build today.");
    }

    #[test]
    fn no_pass_for_show_while_the_engine_is_behind() {
        let (mut p, preceding) = showing(vec!["Ship the build today and", "Ship the build today and tell Sam."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        let audio = tone(2.5);
        // The recorder has queued more than `push` has had yet.
        for (i, piece) in audio.chunks(4_000).enumerate() {
            s.watch().hear(i * 4_000, piece);
        }
        for piece in audio[..28_000].chunks(4_000) {
            s.push(&mut p, piece).unwrap();
        }
        assert!(preceding.lock().unwrap().is_empty(), "the newest audio would be stale before it showed");
        s.push(&mut p, &audio[28_000..]).unwrap();
        assert_eq!(preceding.lock().unwrap().len(), 1, "caught up, it shows");
    }

    // Cleaning up while the speaker talks.

    /// A cleanup model that notes every transcript it's handed, and can be
    /// forked like a local model so pieces are cleaned in the background.
    #[derive(Clone)]
    struct Noted {
        asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        answer: fn(&str) -> Result<String, CleanupError>,
    }
    impl Cleaner for Noted {
        fn name(&self) -> String {
            "noted".into()
        }
        fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
            self.asked.lock().unwrap().push(req.transcript.to_string());
            (self.answer)(req.transcript)
        }
        fn fork(&self) -> Option<Box<dyn Cleaner>> {
            Some(Box::new(self.clone()))
        }
    }

    fn same(text: &str) -> Result<String, CleanupError> {
        Ok(text.to_string())
    }

    fn talking(
        texts: Vec<&'static str>,
        on: bool,
        answer: fn(&str) -> Result<String, CleanupError>,
    ) -> (Pipeline, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let asked = std::sync::Arc::default();
        let stt = Chunks { texts, preceding: std::sync::Arc::default() };
        let mut p = Pipeline::new(Box::new(stt), VocabIndex::in_memory().unwrap(), CleanupMode::Local)
            .with_cleaner(Box::new(Noted { asked: std::sync::Arc::clone(&asked), answer }));
        p.clean_while_talking = on;
        (p, asked)
    }

    /// What the model has been asked so far, waiting a moment for work
    /// that runs in the background.
    fn asked_by_now(asked: &std::sync::Arc<std::sync::Mutex<Vec<String>>>, count: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while asked.lock().unwrap().len() < count && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        asked.lock().unwrap().clone()
    }

    #[test]
    fn a_finished_sentence_is_cleaned_while_the_speaker_carries_on() {
        let (mut p, asked) = talking(vec!["Um, ship the build today.", "Then, um, tell Sam."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8)].concat());
        assert_eq!(asked_by_now(&asked, 1), ["Ship the build today."], "cleaned before release");
        feed(&mut p, &mut s, &tone(1.5));
        let r = s.finish(&mut p).unwrap();
        // Only the rest is left at release: the whole is never redone.
        assert_eq!(*asked.lock().unwrap(), ["Ship the build today.", "Then, tell Sam."]);
        assert_eq!(r.raw, "Um, ship the build today. Then, um, tell Sam.");
        assert_eq!(r.text, "Ship the build today. Then, tell Sam.");
        assert_eq!(r.cleaner.as_deref(), Some("noted"));
        assert_eq!(r.timings.parts_reused, 1);
    }

    #[test]
    fn off_it_cleans_the_whole_dictation_at_release() {
        let (mut p, asked) = talking(vec!["Um, ship the build today.", "Then, um, tell Sam."], false, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8)].concat());
        std::thread::sleep(Duration::from_millis(50));
        assert!(asked.lock().unwrap().is_empty());
        feed(&mut p, &mut s, &tone(1.5));
        assert_eq!(s.finish(&mut p).unwrap().timings.parts_reused, 0);
        assert_eq!(*asked.lock().unwrap(), ["Ship the build today. Then, tell Sam."]);
    }

    #[test]
    fn a_correction_after_a_cleaned_sentence_gets_the_whole_dictation() {
        let (mut p, asked) = talking(vec!["Let's meet on Tuesday.", "Actually, no, make it Wednesday."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        // The model sees the mistake and its correction together, as it
        // does with the setting off.
        assert!(asked.lock().unwrap().contains(&"Let's meet on Tuesday. Actually, no, make it Wednesday.".to_string()));
        assert_eq!(r.text, "Let's meet on Tuesday. Actually, no, make it Wednesday.");
    }

    /// Everything the model was asked, with cleaning while talking on or
    /// off. A part may still be on its way in the background.
    fn all_asked(texts: Vec<&'static str>, on: bool) -> Vec<String> {
        let (mut p, asked) = talking(texts, on, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        s.finish(&mut p).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let all = asked.lock().unwrap().clone();
        all
    }

    #[test]
    fn corrections_that_reach_back_get_the_whole_dictation() {
        for (first, second) in [
            ("Um, let's meet on Monday.", "No, I meant Tuesday."),
            ("Um, book the big room.", "Wait, the small one."),
            ("Um, the build is failing because.", "The build is failing because the cache key is wrong."),
            ("Um, send the draft to Sam.", "Make that Brian, sorry."),
            ("Um, call the vendor today.", "Oops, tomorrow."),
            ("Um, the demo is at three.", "Change it to four."),
        ] {
            let off = all_asked(vec![first, second], false);
            assert_eq!(off.len(), 1);
            assert!(off[0].contains(&second[..6]), "{off:?}");
            assert!(all_asked(vec![first, second], true).contains(&off[0]), "{first} / {second}");
        }
    }

    #[test]
    fn only_words_that_point_back_count_as_reaching_back() {
        let before = "We booked the hotel for Monday.";
        for after in [
            "No, I meant Tuesday.",
            "Monday, no, Tuesday.",
            "Wait, the other hotel.",
            "Actually make it the Hilton.",
            "Make that two rooms.",
            "Change it to Friday.",
            "Oops, I meant Friday.",
            "Scratch that.",
            "Not that one, the bigger one.",
            "The previous one was better.",
            "Forget the hotel.",
            "We booked the hotel for Monday and the car too.",
        ] {
            assert!(reaches_back(before, after), "{after}");
        }
        for after in [
            "There was no one at the desk.",
            "It had no doubt been raining.",
            "The room above the lobby was quiet.",
            "I would rather walk than drive.",
            "She had been there earlier that year.",
            "The previous owner left a note.",
        ] {
            assert!(!reaches_back(before, after), "{after}");
        }
    }

    #[test]
    fn scratch_that_after_a_cleaned_sentence_still_takes_it_back() {
        let (mut p, _) = talking(vec!["Ship it Friday.", "Scratch that."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.insert, "");
    }

    #[test]
    fn a_correction_inside_the_first_sentence_keeps_the_fast_path() {
        let (mut p, asked) = talking(vec!["Send it to Sam, actually Brian.", "Then, um, book the room."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        s.finish(&mut p).unwrap();
        assert_eq!(*asked.lock().unwrap(), ["Send it to Sam, actually Brian.", "Then, book the room."]);
    }

    #[test]
    fn a_sentence_that_carries_on_is_cleaned_with_what_follows() {
        let (mut p, asked) = talking(vec!["We shipped the build.", "and then, um, told Sam."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        assert!(asked.lock().unwrap().contains(&"We shipped the build and then, told Sam.".to_string()));
        assert_eq!(r.text, "We shipped the build and then, told Sam.");
    }

    fn invents_at_the_end(text: &str) -> Result<String, CleanupError> {
        Ok(if text.starts_with("Then") { "Then tell Sam all about the weather in Paris this week.".into() } else { text.into() })
    }

    #[test]
    fn a_piece_the_guardrail_rejects_means_the_whole_is_cleaned_again() {
        let (mut p, asked) = talking(vec!["Um, ship the build today.", "Then, um, tell Sam."], true, invents_at_the_end);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(asked.lock().unwrap().last().unwrap(), "Ship the build today. Then, tell Sam.");
        assert_eq!(r.text, "Ship the build today. Then, tell Sam.");
    }

    /// Fails on anything about shipping, the whole dictation included.
    fn fails_on_shipping(text: &str) -> Result<String, CleanupError> {
        if text.contains("hip") {
            Err(CleanupError::Request("busy".into()))
        } else {
            Ok(text.into())
        }
    }

    #[test]
    fn a_piece_that_failed_in_the_background_means_the_whole_is_cleaned() {
        let (mut p, asked) = talking(vec!["Um, ship the build today.", "Then, um, tell Sam."], true, fails_on_shipping);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(asked.lock().unwrap().last().unwrap(), "Ship the build today. Then, tell Sam.");
        // The whole failed too, as it would have with the setting off.
        assert_eq!(r.fallback_reason.as_deref().map(|r| r.contains("busy")), Some(true));
    }

    /// Drops the word before the pause, as a model taking out a false start does.
    fn drops_the_false_start(text: &str) -> Result<String, CleanupError> {
        Ok(text.replace("send the invoice to Brian", "send it to Brian"))
    }

    #[test]
    fn a_false_start_at_a_pause_inside_a_part_can_go() {
        // The pause marks where the speaker may have started over, so the
        // part's guardrail lets the model take words out there, as the
        // whole's does.
        let (mut p, asked) =
            talking(vec!["Um, can you send the invoice... to Brian today?", "Then, um, tell Sam."], true, drops_the_false_start);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(1.5)].concat());
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.timings.parts_reused, 1, "{:?}", asked.lock().unwrap());
        assert!(!r.text.contains("invoice"), "{}", r.text);
    }

    #[test]
    fn a_forced_piece_loses_a_sentence_echoed_from_earlier() {
        let (mut p, _) = talking(
            vec!["I have the app working on my laptop now.", "And then I tried it again. I have the app working on my laptop now."],
            true,
            same,
        );
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8), tone(17.0), quiet(0.04), tone(4.0)].concat());
        assert_eq!(s.committed(), "I have the app working on my laptop now. And then I tried it again.");
    }

    #[test]
    fn talking_without_a_pause_is_split_once_it_runs_long() {
        let (mut p, _) = talking(vec!["First part of a long run", "and the rest of it."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        // Only a gap between two words to cut at.
        feed(&mut p, &mut s, &[tone(17.0), quiet(0.04), tone(4.0)].concat());
        assert_eq!(s.committed(), "First part of a long run", "split by force, around 18 s in");
        feed(&mut p, &mut s, &quiet(0.3));
        assert_eq!(s.finish(&mut p).unwrap().raw, "First part of a long run and the rest of it.");

        // With the setting off it's left as it is today.
        let (mut p, _) = talking(vec!["All of it in one go."], false, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(17.0), quiet(0.04), tone(4.0)].concat());
        assert_eq!(s.committed(), "");

        // Never inside a word: with no gap at all, nothing is cut.
        let (mut p, _) = talking(vec!["All of it in one go."], true, same);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(21.0));
        assert_eq!(s.committed(), "");
    }

    fn exclaims(text: &str) -> Result<String, CleanupError> {
        Ok(text.replace('.', "!"))
    }

    #[test]
    fn the_pill_shows_cleaned_sentences_once_they_are_ready() {
        let (mut p, asked) = talking(vec!["Um, ship the build today.", "Then tell Sam."], true, exclaims);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.8)].concat());
        asked_by_now(&asked, 1);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(s.live_text().settled, "Ship the build today!");
    }

    #[test]
    fn session_drops_phantom_chunks() {
        let (mut p, _) = chunked(vec!["Thank you.", "Ship it."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.2), quiet(0.6), tone(1.0)].concat());
        assert_eq!(s.finish(&mut p).unwrap().raw, "Ship it.");
    }

    #[test]
    fn session_keeps_short_chunks_of_real_speech() {
        // Transcribed ahead at the pause, from that chunk alone.
        let (mut p, preceding) = chunked(vec!["Send the draft to Sam."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.2), quiet(0.6)].concat());
        assert_eq!(s.finish(&mut p).unwrap().raw, "Send the draft to Sam.");
        assert_eq!(preceding.lock().unwrap().len(), 1);
    }

    #[test]
    fn session_drops_chunks_with_more_words_than_sound() {
        let long = "What is the difference between the PR and the PR, really?";
        // A chunk transcribed ahead at a pause.
        let (mut p, preceding) = chunked(vec![long]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.0), quiet(0.6)].concat());
        assert_eq!(s.finish(&mut p).unwrap().raw, "");
        assert_eq!(preceding.lock().unwrap().len(), 1);
        // The end, transcribed on release.
        let (mut p, _) = chunked(vec![long]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(0.3), quiet(0.6)].concat());
        assert_eq!(s.finish(&mut p).unwrap().raw, "");
    }

    /// Always hears `text`, and says how sure it was that there was no speech.
    struct NoSpeech(f32);
    impl crate::stt::SttEngine for NoSpeech {
        fn name(&self) -> &'static str {
            "no-speech"
        }
        fn transcribe(&mut self, _audio: &[f32], _hints: &SttHints) -> Result<String, SttError> {
            Ok("ship it".into())
        }
        fn last_no_speech(&self) -> Option<f32> {
            Some(self.0)
        }
    }

    #[test]
    fn the_engines_no_speech_reading_reaches_the_result() {
        let mut p = Pipeline::new(Box::new(NoSpeech(0.42)), VocabIndex::in_memory().unwrap(), CleanupMode::Raw);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().no_speech, Some(0.42));
        assert_eq!(p.dictate(&quiet(1.0), &DictationContext::default()).unwrap().no_speech, None);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &[tone(1.2), quiet(0.6), tone(1.0)].concat());
        assert_eq!(s.finish(&mut p).unwrap().no_speech, Some(0.42));
    }

    #[test]
    fn short_session_matches_dictate() {
        let audio = [speech(), quiet(0.2)].concat();
        let ctx = DictationContext { text_before: "I think ".into(), ..Default::default() };
        let mut p = pipeline("um so the bin ju build is is green", CleanupMode::FilterOnly);
        let expected = p.dictate(&audio, &ctx).unwrap();
        let mut s = p.begin_dictation(&ctx).unwrap();
        feed(&mut p, &mut s, &audio);
        let r = s.finish(&mut p).unwrap();
        assert_eq!((r.raw, r.filtered, r.text, r.insert), (expected.raw, expected.filtered, expected.text, expected.insert));
        assert_eq!(r.timings.stt_live_ms, 0);
    }

    #[test]
    fn silent_session_produces_nothing() {
        let (mut p, preceding) = chunked(vec!["Thank you for watching, see you next time."]);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &quiet(3.0));
        let r = s.finish(&mut p).unwrap();
        assert_eq!((r.raw.as_str(), r.insert.as_str()), ("", ""));
        assert!(preceding.lock().unwrap().is_empty());
    }

    #[test]
    fn fits_text_to_cursor() {
        let ctx = |before: &str| DictationContext { text_before: before.into(), ..Default::default() };
        assert_eq!(fit_to_cursor("We should ship.", &ctx("")), "We should ship.");
        assert_eq!(fit_to_cursor("We should ship.", &ctx("Done.")), " We should ship.");
        assert_eq!(fit_to_cursor("We should ship.", &ctx("Done. ")), "We should ship.");
        assert_eq!(fit_to_cursor("We should ship", &ctx("I think ")), "we should ship");
        assert_eq!(fit_to_cursor("Priya agreed", &ctx("and then ")), "Priya agreed");
    }

    #[test]
    fn expands_a_snippet_in_the_insert_only() {
        let p = pipeline("Grab a time on my calendar link, thanks.", CleanupMode::FilterOnly);
        let mut p = with_snippet(p, "my calendar link", "https://cal.com/rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "Grab a time on https://cal.com/rory, thanks.");
        assert_eq!(r.text, "Grab a time on my calendar link, thanks.");
        assert_eq!(r.expanded_snippets, 1);
    }

    #[test]
    fn expand_and_fit_is_the_last_step_on_its_own() {
        let p = with_snippet(pipeline("", CleanupMode::FilterOnly), "my calendar link", "https://cal.com/rory");
        let ctx = DictationContext { text_before: "I think".into(), ..DictationContext::default() };
        let (fitted, triggers) = p.expand_and_fit("We can use my calendar link, thanks.", "", &ctx);
        assert_eq!(fitted.insert, " we can use https://cal.com/rory, thanks.");
        assert_eq!(triggers, ["my calendar link"]);
        // Snippet text at the start goes in as saved.
        let (fitted, _) = p.expand_and_fit("My calendar link", "", &ctx);
        assert_eq!(fitted.insert, " https://cal.com/rory");
    }

    #[test]
    fn no_snippets_means_no_change() {
        let mut p = pipeline("Grab a time on my calendar link, thanks.", CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.expanded_snippets), ("Grab a time on my calendar link, thanks.", 0));
    }

    #[test]
    fn a_model_that_keeps_the_trigger_is_used() {
        let p = pipeline("So um grab a time on my calendar link, thanks.", CleanupMode::Cloud)
            .with_cleaner(Box::new(Echo("Grab a time on my calendar link. Thanks.")));
        let mut p = with_snippet(p, "my calendar link", "https://cal.com/rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
        assert_eq!(r.insert, "Grab a time on https://cal.com/rory. Thanks.");
    }

    #[test]
    fn a_model_that_rewords_the_trigger_is_dropped() {
        let p = pipeline("So grab a time on my calendar link, thanks.", CleanupMode::Cloud)
            .with_cleaner(Box::new(Echo("Grab a time on the link in my calendar. Thanks.")));
        let mut p = with_snippet(p, "my calendar link", "https://cal.com/rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner, None);
        assert_eq!(r.fallback_reason.as_deref(), Some("cleanup changed a snippet trigger"));
        assert_eq!(r.insert, "So grab a time on https://cal.com/rory, thanks.");
    }

    #[test]
    fn clean_text_never_reaches_the_model() {
        // The echo would change the text if it were asked.
        let mut p = pipeline("Are there vehicles?", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Something else entirely.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.text.as_str(), r.cleaner, r.fallback_reason), ("Are there vehicles?", None, None));
        assert!(r.skipped_cleanup);

        // So is anything the rule-based filter had to touch.
        let mut p =
            pipeline("Can you, um, send me the deck?", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Can you send me the deck?")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.text.as_str(), r.skipped_cleanup), ("Can you send me the deck?", false));

        // A filler is the model's call.
        let mut p = pipeline("I mean, are there vehicles?", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Are there vehicles?")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.text.as_str(), r.cleaner.as_deref(), r.skipped_cleanup), ("Are there vehicles?", Some("echo"), false));
    }

    fn in_app(app_id: &str) -> DictationContext {
        DictationContext { app_id: app_id.into(), ..Default::default() }
    }

    #[test]
    fn a_command_never_reaches_the_model() {
        // The echo is what a model made of it before: one word, no slash.
        let mut p = pipeline("Slash goal clear.", CleanupMode::Cloud).with_cleaner(Box::new(Echo("GoalClear")));
        let r = p.dictate(&speech(), &in_app("com.anthropic.claudefordesktop")).unwrap();
        assert_eq!((r.insert.as_str(), r.cleaner, r.skipped_cleanup), ("/goal clear", None, true));
        assert_eq!(r.app_families[0], "agents");

        let mut p = pipeline("Git rebase dash i.", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Git rebase I.")));
        let r = p.dictate(&speech(), &in_app("com.apple.Terminal")).unwrap();
        assert_eq!((r.insert.as_str(), r.skipped_cleanup), ("git rebase -i", true));

        // The same words in Mail are a sentence, and the model's to clean.
        let mut p = pipeline("Slash goal clear.", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Slash goal clear.")));
        let r = p.dictate(&speech(), &in_app("com.apple.mail")).unwrap();
        assert_eq!((r.insert.as_str(), r.skipped_cleanup), ("Slash goal clear.", true));
    }

    #[test]
    fn whisper_expects_code_keywords_in_an_editor_only() {
        let p = pipeline("", CleanupMode::FilterOnly);
        let editor = p.dictation_hints(&in_app("com.microsoft.VSCode")).unwrap().vocabulary;
        // The user's own terms first, then the keywords.
        assert_eq!(&editor[..4], ["Binju", "def", "const", "let"], "{editor:?}");
        // The family's own terms still follow.
        assert!(editor.contains(&"TypeScript".to_string()), "{editor:?}");
        let mail = p.dictation_hints(&in_app("com.apple.mail")).unwrap().vocabulary;
        assert!(!mail.contains(&"def".to_string()), "{mail:?}");
        // A coding agent's pane is prose: no keywords there.
        let agent = p.dictation_hints(&in_app("com.anthropic.claudefordesktop")).unwrap().vocabulary;
        assert!(!agent.contains(&"def".to_string()), "{agent:?}");
    }

    #[test]
    fn mail_gets_its_greeting_and_sign_off_laid_out() {
        let mut p = pipeline("Hi Sam, the file is attached. Thanks, Ryan.", CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &in_app("com.apple.mail")).unwrap();
        assert_eq!(r.text, "Hi Sam,\n\nThe file is attached.\n\nThanks,\nRyan");
        assert_eq!(r.insert, r.text);

        // The model's text gets the same layout.
        let mut p = pipeline("Hi Sam, um, the file is attached. Thanks, Ryan.", CleanupMode::Cloud)
            .with_cleaner(Box::new(Echo("Hi Sam, the file is attached. Thanks, Ryan.")));
        let r = p.dictate(&speech(), &in_app("com.apple.mail")).unwrap();
        assert_eq!((r.text.as_str(), r.cleaner.as_deref()), ("Hi Sam,\n\nThe file is attached.\n\nThanks,\nRyan", Some("echo")));
    }

    #[test]
    fn a_chat_message_loses_its_last_full_stop() {
        let mut p = pipeline("See you at five.", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &in_app("com.tinyspeck.slackmacgap")).unwrap().text, "See you at five");
        // A command is typed as the rules wrote it.
        let slash = "Slash remind me to call Sam.";
        let mut p = pipeline(slash, CleanupMode::FilterOnly);
        let casual = p.dictate(&speech(), &in_app("com.tinyspeck.slackmacgap")).unwrap();
        let mut p = pipeline(slash, CleanupMode::FilterOnly);
        let unstyled =
            p.dictate(&speech(), &DictationContext { style: Some(Style::Professional), ..in_app("com.tinyspeck.slackmacgap") }).unwrap();
        assert!(casual.text.starts_with("/remind"), "{}", casual.text);
        assert_eq!(casual.text, unstyled.text);
    }

    #[test]
    fn a_chat_message_dictated_in_two_goes_keeps_its_sentences_apart() {
        let slack = |before: &str| DictationContext { text_before: before.into(), ..in_app("com.tinyspeck.slackmacgap") };
        let mut p = pipeline("Can you bring snacks?", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &slack("See you at five")).unwrap().insert, ". Can you bring snacks?");
        // A mention or a short opener isn't a finished sentence.
        let mut p = pipeline("Can you review this?", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &slack("@Sam")).unwrap().insert, " can you review this?");
        // Outside chat and notes, nothing changes.
        let doc = DictationContext { text_before: "See you at five".into(), ..in_app("notion.id") };
        let mut p = pipeline("Can you bring snacks?", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &doc).unwrap().insert, " can you bring snacks?");
    }

    #[test]
    fn a_chosen_style_is_laid_out_with_app_knowledge_off() {
        let mut p = pipeline("Hi Sam, the file is attached. Thanks, Ryan.", CleanupMode::FilterOnly);
        p.apps.enabled = false;
        let ctx = DictationContext { style: Some(Style::Email), ..in_app("com.apple.mail") };
        assert_eq!(p.dictate(&speech(), &ctx).unwrap().text, "Hi Sam,\n\nThe file is attached.\n\nThanks,\nRyan");
    }

    #[test]
    fn a_snippet_ending_a_chat_message_still_expands() {
        let p = pipeline("Grab a time on my calendar link.", CleanupMode::FilterOnly);
        let mut p = with_snippet(p, "my calendar link", "https://cal.com/rory");
        let r = p.dictate(&speech(), &in_app("com.tinyspeck.slackmacgap")).unwrap();
        assert_eq!((r.insert.as_str(), r.expanded_snippets), ("Grab a time on https://cal.com/rory", 1));
    }

    #[test]
    fn notes_keep_their_lines_apart() {
        let mut p = pipeline("Bullet point call the landlord. Bullet point renew passport.", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &in_app("com.apple.Notes")).unwrap().text, "- Call the landlord\n- Renew passport");
        // No joining of short sentences into one.
        let mut p = pipeline("Call mom. But not today.", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &in_app("com.apple.Notes")).unwrap().text, "Call mom. But not today.");
    }

    #[test]
    fn a_model_that_spells_a_flag_back_out_is_dropped() {
        let spoken = "So um run it with dash dash force";
        let mut p = pipeline(spoken, CleanupMode::Cloud).with_cleaner(Box::new(Echo("Run it with force.")));
        let r = p.dictate(&speech(), &in_app("com.apple.Terminal")).unwrap();
        assert_eq!(r.text, "So run it with --force");
        assert!(r.fallback_reason.unwrap().contains("changed a command or symbol"));

        let mut p = pipeline(spoken, CleanupMode::Cloud).with_cleaner(Box::new(Echo("Run it with --force.")));
        let r = p.dictate(&speech(), &in_app("com.apple.Terminal")).unwrap();
        assert_eq!((r.text.as_str(), r.cleaner.as_deref()), ("Run it with --force.", Some("echo")));
    }

    #[test]
    fn app_rules_work_with_spoken_commands_and_the_cursor() {
        let mut p = pipeline("Slash clear. Send it.", CleanupMode::FilterOnly);
        p.send_command = true;
        let r = p.dictate(&speech(), &in_app("com.anthropic.claudefordesktop")).unwrap();
        assert_eq!((r.insert.as_str(), r.press_enter), ("/clear", true));

        // A mention after text already in the box still gets its space.
        let mut p = pipeline("At Priya can you look?", CleanupMode::FilterOnly);
        let ctx = DictationContext { text_before: "Done.".into(), ..in_app("com.tinyspeck.slackmacgap") };
        assert_eq!(p.dictate(&speech(), &ctx).unwrap().insert, " @Priya can you look?");
    }

    #[test]
    fn the_speech_engine_hears_about_the_app_and_the_user() {
        let p = pipeline("", CleanupMode::FilterOnly);
        let hints = p.dictation_hints(&in_app("com.apple.Terminal")).unwrap().vocabulary;
        assert_eq!(hints[0], "Binju");
        assert!(hints.contains(&"kubectl".to_string()));
        assert!(hints.len() <= VOCAB_PER_DICTATION);
        // Nothing from a family in an app no family lists.
        assert_eq!(p.dictation_hints(&in_app("com.example.unknown")).unwrap().vocabulary, ["Binju"]);
    }

    #[test]
    fn raw_mode_leaves_triggers_alone() {
        let p = pipeline("grab a time on my calendar link", CleanupMode::Raw);
        let mut p = with_snippet(p, "my calendar link", "https://cal.com/rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.expanded_snippets), ("grab a time on my calendar link", 0));
    }

    #[test]
    fn snippet_text_at_the_start_keeps_its_capital() {
        let p = pipeline("Team intro line.", CleanupMode::FilterOnly);
        let mut p = with_snippet(p, "team intro line", "The FnSpeak team builds dictation");
        let ctx = DictationContext { text_before: "I think ".into(), ..Default::default() };
        let r = p.dictate(&speech(), &ctx).unwrap();
        // "The" is a word fit_to_cursor would lowercase mid-sentence.
        assert_eq!(r.insert, "The FnSpeak team builds dictation.");
    }

    #[test]
    fn spoken_commands_still_work_after_a_snippet() {
        let p = pipeline("Here is my calendar link. New line.", CleanupMode::FilterOnly);
        let mut p = with_snippet(p, "my calendar link", "https://cal.com/rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "Here is https://cal.com/rory.\n");
    }
    #[test]
    fn a_hinted_name_written_as_a_script_tag_is_taken_off() {
        let hints = vec!["Sam Rivera".to_string(), "Priya".to_string()];
        assert_eq!(strip_name_tag("Sam Rivera: and then this is the portal.", &hints), ("And then this is the portal.".to_string(), 2));
        assert_eq!(strip_name_tag("priya: Azure.", &hints), ("Azure.".to_string(), 1));
        assert_eq!(strip_name_tag("Sam Rivera:", &hints), (String::new(), 2));
        assert_eq!(strip_name_tag("Sam Rivera, M.D.: it writes the wording.", &hints), ("It writes the wording.".to_string(), 3));
        // Said, not invented: left alone.
        for text in ["Sam Rivera said the portal is up.", "Note: the portal is up.", "Here is the thing: Priya is out.", "No tag here."] {
            assert_eq!(strip_name_tag(text, &hints), (text.to_string(), 0));
        }
    }

    #[test]
    fn a_piece_that_carries_on_a_sentence_loses_the_stop_before_it() {
        let mut text = String::new();
        for piece in [
            "Drafting proposals for customers.",
            "that have agreed to sign.",
            "Once they drop it...",
            "a document is sent.",
            "Then payment.",
        ] {
            join(&mut text, piece);
        }
        assert_eq!(text, "Drafting proposals for customers that have agreed to sign. Once they drop it a document is sent. Then payment.");
    }

    #[test]
    fn a_pause_at_the_end_of_a_piece_follows_the_ellipsis_rule() {
        let mut text = String::new();
        for piece in ["We waited...", "Then it rained…", "and stopped...", "0...5", "next..."] {
            join(&mut text, piece);
        }
        // The last piece's own ellipsis is left for `clean`.
        assert_eq!(text, "We waited. Then it rained and stopped 0...5 next...");
    }

    #[test]
    fn pause_ellipses_never_reach_the_text() {
        let said = "We waited... then we went home... Then it rained...";
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "We waited then we went home. Then it rained.");
        assert_eq!(r.raw, said);
        // Nor from a cleanup model that kept them.
        let mut p = pipeline("we waited... then we went home... Then it rained...", CleanupMode::Cloud)
            .with_cleaner(Box::new(Echo("We waited... then we went home... Then it rained...")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "We waited then we went home. Then it rained.");
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
    }

    #[test]
    fn a_dictation_with_a_pause_mid_sentence_goes_to_the_model() {
        // The pause is where the speaker started over; with the marks gone
        // the text looks clean, but only the model can take the false start out.
        let said = "Do I have to... how am I supposed to use a vault? Am I supposed to... Do I need to pull every time?";
        let mut p = pipeline(said, CleanupMode::Local)
            .with_cleaner(Box::new(Echo("How am I supposed to use a vault? Do I need to pull every time?")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert!(!r.skipped_cleanup);
        assert_eq!(r.text, "How am I supposed to use a vault? Do I need to pull every time?");
        // A pause only at the end is no false start.
        let mut p = pipeline("That sounds good to me...", CleanupMode::Local).with_cleaner(Box::new(Echo("never asked")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert!(r.skipped_cleanup);
        assert_eq!(r.text, "That sounds good to me.");
    }

    #[test]
    fn pause_ellipses_go_in_coding_tools_and_stay_in_raw_mode() {
        // Talking to a coding agent is mostly sentences ("You can push the...
        // or merge"); code's own ellipses aren't placed like a pause.
        let code = DictationContext { style: Some(Style::Code), ..Default::default() };
        let mut p = pipeline("You can push the... or merge the updates", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &code).unwrap().text, "You can push the or merge the updates");
        let mut p = pipeline("for i in 0...5 and call f(...)", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &code).unwrap().text, "for i in 0...5 and call f(...)");
        let casual = DictationContext { style: Some(Style::Casual), ..Default::default() };
        let mut p = pipeline("sounds good...", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &casual).unwrap().text, "sounds good");
        let mut p = pipeline("We waited... then left...", CleanupMode::Raw);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().text, "We waited... then left...");
    }

    /// Records the transcript the cleanup model is handed, and answers with
    /// `.1`.
    struct Peek(Arc<Mutex<String>>, &'static str);
    impl Cleaner for Peek {
        fn name(&self) -> String {
            "peek".into()
        }
        fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
            *self.0.lock().unwrap() = req.transcript.to_string();
            Ok(self.1.to_string())
        }
    }

    fn no_dash(text: &str) -> bool {
        !text.contains(['—', '–', '―', '‒'])
    }

    #[test]
    fn dashes_from_the_recognizer_never_reach_the_text() {
        let said = "because I feel like if— The keyboard. Okay, so we start with the keys.";
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "because I feel like if. The keyboard. Okay, so we start with the keys.");
        assert_eq!(r.raw, said);
        assert!(no_dash(&r.insert), "{}", r.insert);
        let mut p = pipeline("the report — the long one — is done and open 9–5 on pages 5–10", CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "the report, the long one, is done and open 9-5 on pages 5-10");
    }

    #[test]
    fn dashes_from_the_cleanup_model_never_reach_the_text() {
        let said = "the report the long one is done and we could go or not";
        let mut p =
            pipeline(said, CleanupMode::Cloud).with_cleaner(Box::new(Echo("The report — the long one — is done, and we could go—or not.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
        assert_eq!(r.text, "The report, the long one, is done, and we could go, or not.");
        // A break-off the model wrote with a dash ends the broken sentence.
        let said = "this tracks with what we know we are fully booked";
        let mut p = pipeline(said, CleanupMode::Local).with_cleaner(Box::new(Echo("This tracks with what we know— We're fully booked —")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
        assert_eq!(r.text, "This tracks with what we know. We're fully booked.");
    }

    #[test]
    fn the_cleanup_model_is_not_handed_dashes() {
        let seen = Arc::new(Mutex::new(String::new()));
        let said = "So I was going to—I wanted to ask about the shift — the late one — tomorrow";
        let mut p = pipeline(said, CleanupMode::Cloud)
            .with_cleaner(Box::new(Peek(Arc::clone(&seen), "I wanted to ask about the shift, the late one, tomorrow.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen, "So I was going to, I wanted to ask about the shift, the late one, tomorrow");
        // The guardrail still lets the model drop the opener given up on.
        assert_eq!(r.cleaner.as_deref(), Some("peek"), "{:?}", r.fallback_reason);
        assert_eq!(r.text, "I wanted to ask about the shift, the late one, tomorrow.");
    }

    #[test]
    fn a_dash_break_lets_the_model_drop_what_was_broken_off() {
        // As after a pause: the guardrail lets the model take out the words
        // the speaker gave up on.
        let said = "We should probably move the meeting— Thursday works better for everyone.";
        let mut p = pipeline(said, CleanupMode::Local).with_cleaner(Box::new(Echo("Thursday works better for everyone.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("echo"), "{:?}", r.fallback_reason);
        assert_eq!(r.text, "Thursday works better for everyone.");
        // Only those words: dropping any after the break is turned down.
        let mut p = pipeline(said, CleanupMode::Local).with_cleaner(Box::new(Echo("Thursday works better.")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner, None);
        assert!(r.fallback_reason.as_deref().is_some_and(|f| f.contains("dropped")), "{:?}", r.fallback_reason);
        // A range is no break: a clean dictation still skips the model.
        let mut p = pipeline("We're open 9–5 on weekdays.", CleanupMode::Local).with_cleaner(Box::new(Echo("never asked")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert!(r.skipped_cleanup);
        assert_eq!(r.text, "We're open 9-5 on weekdays.");
    }

    #[test]
    fn an_aside_or_a_carried_on_sentence_lets_no_words_go() {
        // An aside between dashes, or a dash where the sentence carries on,
        // is checked as strictly as any dictation: a model that drops a
        // spoken word is turned down and the rules' text is typed.
        for (said, answer, rules) in [
            (
                "the report — the long one — is done and we can ship it tomorrow",
                "The long one is done and we can ship it tomorrow.",
                "the report, the long one, is done and we can ship it tomorrow",
            ),
            (
                "we could go—or wait until Friday and then decide",
                "We could go and then decide.",
                "we could go, or wait until Friday and then decide",
            ),
            (
                "the report — Sarah's one — is done and we can ship it",
                "Sarah's one is done and we can ship it.",
                "the report, Sarah's one, is done and we can ship it",
            ),
        ] {
            let mut p = pipeline(said, CleanupMode::Cloud).with_cleaner(Box::new(Echo(answer.to_string().leak())));
            p.always_model = true;
            let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
            assert_eq!(r.cleaner, None, "{said:?}");
            assert!(r.fallback_reason.as_deref().is_some_and(|f| f.contains("dropped")), "{said:?} {:?}", r.fallback_reason);
            assert_eq!(r.text, rules);
        }
        // Nor does an aside send a clean dictation to the model.
        let mut p = pipeline("The report — the long one — is done.", CleanupMode::Local).with_cleaner(Box::new(Echo("never asked")));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert!(r.skipped_cleanup, "{:?}", r.cleaner);
        assert_eq!(r.text, "The report, the long one, is done.");
    }

    #[test]
    fn dashes_stay_in_coding_tools_and_raw_mode() {
        let code = DictationContext { style: Some(Style::Code), ..Default::default() };
        let said = "run it with --force — then push to main–dev";
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &code).unwrap().text, said);
        // A coding tool's family keeps them whatever style the user picked.
        let terminal = DictationContext { app_id: "com.apple.Terminal".into(), style: Some(Style::Professional), ..Default::default() };
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &terminal).unwrap().text, said);
        let mut p = pipeline("We waited — then left—", CleanupMode::Raw);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().text, "We waited — then left—");
    }

    #[test]
    fn a_dash_at_the_end_ends_the_text_as_a_pause_would() {
        let casual = DictationContext { style: Some(Style::Casual), ..Default::default() };
        let mut p = pipeline("sounds good—", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &casual).unwrap().text, "sounds good");
        let mut p = pipeline("We shipped it—", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().insert, "We shipped it.");
        // Trailing off mid-clause leaves the sentence open, as after "...".
        let mut p = pipeline("I need to go to the—", CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().insert, "I need to go to the");
    }

    #[test]
    fn snippet_text_keeps_its_dashes() {
        let p = pipeline("Thanks for the notes. rory sign off", CleanupMode::FilterOnly);
        let mut p = with_snippet(p, "rory sign off", "Best — Rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert!(r.insert.ends_with("Best — Rory"), "{}", r.insert);
    }

    /// A full stop, question mark or exclamation mark, then a word in lower
    /// case: what nobody means to type in prose.
    fn stop_then_lower(text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        chars.windows(3).any(|w| matches!(w[0], '.' | '?' | '!') && w[1] == ' ' && w[2].is_lowercase())
    }

    #[test]
    fn no_pause_mark_ends_up_as_a_stop_before_lower_case() {
        // Every way a recognizer writes a pause mid-sentence, in every style
        // but code, with the rules alone and with a model that hands the
        // text back as it was given or with the stop the user saw.
        let (start, end) = ("The part I kept wondering about", "whether both questions are the same.");
        let stopped = format!("{start}. is {end}");
        for mark in ["— ", " — ", "—", " – ", " - ", " -- ", "... ", "…", "… ", ", ", ". ", " "] {
            for next in ["is", "Is"] {
                let said = format!("{start}{mark}{next} {end}");
                for style in [Style::Professional, Style::Casual, Style::Email, Style::Notes] {
                    let ctx = DictationContext { style: Some(style), ..Default::default() };
                    let mut p = pipeline(&said, CleanupMode::FilterOnly);
                    let text = p.dictate(&speech(), &ctx).unwrap().text;
                    assert!(!stop_then_lower(&text), "rules {style:?} {said:?} -> {text:?}");
                    for answer in [said.as_str(), stopped.as_str()] {
                        let mut p = pipeline(&said, CleanupMode::Cloud).with_cleaner(Box::new(Echo(answer.to_string().leak())));
                        p.always_model = true;
                        let text = p.dictate(&speech(), &ctx).unwrap().text;
                        assert!(!stop_then_lower(&text), "model {style:?} {said:?} answer {answer:?} -> {text:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_stray_stop_goes_whichever_step_wrote_it() {
        let said = "What we never settled on. is two separate things being asked.";
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        assert_eq!(
            p.dictate(&speech(), &DictationContext::default()).unwrap().text,
            "What we never settled on is two separate things being asked."
        );
        let said = "what we never settled on is two separate things being asked";
        let mut p = pipeline(said, CleanupMode::Cloud)
            .with_cleaner(Box::new(Echo("What we never settled on. is two separate things being asked.")));
        p.always_model = true;
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("echo"), "{:?}", r.fallback_reason);
        assert_eq!(r.text, "What we never settled on is two separate things being asked.");
    }

    #[test]
    fn stray_stops_stay_in_coding_tools_raw_mode_and_snippets() {
        let said = "Check the value. then run it again.";
        let code = DictationContext { style: Some(Style::Code), ..Default::default() };
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &code).unwrap().text, said);
        let terminal = DictationContext { app_id: "com.apple.Terminal".into(), style: Some(Style::Professional), ..Default::default() };
        let mut p = pipeline(said, CleanupMode::FilterOnly);
        assert_eq!(p.dictate(&speech(), &terminal).unwrap().text, said);
        let mut p = pipeline(said, CleanupMode::Raw);
        assert_eq!(p.dictate(&speech(), &DictationContext::default()).unwrap().text, said);
        let p = pipeline("Thanks for the notes. rory sign off", CleanupMode::FilterOnly);
        let mut p = with_snippet(p, "rory sign off", "Best. rory");
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert!(r.insert.ends_with("Best. rory"), "{}", r.insert);
    }

    // FnSpeak Cloud, against a stand-in for the server and the speech host.

    use crate::hosted::testing::{Play, StandIn};
    use crate::hosted::{HostedConfig, HostedSpeech};

    /// Speech-to-text that counts its calls: the cloud route must not use it.
    struct Counted(std::sync::Arc<std::sync::atomic::AtomicUsize>, &'static str);
    impl crate::stt::SttEngine for Counted {
        fn name(&self) -> &'static str {
            "counted"
        }
        fn transcribe(&mut self, _audio: &[f32], _hints: &SttHints) -> Result<String, SttError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.1.to_string())
        }
    }

    fn cloud(local: &'static str, host: &StandIn) -> (Pipeline, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let calls = std::sync::Arc::default();
        let mut p =
            Pipeline::new(Box::new(Counted(std::sync::Arc::clone(&calls), local)), VocabIndex::in_memory().unwrap(), CleanupMode::Cloud);
        let hosted =
            HostedSpeech::new(HostedConfig { server_url: host.url.clone(), token: "fst_test".into(), client: "mac".into() }).unwrap();
        p.hosted = Some(hosted.with_base_timeout(Duration::from_millis(800)));
        (p, calls)
    }

    fn host_answering(answer: &str) -> StandIn {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/wake", &[(200, r#"{"ok":true}"#)]);
        host.route("/v1/dictate", &[(200, answer)]);
        host
    }

    fn calls(c: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> usize {
        c.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn cloud_inserts_the_hosts_answer() {
        let host = host_answering(
            r#"{"text":"So I think we should ship it on Friday.","raw":"so um I think we should we should ship it on friday","cleaned":true}"#,
        );
        let (mut p, local) = cloud("local words", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "So I think we should ship it on Friday.");
        assert_eq!(r.raw, "so um I think we should we should ship it on friday");
        assert_eq!(r.cleaner.as_deref(), Some("fnspeak-cloud"));
        assert_eq!(r.mode, CleanupMode::Cloud);
        assert_eq!(r.cloud_fallback, None);
        assert_eq!(calls(&local), 0, "speech stays off this Mac");
        assert_eq!(host.hits("/v1/dictate"), 1);
    }

    #[test]
    fn a_cloud_answer_with_dashes_is_typed_without_them() {
        // A host that hasn't the rule yet: this Mac takes them out.
        let host = host_answering(
            r#"{"text":"Because I feel like if— The keyboard. Okay, so the keys — the big ones — go first.","raw":"because I feel like if— The keyboard. Okay, so the keys the big ones go first.","cleaned":true}"#,
        );
        let (mut p, _) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("fnspeak-cloud"), "{:?}", r.fallback_reason);
        assert_eq!(r.insert, "Because I feel like if. The keyboard. Okay, so the keys, the big ones, go first.");
    }

    #[test]
    fn a_cloud_answer_with_a_stray_stop_is_typed_without_it() {
        let host = host_answering(
            r#"{"text":"What we never settled on. is two separate things being asked.","raw":"What we never settled on. is two separate things being asked.","cleaned":true}"#,
        );
        let (mut p, _) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.cleaner.as_deref(), Some("fnspeak-cloud"), "{:?}", r.fallback_reason);
        assert_eq!(r.insert, "What we never settled on is two separate things being asked.");
    }

    #[test]
    fn cloud_is_told_which_app_the_dictation_is_for() {
        let host = host_answering(r#"{"text":"Rename it.","raw":"rename it","cleaned":true}"#);
        let (mut p, _) = cloud("", &host);
        let ctx = DictationContext {
            app_id: "com.microsoft.VSCode".into(),
            app_name: "Code".into(),
            window_title: "payroll.rs — acme".into(),
            ..Default::default()
        };
        p.dictate(&speech(), &ctx).unwrap();
        let body = String::from_utf8_lossy(&host.requests("/v1/dictate")[0].body).to_string();
        assert!(body.contains(r#""app_id":"com.microsoft.VSCode""#), "{body}");
        assert!(!body.contains("payroll") && !body.contains("window_title"), "{body}");
    }

    #[test]
    fn a_private_dictation_never_goes_to_the_cloud() {
        let host = host_answering(r#"{"text":"From the host.","raw":"from the host","cleaned":true}"#);
        let (mut p, local) = cloud("um hunter two", &host);
        p.set_offline_cleaner(Some(Box::new(Echo("Hunter two."))));
        let secure = DictationContext { secure: true, ..Default::default() };
        let r = p.dictate(&speech(), &secure).unwrap();
        assert_eq!(r.insert, "Hunter two.");
        assert_eq!(r.cloud_fallback, None, "not a fallback: never tried");
        assert_eq!(calls(&local), 1);
        // A live session the same: no stream, no wake, no upload.
        let mut s = p.begin_dictation(&secure).unwrap();
        s.push(&mut p, &speech()).unwrap();
        assert_eq!(s.finish(&mut p).unwrap().insert, "Hunter two.");
        assert_eq!(p.mode, CleanupMode::Cloud, "the next one goes to the cloud again");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(host.hits("/v1/dictate/pass") + host.hits("/v1/dictate") + host.hits("/wake"), 0);
        assert!(host.streams().is_empty());
    }

    #[test]
    fn an_unsure_private_dictation_may_use_the_host_marked_private() {
        let host = host_answering(r#"{"text":"Hi there.","raw":"hi there","cleaned":true}"#);
        let (mut p, local) = cloud("local words", &host);
        let unsure = DictationContext { secure: true, secure_may_use_host: true, ..Default::default() };
        let r = p.dictate(&speech(), &unsure).unwrap();
        assert_eq!(r.insert, "Hi there.");
        assert_eq!(calls(&local), 0);
        let body = String::from_utf8_lossy(&host.requests("/v1/dictate")[0].body).to_string();
        assert!(body.contains(r#""private":true"#), "{body}");
        let mut p = p.with_history(History::in_memory().unwrap());
        p.dictate(&speech(), &unsure).unwrap();
        assert!(p.history().unwrap().last().unwrap().is_none(), "still kept nowhere");
    }

    #[test]
    fn a_dictation_found_private_late_is_done_here() {
        let host = host_answering(r#"{"text":"Hi.","raw":"hi","cleaned":true}"#);
        let (mut p, local) = cloud("hi", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        s.push(&mut p, &speech()).unwrap();
        s.keep_private();
        s.finish(&mut p).unwrap();
        assert_eq!(calls(&local), 1);
        assert_eq!(host.hits("/v1/dictate"), 0);
    }

    #[test]
    fn cloud_falls_back_to_this_mac_when_the_host_is_down() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(502, r#"{"error":{}}"#)]);
        let (mut p, local) = cloud("um hello there", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "Hello there");
        assert_eq!(r.mode, CleanupMode::FilterOnly);
        assert_eq!(r.cloud_fallback.as_deref(), Some("host_error"));
        assert_eq!(calls(&local), 1);
        assert_eq!(p.mode, CleanupMode::Cloud, "the next dictation tries the cloud again");
    }

    #[test]
    fn cloud_fallback_cleans_with_the_offline_model_when_one_is_loaded() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(502, r#"{"error":{}}"#)]);
        let (mut p, _) = cloud("um so we should we should ship it friday", &host);
        p.set_offline_cleaner(Some(Box::new(Echo("So we should ship it Friday."))));
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "So we should ship it Friday.");
        assert_eq!(r.cleaner.as_deref(), Some("echo"));
        assert_eq!(r.mode, CleanupMode::Local);
        assert_eq!(r.cloud_fallback.as_deref(), Some("host_error"));
        assert_eq!(p.mode, CleanupMode::Cloud, "the next dictation tries the cloud again");
        assert!(p.offline_cleaner.is_some(), "kept for the next time");
        assert!(p.cleaner.is_none(), "the cloud's own cleaner is put back");
    }

    #[test]
    fn cloud_fallback_without_an_offline_model_stays_on_the_filter() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(502, r#"{"error":{}}"#)]);
        let (mut p, _) = cloud("um hello there", &host);
        assert!(p.offline_cleaner.is_none());
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.mode, r.cleaner), ("Hello there", CleanupMode::FilterOnly, None));
    }

    #[test]
    fn cloud_falls_back_without_a_pass() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(402, r#"{"error":{"code":"payment_required"}}"#)]);
        let (mut p, local) = cloud("hello there", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "hello there");
        assert_eq!(r.cloud_fallback.as_deref(), Some("not_on_plan"));
        assert_eq!(calls(&local), 1);
        assert_eq!(host.hits("/v1/dictate"), 0);
    }

    #[test]
    fn cloud_falls_back_when_the_server_is_unreachable() {
        let host = StandIn::start();
        let (mut p, _) = cloud("hello there", &host);
        p.hosted = Some(
            HostedSpeech::new(HostedConfig { server_url: "http://127.0.0.1:9".into(), token: "t".into(), client: "mac".into() }).unwrap(),
        );
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "hello there");
        assert_eq!(r.cloud_fallback.as_deref(), Some("offline"));
    }

    #[test]
    fn a_swear_word_the_host_starred_out_is_written_as_said() {
        let host = host_answering(r#"{"text":"What the f*ck was that?","raw":"um what the f*ck was that","cleaned":true}"#);
        let (mut p, _) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.text.as_str(), r.fallback_reason), ("What the fuck was that?", None));
    }

    #[test]
    fn cloud_answer_that_adds_words_is_not_trusted() {
        let host = host_answering(r#"{"text":"Hello there. Subscribe for more videos.","raw":"um hello there","cleaned":true}"#);
        let (mut p, _) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "Hello there");
        assert!(r.fallback_reason.is_some());
        assert_eq!(r.cleaner, None);
    }

    #[test]
    fn cloud_uncleaned_answer_gets_the_rules() {
        let host = host_answering(r#"{"text":"um hello there","raw":"um hello there","cleaned":false}"#);
        let (mut p, local) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "Hello there");
        assert_eq!(r.cloud_fallback, None);
        assert_eq!(calls(&local), 0);
    }

    #[test]
    fn cloud_cleaned_text_is_used_when_its_raw_reads_clean() {
        // A stream stitched from pieces: each piece ends in a full stop and
        // starts with a capital, so the joined raw text reads as clean. The
        // host merged and cleaned it, and its text is what gets typed.
        let answer = r#"{"text":"Drafting proposals for customers.","raw":"Drafting proposals. For customers.","cleaned":true}"#;
        let host = host_answering(answer);
        let (mut p, _) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(
            (r.insert.as_str(), r.cleaner.as_deref(), r.skipped_cleanup),
            ("Drafting proposals for customers.", Some("fnspeak-cloud"), false)
        );

        // The same through a stream.
        let host = host_streaming(answer);
        let (mut p, _) = cloud("", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(2.0));
        let r = s.finish(&mut p).unwrap();
        assert_eq!((r.insert.as_str(), r.cleaner.as_deref()), ("Drafting proposals for customers.", Some("fnspeak-cloud")));

        // Uncleaned, the raw text still skips the model as before.
        let host =
            host_answering(r#"{"text":"Drafting proposals. For customers.","raw":"Drafting proposals. For customers.","cleaned":false}"#);
        let (mut p, _) = cloud("", &host);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!((r.insert.as_str(), r.cleaner, r.skipped_cleanup), ("Drafting proposals. For customers.", None, true));
    }

    #[test]
    fn cloud_cleaned_text_still_leaves_a_command_alone() {
        let host = host_answering(r#"{"text":"GoalClear","raw":"Slash goal clear.","cleaned":true}"#);
        let (mut p, _) = cloud("", &host);
        let ctx = DictationContext { app_id: "com.anthropic.claudefordesktop".into(), ..Default::default() };
        let r = p.dictate(&speech(), &ctx).unwrap();
        assert_eq!((r.insert.as_str(), r.cleaner, r.skipped_cleanup), ("/goal clear", None, true));
    }

    #[test]
    fn cloud_keeps_spoken_commands() {
        let host = host_answering(
            r#"{"text":"Thanks so much, see you then. Send it.","raw":"Thanks so much, uh, see you then. Send it.","cleaned":true}"#,
        );
        let (mut p, _) = cloud("", &host);
        p.send_command = true;
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "Thanks so much, see you then.");
        assert!(r.press_enter);
        assert_eq!(r.cleaner.as_deref(), Some("fnspeak-cloud"));
    }

    #[test]
    fn cloud_never_sends_silence() {
        let host = host_answering(r#"{"text":"Thank you.","raw":"Thank you.","cleaned":true}"#);
        let (mut p, local) = cloud("", &host);
        let r = p.dictate(&quiet(2.0), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "");
        assert_eq!(host.hits("/v1/dictate"), 0);
        assert_eq!(calls(&local), 0);
    }

    #[test]
    fn cloud_session_sends_one_clip_at_the_end() {
        let host = host_answering(r#"{"text":"First part. Second part.","raw":"first part second part","cleaned":true}"#);
        let (mut p, local) = cloud("local", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        // Long enough, with a long enough pause, that a local session
        // would have cut it in two along the way.
        let mut audio = tone(12.0);
        audio.extend(quiet(1.5));
        audio.extend(tone(3.0));
        feed(&mut p, &mut s, &audio);
        assert_eq!(calls(&local), 0, "nothing transcribed while recording");
        assert_eq!(host.hits("/v1/dictate"), 0);
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.insert, "First part. Second part.");
        assert_eq!(host.hits("/v1/dictate"), 1);
        let sent = &host.requests("/v1/dictate")[0].body;
        let wav = crate::hosted::wav(&audio);
        assert!(sent.windows(64).any(|w| w == &wav[wav.len() - 64..]), "the whole recording was sent");
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.hits("/wake") == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.hits("/wake"), 1, "recording start wakes the host");
    }

    #[test]
    fn cloud_session_falls_back_on_the_whole_clip() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(503, "{}")]);
        let (mut p, local) = cloud("hello from this mac", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(2.0));
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.insert, "hello from this mac");
        assert_eq!(r.cloud_fallback.as_deref(), Some("no_host"));
        assert_eq!(calls(&local), 1);
    }

    fn host_streaming(answer: &str) -> StandIn {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.streaming_pass_body("p"))]);
        host.route("/wake", &[(200, r#"{"ok":true}"#)]);
        host.route("/v1/dictate", &[(200, r#"{"text":"From the upload.","raw":"from the upload","cleaned":true}"#)]);
        host.stream_route(Play::Answer(vec![answer.into()]));
        host
    }

    #[test]
    fn a_latch_while_streaming_drops_the_stream_and_finishes_here() {
        let host = host_streaming(r#"{"text":"From the stream.","raw":"from the stream","cleaned":true}"#);
        let (mut p, local) = cloud("hunter two", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(1.0));
        let _ = host.wait_for_streams(|st| !st.is_empty());
        s.watch().set_privacy(Privacy::Private);
        feed(&mut p, &mut s, &tone(1.0));
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.insert.to_lowercase(), "hunter two", "done here, rules only");
        assert_eq!(calls(&local), 1);
        assert_eq!(host.hits("/v1/dictate"), 0, "nothing uploaded");
        assert!(host.streams()[0].end.is_none(), "the stream never got its end");
    }

    #[test]
    fn a_latch_unsure_with_nothing_here_uploads_marked_private() {
        let host = host_streaming(r#"{"text":"From the stream.","raw":"from the stream","cleaned":true}"#);
        let (mut p, _) = cloud("", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(1.0));
        s.watch().set_privacy(Privacy::PrivateMayUseHost);
        let r = s.finish(&mut p).unwrap();
        assert_eq!(r.insert, "From the upload.");
        let body = String::from_utf8_lossy(&host.requests("/v1/dictate")[0].body).to_string();
        assert!(body.contains(r#""private":true"#), "{body}");
    }

    #[test]
    fn an_unsure_start_found_ordinary_at_the_end_is_kept() {
        let host = host_answering(r#"{"text":"Hi.","raw":"hi","cleaned":true}"#);
        let (p, _) = cloud("", &host);
        let mut p = p.with_history(History::in_memory().unwrap());
        let unsure = DictationContext { secure: true, secure_may_use_host: true, ..Default::default() };
        let mut s = p.begin_dictation(&unsure).unwrap();
        feed(&mut p, &mut s, &tone(1.0));
        s.watch().set_privacy(Privacy::Ordinary);
        s.finish(&mut p).unwrap();
        assert!(p.history().unwrap().last().unwrap().is_some());
    }

    #[test]
    fn a_private_dictation_skips_the_users_own_cleanup_model() {
        struct Remote(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl Cleaner for Remote {
            fn name(&self) -> String {
                "remote".into()
            }
            fn clean(&mut self, req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(req.transcript.to_string())
            }
        }
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // Own Model: cloud mode, no speech host, the user's API cleaner.
        let mut p = pipeline("um hunter two", CleanupMode::Cloud).with_cleaner(Box::new(Remote(asked.clone())));
        p.always_model = true;
        let secure = DictationContext { secure: true, ..Default::default() };
        assert_eq!(p.dictate(&speech(), &secure).unwrap().insert, "Hunter two");
        let mut s = p.begin_dictation(&secure).unwrap();
        s.push(&mut p, &speech()).unwrap();
        assert_eq!(s.finish(&mut p).unwrap().insert, "Hunter two");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(p.mode, CleanupMode::Cloud);
        // An ordinary one still goes to it.
        p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn cloud_session_streams_while_recording() {
        let host = host_streaming(
            r#"{"text":"Thanks so much, see you then. Send it.","raw":"Thanks so much, uh, see you then. Send it.","cleaned":true}"#,
        );
        let (mut p, local) = cloud("local", &host);
        p.send_command = true;
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        let audio = tone(3.0);
        feed(&mut p, &mut s, &audio);
        let streams = host.wait_for_streams(|st| st.first().is_some_and(|st| st.audio.len() == audio.len() * 2));
        assert_eq!(streams[0].audio, crate::hosted::pcm16(&audio), "sent while recording, before release");
        let r = s.finish(&mut p).unwrap();
        // The host's answer gets the same finishing as an upload's.
        assert_eq!(r.insert, "Thanks so much, see you then.");
        assert!(r.press_enter);
        assert_eq!(r.cleaner.as_deref(), Some("fnspeak-cloud"));
        assert_eq!(r.cloud_fallback, None);
        assert_eq!(host.hits("/v1/dictate"), 0);
        let streamed = &host.streams()[0];
        assert_eq!(streamed.audio_before_context, Some(0), "the hints go before the audio");
        assert_eq!(Some(&streamed.texts[0]["context"]), streamed.end.as_ref(), "the same context as at release");
        assert_eq!(calls(&local), 0);
    }

    #[test]
    fn cloud_session_dropped_unfinished_cancels_the_stream() {
        let host = host_streaming(r#"{"text":"Never.","raw":"never","cleaned":true}"#);
        let (mut p, _) = cloud("local", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &tone(1.0));
        host.wait_for_streams(|st| st.first().is_some_and(|st| !st.audio.is_empty()));
        drop(s);
        assert!(host.wait_for_streams(|st| st[0].cancelled)[0].cancelled);
        assert_eq!(host.hits("/v1/dictate"), 0);
    }

    #[test]
    fn cloud_session_of_silence_cancels_the_stream() {
        let host = host_streaming(r#"{"text":"Thank you.","raw":"thank you","cleaned":true}"#);
        let (mut p, _) = cloud("", &host);
        let mut s = p.begin_dictation(&DictationContext::default()).unwrap();
        feed(&mut p, &mut s, &quiet(1.0));
        host.wait_for_streams(|st| st.first().is_some_and(|st| !st.audio.is_empty()));
        assert_eq!(s.finish(&mut p).unwrap().insert, "");
        assert!(host.wait_for_streams(|st| st[0].cancelled)[0].cancelled, "the host never transcribes near-silence");
    }

    #[test]
    fn local_mode_ignores_a_configured_host() {
        let host = host_answering(r#"{"text":"From the cloud.","raw":"from the cloud","cleaned":true}"#);
        let (mut p, local) = cloud("from this mac", &host);
        p.mode = CleanupMode::FilterOnly;
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.insert, "from this mac");
        assert_eq!(calls(&local), 1);
        assert_eq!(host.hits("/v1/dictate/pass"), 0);
    }
}
