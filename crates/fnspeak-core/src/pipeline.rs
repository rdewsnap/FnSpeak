// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The whole dictation path: audio → speech-to-text → spoken commands at
//! the end → rule-based filter → the app's own commands and symbols →
//! vocabulary fixes → cleanup model → guardrail → text to insert.
//!
//! Every step after speech-to-text has a safe fallback, so a slow or failing
//! cleanup model never loses a dictation: the user gets the filtered text.

use crate::apps::{self, AppKnowledge};
use crate::cleanup::{guardrail_with, needs_model, trim_expanded_terms, Cleaner, CleanupError, CleanupMode, CleanupRequest, Llm};
use crate::commands::split_trailing;
use crate::context::{DictationContext, Style};
use crate::filter::{
    drop_pause_ellipses, drop_pause_ellipses_casual, filter, has_pause_mid_text, join_conjunction_sentences, settle_pause_before,
    without_echo,
};
use crate::history::History;
use crate::hosted::{HostedRequest, HostedSpeech, HostedStream};
use crate::snippets::{self, SnippetStore};
use crate::stt::{sanitize, sound_check, words_match, SoundCheck, SttEngine, SttError, SttHints, TimedWord, SAMPLE_RATE};
use crate::style_rules;
use crate::vocab::{apply_corrections, apply_suggestions, LearnedCorrection, UserVocab, VocabIndex, WordPacks, AUTO_APPLY_SCORE};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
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

pub struct Pipeline {
    stt: Box<dyn SttEngine>,
    cleaner: Option<Box<dyn Cleaner>>,
    pub vocab: VocabIndex,
    pub history: Option<History>,
    /// Trigger phrases that expand to saved text. `None` when the store
    /// couldn't be opened; dictation works without it.
    pub snippets: Option<SnippetStore>,
    /// What each kind of app expects: its vocabulary, commands and symbols.
    pub apps: AppKnowledge,
    pub mode: CleanupMode,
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
}

impl Pipeline {
    pub fn new(stt: Box<dyn SttEngine>, vocab: VocabIndex, mode: CleanupMode) -> Self {
        Pipeline {
            stt,
            cleaner: None,
            vocab,
            history: None,
            snippets: None,
            apps: AppKnowledge::builtin(),
            mode,
            send_command: false,
            word_packs: WordPacks::default(),
            hosted: None,
        }
    }

    pub fn with_cleaner(mut self, cleaner: Box<dyn Cleaner>) -> Self {
        self.cleaner = Some(cleaner);
        self
    }

    pub fn with_history(mut self, history: History) -> Self {
        self.history = Some(history);
        self
    }

    pub fn set_cleaner(&mut self, cleaner: Option<Box<dyn Cleaner>>) {
        self.cleaner = cleaner;
    }

    pub fn set_stt(&mut self, stt: Box<dyn SttEngine>) {
        self.stt = stt;
    }

    pub fn stt_name(&self) -> &'static str {
        self.stt.name()
    }

    /// Dictations go to FnSpeak Cloud.
    pub fn uses_host(&self) -> bool {
        self.mode == CleanupMode::Cloud && self.hosted.is_some()
    }

    /// The cleanup model, when the current mode uses one.
    pub fn llm(&self) -> Option<Box<dyn Llm>> {
        match self.mode {
            CleanupMode::Local | CleanupMode::Cloud => self.cleaner.as_ref().and_then(|c| c.llm()),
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
            let heard = self.stt.transcribe(audio, &hints)?;
            no_speech = self.stt.last_no_speech();
            sanitize(&heard, &sound)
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
        let request = HostedRequest::new(ctx, &hints.vocabulary);
        let answer = match stream {
            Some(stream) => host.dictate_streamed(stream, audio, &request),
            None => host.dictate(audio, &request),
        };
        let host_ms = started.elapsed().as_millis() as u64;
        let mut result = match answer {
            Ok(answer) => {
                log::info!("cloud: answered in {host_ms} ms for {seconds:.1} s of audio, cleaned: {}", answer.cleaned);
                let raw = sanitize(&answer.raw, &sound);
                let text = if answer.cleaned { Some(answer.text) } else { None };
                let previous = self.cleaner.replace(Box::new(HostCleaner { text, send: self.send_command }));
                let result = self.clean(&raw, ctx);
                self.cleaner = previous;
                let mut result = result?;
                result.timings.stt_ms = host_ms;
                result
            }
            Err(e) => {
                log::info!("cloud: dictating on this Mac instead after {host_ms} ms: {e}");
                let raw = sanitize(&self.stt.transcribe(audio, &hints)?, &sound);
                let no_speech = self.stt.last_no_speech();
                let stt_ms = started.elapsed().as_millis() as u64;
                let mode = std::mem::replace(&mut self.mode, CleanupMode::FilterOnly);
                let result = self.clean(&raw, ctx);
                self.mode = mode;
                let mut result = result?;
                result.cloud_fallback = Some(e.code().into());
                result.no_speech = no_speech;
                result.timings.stt_ms = stt_ms;
                result
            }
        };
        result.sound = Some(sound);
        result.timings.total_ms = started.elapsed().as_millis() as u64;
        self.record(&result, ctx, (seconds * 1000.0) as i64);
        Ok(result)
    }

    /// Start a dictation that's transcribed while it's recorded: feed it
    /// audio with `DictationSession::push` and end it with `finish`.
    pub fn begin_dictation(&self, ctx: &DictationContext) -> Result<DictationSession, PipelineError> {
        let hints = self.dictation_hints(ctx)?;
        let hosted = self.uses_host();
        let mut stream = None;
        if let Some(host) = self.hosted.as_ref().filter(|_| hosted) {
            host.wake();
            // Known in full at key down: the end frame carries the same.
            stream = Some(host.stream(&HostedRequest::new(ctx, &hints.vocabulary)));
        }
        Ok(DictationSession {
            hosted,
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
            tried_ahead: false,
            watch: Arc::default(),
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
        let mut hints = self.speech_hints(context)?;
        // A meeting is other people talking, about anything. A contact the
        // meeting has nothing to do with only gives the speech model a name
        // to write that nobody said, so contacts are hinted only when the
        // meeting's own text (title, people invited, notes) mentions them.
        let context_lower = context.to_lowercase();
        let contacts = self.vocab.contact_terms()?;
        hints.vocabulary.retain(|t| context_lower.contains(&t.to_lowercase()) || !contacts.iter().any(|c| c == t));
        let (heard, words) = self.stt.transcribe_timed(audio, &hints)?;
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

    /// The rule-based part of [`transcribe_verbatim`](Self::transcribe_verbatim)
    /// for text that's already transcribed: the filler filter and vocabulary
    /// fixes. For when a transcript is cut up after the fact.
    pub fn filter_verbatim(&self, raw: &str) -> Result<String, PipelineError> {
        if raw.is_empty() || self.mode == CleanupMode::Raw {
            return Ok(raw.to_string());
        }
        let filtered = filter(raw);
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
        let started = Instant::now();
        let mut result = DictationResult {
            raw: raw.to_string(),
            filtered: String::new(),
            text: String::new(),
            insert: String::new(),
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
        let raw = &if style == Some(Style::Code) { raw.to_string() } else { crate::stt::drop_starred_text(raw) };
        let paused = has_pause_mid_text(raw);
        let raw = &if style == Some(Style::Code) { raw.to_string() } else { crate::filter::drop_false_starts(raw) };
        let raw = &tidy(raw);
        let raw = &if style == Some(Style::Code) { raw.to_string() } else { crate::filter::drop_restarted_phrases(raw) };
        // "scratch that", "new line" and friends at the end are instructions,
        // not text; the rest goes on as if they were never said.
        let (spoken, trailing) = split_trailing(raw, self.send_command);
        result.press_enter = trailing.press_enter;
        if spoken.trim().is_empty() {
            result.insert = trailing.breaks;
            return Ok(result);
        }

        let plain = filter(&spoken);
        // What this app expects: its misheard terms put right, then its
        // commands and symbols written the way it reads them. Done by rule,
        // so it holds with the cleanup model off.
        let profile = self.apps.resolve(ctx);
        result.app_families = profile.ids.clone();
        let applied = apps::rules::apply(&apply_corrections(&plain, &profile.heard), &profile, ctx);
        let filtered = applied.text;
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
        // Snippet triggers the speaker said. The model must leave them
        // alone; they're swapped for their text at the very end.
        let active = self.snippets.as_ref().and_then(|s| s.active().ok()).unwrap_or_default();
        let said = snippets::find(&result.filtered, &active);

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
                || (untouched && !paused && sound_alikes.is_empty() && !needs_model(&result.filtered, ctx.style(), &suggestions)));
        match self.cleaner.as_mut() {
            Some(_) if nothing_to_do => result.skipped_cleanup = true,
            Some(cleaner) if wants_model && !filtered.is_empty() => {
                let mut vocabulary = self.vocab.relevant_terms(&ctx.searchable(), &suggestions, VOCAB_PER_DICTATION)?;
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
                let swaps: Vec<(String, String)> = sound_alikes.iter().map(|(h, m)| (h.clone(), m.to_lowercase())).collect();
                let cleaned = cleaner.clean(&req).and_then(|out| guardrail_with(&packed, &out, &vocabulary, &swaps, paused).map(|_| out));
                match cleaned {
                    Ok(text) => {
                        // Again on the model's output: it works from the
                        // unfixed transcript and may keep what was misheard.
                        let text = trim_expanded_terms(&packed, &tidy(&text), &vocabulary);
                        let text = apply_corrections(&pack_fix(&self.word_packs, &text, style, &user), &corrections);
                        if snippets::find(&text, &active).len() < said.len() {
                            // The filtered text still has every trigger.
                            result.fallback_reason = Some("cleanup changed a snippet trigger".into());
                        } else {
                            result.text = text;
                            result.cleaner = Some(cleaner.name());
                        }
                    }
                    Err(e) => result.fallback_reason = Some(e.to_string()),
                }
            }
            None if wants_model => result.fallback_reason = Some("no cleanup model configured".into()),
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
            let styled = style_rules::apply(&result.text, ctx.style(), ctx);
            if snippets::find(&styled, &active).len() == snippets::find(&result.text, &active).len() {
                result.text = styled;
            }
        }
        let (expanded, ranges) = snippets::expand(&result.text, &active);
        result.expanded_snippets = ranges.len() as u32;
        // Snippet text is inserted as saved, capital letter included.
        let starts_with_snippet = ranges.first().is_some_and(|r| r.start == 0);
        result.insert = fit(&expanded, ctx, !starts_with_snippet) + &trailing.breaks;
        Ok(result)
    }

    /// The last step of `clean` on its own: snippet triggers in `text`
    /// swapped for their text, and the result fitted to the cursor. For a
    /// shell that puts rules of its own between cleanup and insertion.
    /// Returns what to insert and the triggers that were expanded, in order.
    pub fn expand_and_fit(&self, text: &str, ctx: &DictationContext) -> (String, Vec<String>) {
        let active = self.snippets.as_ref().and_then(|s| s.active().ok()).unwrap_or_default();
        let triggers = snippets::find(text, &active).iter().map(|m| active[m.snippet].trigger.clone()).collect();
        let (expanded, ranges) = snippets::expand(text, &active);
        let starts_with_snippet = ranges.first().is_some_and(|r| r.start == 0);
        (fit(&expanded, ctx, !starts_with_snippet), triggers)
    }

    fn record(&mut self, result: &DictationResult, ctx: &DictationContext, duration_ms: i64) {
        if result.text.is_empty() {
            return;
        }
        // Bookkeeping must never fail a dictation.
        let _ = self.vocab.record_usage(&result.text);
        if let Some(history) = &self.history {
            let mode = serde_json::to_value(result.mode).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
            let _ = history.save(now(), &ctx.app_id, &result.raw, &result.text, &mode, duration_ms);
        }
    }
}

/// A dictation transcribed while it's being recorded. At each pause the audio
/// so far is transcribed ahead of time, so if the speaker lets go there the
/// text is already done. A long dictation is also split at its longer pauses,
/// so on release only the last stretch is left. Audio is only ever cut inside
/// a pause, never mid-word.
pub struct DictationSession {
    /// Going to FnSpeak Cloud: the audio is only collected, and streamed
    /// to the host as it comes if the host takes that; otherwise sent as
    /// one clip when the dictation finishes.
    hosted: bool,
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
    /// The current pause has had its go at `ahead`, whether or not it worked.
    tried_ahead: bool,
    /// Listens to the audio as it's recorded, ahead of `push`, so a pass
    /// can stop when the speaker carries on.
    watch: Arc<SpeechWatch>,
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
    /// `push`'s loudest frame so far (f32 bits), which sets what's loud.
    peak: AtomicU32,
}

impl SpeechWatch {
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
    }

    /// Speech was heard past the first `upto` samples.
    fn spoke_after(&self, upto: usize) -> bool {
        self.loud_until.load(Ordering::SeqCst) > upto
    }
}

impl DictationSession {
    /// Add 16 kHz mono samples. Transcribes the audio since the last cut when
    /// they complete a pause, so call it off the main thread.
    pub fn push(&mut self, pipeline: &mut Pipeline, audio: &[f32]) -> Result<(), PipelineError> {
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
            self.commit_if_long_enough();
        }
        self.watch.peak.store(self.peak.to_bits(), Ordering::SeqCst);
        if let Some(quiet_from) = pass_to {
            // Still the same pause: anything loud since would have cleared it.
            let end = quiet_from + (self.scanned - quiet_from).min(AHEAD_CUT_SAMPLES);
            self.transcribe_ahead(pipeline, end)?;
            self.commit_if_long_enough();
        }
        Ok(())
    }

    /// Settle on `ahead` once the chunk has enough speech and a long enough
    /// pause after it.
    fn commit_if_long_enough(&mut self) {
        let (Some(speech_from), Some(quiet_from)) = (self.speech_from, self.quiet_from) else { return };
        let (quiet, speech) = (self.scanned - quiet_from, quiet_from - speech_from);
        let long_enough = speech >= MAX_CHUNK_SAMPLES || (speech >= CHUNK_SAMPLES && quiet >= CHUNK_PAUSE_SAMPLES);
        if long_enough {
            self.commit();
        }
    }

    /// Hears the recording ahead of `push`; see [`SpeechWatch`].
    pub fn watch(&self) -> Arc<SpeechWatch> {
        Arc::clone(&self.watch)
    }

    /// The words heard so far, for showing while the speaker talks.
    pub fn live_text(&self) -> LiveText {
        let shown = |text: &str| if text.trim().is_empty() { String::new() } else { filter(&drop_pause_ellipses(text)) };
        LiveText { settled: shown(&self.committed), pending: self.ahead.as_ref().map(|a| shown(&a.text)).unwrap_or_default() }
    }

    /// Text transcribed and settled so far, before cleanup.
    pub fn committed(&self) -> &str {
        &self.committed
    }

    /// Transcribe what's left and run the result through the rest of the
    /// pipeline, exactly as `Pipeline::dictate` does.
    pub fn finish(mut self, pipeline: &mut Pipeline) -> Result<DictationResult, PipelineError> {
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
            let text = pipeline.stt.transcribe_continuing(tail, &self.hints, &raw)?;
            self.note_no_speech(pipeline);
            let heard = without_echo(&sanitize(&text, &tail_sound), &raw);
            join(&mut raw, &heard);
        }
        let stt_ms = started.elapsed().as_millis() as u64;

        let mut result = pipeline.clean(&raw, &self.ctx)?;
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
        if may_stop {
            pipeline.stt.set_abort(Some(Arc::new(move || watch.spoke_after(upto))));
        }
        let text = pipeline.stt.transcribe_continuing(chunk, &self.hints, &self.committed);
        pipeline.stt.set_abort(None);
        self.live_stt += started.elapsed();
        if may_stop && self.watch.spoke_after(upto) {
            // Stopped, or finished too late to matter: the pause can have
            // another go once `push` has caught up with the audio.
            self.tried_ahead = false;
            return Ok(());
        }
        self.note_no_speech(pipeline);
        // On failure nothing is kept, and `finish` tries the audio again.
        let text = without_echo(&sanitize(&text?, &sound), &self.committed);
        self.ahead = Some(Ahead { end, text });
        Ok(())
    }

    fn note_no_speech(&mut self, pipeline: &Pipeline) {
        if let Some(reading) = pipeline.stt.last_no_speech() {
            self.no_speech = Some(self.no_speech.map_or(reading, |n| n.max(reading)));
        }
    }

    /// Settle on what was transcribed ahead: the next chunk starts after it.
    fn commit(&mut self) {
        let Some(ahead) = self.ahead.take() else { return };
        join(&mut self.committed, &ahead.text);
        self.cut = ahead.end;
        self.speech_from = None;
        self.quiet_from = None;
        self.tried_ahead = false;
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

/// Words that only start with a capital because they started the dictation.
const LOWERCASE_MID_SENTENCE: &[&str] = &[
    "a", "an", "the", "and", "but", "or", "so", "then", "also", "because", "which", "that", "this", "these", "those", "it", "its", "we",
    "you", "they", "he", "she", "to", "for", "with", "in", "on", "at", "of", "if", "when", "while", "maybe", "just", "not", "is", "are",
    "was", "were", "can", "will", "should", "would", "could", "my", "our", "your", "their", "there", "here", "what", "how", "why",
];

/// Adjust cleaned text to where it's being inserted: add a separating space
/// after existing text, and don't capitalize a continuation mid-sentence.
pub fn fit_to_cursor(text: &str, ctx: &DictationContext) -> String {
    fit(text, ctx, true)
}

/// `may_lowercase` is false when the text starts with a snippet.
fn fit(text: &str, ctx: &DictationContext, may_lowercase: bool) -> String {
    let before = ctx.text_before.as_str();
    let Some(last) = before.chars().next_back() else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len() + 1);
    // Text that opens with a mention, a tag or a flag needs the space too.
    let opens_a_word = |c: char| c.is_alphanumeric() || matches!(c, '@' | '#' | '~' | '`') || text.starts_with("--");
    let needs_space = !last.is_whitespace() && text.chars().next().is_some_and(opens_a_word);
    if needs_space {
        out.push(' ');
    }

    let mid_sentence = before.trim_end().chars().next_back().is_some_and(|c| !matches!(c, '.' | '!' | '?' | ':' | '\n'));
    // Chat and notes drop the stop after a line, so a new sentence after
    // one is the next sentence, not the rest of it.
    if mid_sentence && ends_a_styled_sentence(before, ctx.style()) && text.starts_with(|c: char| c.is_uppercase()) {
        return format!(". {text}");
    }
    let first_word: String = text.chars().take_while(|c| c.is_alphabetic()).collect();
    if may_lowercase && mid_sentence && LOWERCASE_MID_SENTENCE.contains(&first_word.to_lowercase().as_str()) && !text.contains('\n') {
        let mut chars = text.chars();
        if let Some(c) = chars.next() {
            out.extend(c.to_lowercase());
            out.push_str(chars.as_str());
            // A single mid-sentence clause shouldn't get a period it didn't have.
            return out;
        }
    }
    out.push_str(text);
    out
}

/// The line before the cursor is a finished sentence that Casual or Notes
/// wrote without its stop: a few words, starting with a capital, not ending
/// in a mention or tag.
fn ends_a_styled_sentence(before: &str, style: Style) -> bool {
    if !matches!(style, Style::Casual | Style::Notes) {
        return false;
    }
    let line = before.rsplit('\n').next().unwrap_or("").trim();
    let words: Vec<&str> = line.split_whitespace().collect();
    let last = words.last().copied().unwrap_or("");
    words.len() >= 3
        && line.starts_with(|c: char| c.is_uppercase())
        && last.chars().next_back().is_some_and(char::is_alphanumeric)
        && !last.starts_with(['@', '#'])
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
        vocab.add_terms(Source::Project, ["Corvane"]).unwrap();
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
        p.snippets = Some(store);
        p
    }

    #[test]
    fn filter_only_applies_filter_and_vocab() {
        let mut p = pipeline("um so the kin ju build is is green", CleanupMode::FilterOnly);
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "So the Corvane build is green");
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
            pipeline("um tell kenju the build is green", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Tell Kenju the build is green.")));
        p.vocab.learn_from_edit("Tell Kenju hi.", "Tell Corvane hi.").unwrap();
        let r = p.dictate(&speech(), &DictationContext::default()).unwrap();
        assert_eq!(r.text, "Tell Corvane the build is green.");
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
    fn verbatim_transcription_skips_the_model() {
        let mut p = pipeline("um so the kin ju build is is green", CleanupMode::Cloud).with_cleaner(Box::new(Echo("Rewritten.")));
        let (raw, text) = p.transcribe_verbatim(&speech(), "").unwrap();
        assert_eq!(raw, "um so the kin ju build is is green");
        assert_eq!(text, "So the Corvane build is green");
        assert_eq!(p.transcribe_verbatim(&vec![0.0; 16_000], "").unwrap().0, "");
    }

    #[test]
    fn records_history() {
        let mut p = pipeline("ship it", CleanupMode::FilterOnly).with_history(History::in_memory().unwrap());
        p.dictate(&speech(), &DictationContext { app_id: "com.apple.mail".into(), ..Default::default() }).unwrap();
        let last = p.history.as_ref().unwrap().last().unwrap().unwrap();
        assert_eq!((last.raw.as_str(), last.mode.as_str()), ("ship it", "filter_only"));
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
        feed(&mut p, &mut s, &[tone(10.5), quiet(0.2)].concat());
        // Heard at the pause, but more could follow: still being worked on.
        assert_eq!(s.live_text(), LiveText { settled: String::new(), pending: "Ship the build today.".into() });
        feed(&mut p, &mut s, &quiet(0.6));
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
        let stt = Interrupted { watch: std::sync::Arc::clone(&watch), abort: None, calls: calls.clone(), stopped: stopped.clone(), hear_at: 28_000 };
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
    fn session_keeps_a_pass_that_can_settle_a_long_chunk() {
        // Ten seconds in, the pass is what settles the chunk once the pause
        // is long enough, so speech after it doesn't stop it.
        let watch = std::sync::Arc::default();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stt = Interrupted { watch: std::sync::Arc::clone(&watch), abort: None, calls: calls.clone(), stopped: stopped.clone(), hear_at: 200_000 };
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
        let mut p = pipeline("um so the kin ju build is is green", CleanupMode::FilterOnly);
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
        let (insert, triggers) = p.expand_and_fit("We can use my calendar link, thanks.", &ctx);
        assert_eq!(insert, " we can use https://cal.com/rory, thanks.");
        assert_eq!(triggers, ["my calendar link"]);
        // Snippet text at the start goes in as saved.
        let (insert, _) = p.expand_and_fit("My calendar link", &ctx);
        assert_eq!(insert, " https://cal.com/rory");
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
        assert_eq!(&editor[..4], ["Corvane", "def", "const", "let"], "{editor:?}");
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
        assert_eq!(hints[0], "Corvane");
        assert!(hints.contains(&"kubectl".to_string()));
        assert!(hints.len() <= VOCAB_PER_DICTATION);
        // Nothing from a family in an app no family lists.
        assert_eq!(p.dictation_hints(&in_app("com.example.unknown")).unwrap().vocabulary, ["Corvane"]);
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
