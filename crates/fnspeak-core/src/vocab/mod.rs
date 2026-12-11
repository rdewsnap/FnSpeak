// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Personal vocabulary: the names and terms that generic dictation gets wrong.
//!
//! Terms come from sources (project folders, contacts, calendar, the user's
//! own additions, and what they fixed after dictating) and live in SQLite. Lookup is
//! phonetic rather than semantic: a misheard name is a sound-alike problem
//! ("kin ju" → "Corvane"), so Double Metaphone codes do the heavy lifting and a
//! string-similarity score breaks ties.

pub mod alike;
pub mod learn;
pub mod pack_choices;
pub mod packs;
pub mod projects;

pub use learn::{apply_corrections, corrections_from_edit, FixKind, LearnedCorrection, PhraseRules};

/// How long after a dictation a lone name fix still counts as fixing what
/// was just heard. The Mac watcher gives up at the same point.
pub const ONE_FIX_WINDOW_SECS: f64 = 120.0;

/// Where a fix was made, as the shell saw it. Only the shell knows; the
/// default is what a shell that doesn't say gets: no raw mode, timing
/// unknown, which still allows a lone name fix to count at once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FixContext {
    /// Seconds from inserting the dictation to seeing the fix, when known.
    /// The shell only reports fixes made in the field the dictation went into.
    pub seconds_after: Option<f64>,
    /// The dictation was typed raw, with no cleanup: an edit there is as
    /// likely to be tidying as respelling, so nothing is trusted on one fix.
    pub raw: bool,
}

impl FixContext {
    fn allows_one_fix(&self) -> bool {
        !self.raw && self.seconds_after.is_none_or(|s| s <= ONE_FIX_WINDOW_SECS)
    }
}
pub use pack_choices::{PackChoice, PackMatrix};
pub use packs::{UserVocab, WordPack, WordPacks};

use rphonetic::DoubleMetaphone;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Suggestions at or above this score are applied automatically when no
/// cleanup model runs. Below it they're only passed to the model as hints.
pub const AUTO_APPLY_SCORE: f64 = 0.92;
/// Minimum score for a suggestion to be worth showing the cleanup model.
pub const HINT_SCORE: f64 = 0.75;
/// Spoken windows up to this many words can collapse into one term.
const MAX_WINDOW: usize = 3;

#[derive(Debug, thiserror::Error)]
pub enum VocabError {
    #[error("vocabulary database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, VocabError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Project,
    Contact,
    Calendar,
    User,
    Correction,
    /// Spellings picked up from the user editing dictated text.
    Learned,
    /// A shared glossary pulled from the user's teams on a FnSpeak server.
    Team,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Project => "project",
            Source::Contact => "contact",
            Source::Calendar => "calendar",
            Source::User => "user",
            Source::Correction => "correction",
            Source::Learned => "learned",
            Source::Team => "team",
        }
    }

    /// Terms the user added or corrected themselves are the most trustworthy.
    fn default_weight(self) -> f64 {
        match self {
            Source::User | Source::Correction | Source::Learned | Source::Team => 2.0,
            Source::Contact | Source::Project => 1.0,
            Source::Calendar => 0.8,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Term {
    pub text: String,
    pub source: Source,
    pub weight: f64,
    pub hits: i64,
}

/// One fix the user made, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub correction: LearnedCorrection,
    pub outcome: FixOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixOutcome {
    /// Written the user's way from now on.
    Learned,
    /// Remembered. One more fix the same way and it's learned.
    NeedsAnother,
    /// Both are real words that sound the same: left to the sentence.
    SoundAlike,
}

/// A proposed replacement of part of a transcript with a vocabulary term.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    /// Byte range in the transcript that sounds like the term.
    pub start: usize,
    pub end: usize,
    pub heard: String,
    pub term: String,
    pub score: f64,
}

pub struct VocabIndex {
    conn: Connection,
    dm: DoubleMetaphone,
    /// Names on screen around the field being dictated into, for the
    /// current dictation only. Never written to the database.
    screen: Vec<ScreenName>,
    screen_set: Option<Instant>,
}

/// A name read off the screen, with its sound codes.
struct ScreenName {
    term: String,
    norm: String,
    codes: (String, String),
}

/// At most this many on-screen names per dictation, nearest the field first.
const SCREEN_NAMES: usize = 12;
/// On-screen names belong to the dictation they were read for. If nothing
/// replaces them (a meeting transcribed later, say), they lapse.
const SCREEN_NAMES_LAST: Duration = Duration::from_secs(10 * 60);

impl VocabIndex {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    pub(crate) fn reopen(&self) -> rusqlite::Result<Self> {
        let path = self.conn.path().filter(|path| !path.is_empty()).ok_or(rusqlite::Error::InvalidPath("vocabulary".into()))?;
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Ok(Self { conn, dm: DoubleMetaphone::new(None), screen: Vec::new(), screen_set: None })
    }

    /// Pin a consistent view for a group of queries on this connection.
    pub(crate) fn read_transaction(&self) -> Result<Transaction<'_>> {
        Ok(self.conn.unchecked_transaction()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS terms (
                 id          INTEGER PRIMARY KEY,
                 term        TEXT NOT NULL,
                 normalized  TEXT NOT NULL,
                 phonetic    TEXT NOT NULL,
                 phonetic_alt TEXT NOT NULL,
                 source      TEXT NOT NULL,
                 weight      REAL NOT NULL,
                 hits        INTEGER NOT NULL DEFAULT 0,
                 last_used   INTEGER,
                 created_at  INTEGER NOT NULL,
                 UNIQUE (normalized, source)
             );
             CREATE INDEX IF NOT EXISTS terms_phonetic ON terms (phonetic);
             CREATE INDEX IF NOT EXISTS terms_phonetic_alt ON terms (phonetic_alt);
             -- What FnSpeak wrote (lowercase words) vs. what the user
             -- changed it to after insertion.
             CREATE TABLE IF NOT EXISTS corrections (
                 heard      TEXT NOT NULL,
                 corrected  TEXT NOT NULL,
                 count      INTEGER NOT NULL DEFAULT 1,
                 last_seen  INTEGER NOT NULL,
                 once       INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (heard, corrected)
             );
             -- Fixes between two real words that sound the same. Never
             -- applied as rules: the cleanup model is told about them.
             CREATE TABLE IF NOT EXISTS sound_alikes (
                 heard      TEXT NOT NULL,
                 meant      TEXT NOT NULL,
                 count      INTEGER NOT NULL DEFAULT 1,
                 last_seen  INTEGER NOT NULL,
                 PRIMARY KEY (heard, meant)
             );",
        )?;
        let mut index = VocabIndex { conn, dm: DoubleMetaphone::new(None), screen: Vec::new(), screen_set: None };
        index.add_once_column()?;
        index.settle_correction_chains()?;
        Ok(index)
    }

    /// `once` marks a correction trusted on its first sighting (a lone name
    /// fix). Databases from before it trusted any name-like spelling seen
    /// once; those rows keep applying.
    fn add_once_column(&mut self) -> Result<()> {
        let has: bool = self.conn.query_row("SELECT EXISTS (SELECT 1 FROM pragma_table_info('corrections') WHERE name = 'once')", [], |r| r.get(0))?;
        if has {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        tx.execute_batch("ALTER TABLE corrections ADD COLUMN once INTEGER NOT NULL DEFAULT 0")?;
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT heard, corrected FROM corrections WHERE count = 1")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
            rows
        };
        for (heard, corrected) in rows {
            if learn::looks_like_name(&corrected) && !learn::is_common_phrase(&corrected) {
                tx.execute("UPDATE corrections SET once = 1 WHERE heard = ?1 AND corrected = ?2", params![heard, corrected])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Corrections learned before a later fix could retarget an earlier one
    /// may still be chained ("whisper" → "Whispr", "whispr" → "Wispr").
    /// Collapse them, oldest fix first so the newest spelling wins.
    fn settle_correction_chains(&mut self) -> Result<()> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT heard, corrected FROM corrections ORDER BY last_seen, rowid")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
            rows
        };
        // Only a row whose heard key is some row's corrected spelling can
        // chain. Retargeting only ever writes spellings already in this set,
        // so it stays complete, and the full-table pass runs only for those
        // rows instead of for every row on every open.
        let targets: std::collections::HashSet<String> = rows.iter().map(|(_, corrected)| learn::heard_key(corrected)).collect();
        for (heard, corrected) in rows {
            if targets.contains(&heard) {
                Self::retarget_corrections(&tx, &heard, &corrected)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Add terms from a source. Re-adding an existing term updates its spelling.
    pub fn add_terms<I, S>(&mut self, source: Source, terms: I) -> Result<usize>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let added = Self::insert_terms(&tx, &self.dm, source, terms)?;
        tx.commit()?;
        Ok(added)
    }

    fn insert_terms<I, S>(tx: &Transaction<'_>, dm: &DoubleMetaphone, source: Source, terms: I) -> Result<usize>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let now = now();
        let mut added = 0;
        let mut stmt = tx.prepare_cached(
            "INSERT INTO terms (term, normalized, phonetic, phonetic_alt, source, weight, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (normalized, source) DO UPDATE SET term = excluded.term",
        )?;
        for term in terms {
            let term = term.as_ref().trim();
            let norm = normalize(term);
            if norm.chars().count() < 3 {
                continue;
            }
            let codes = dm.double_metaphone(&for_sound(&norm));
            stmt.execute(params![term, norm, codes.primary(), codes.alternate(), source.as_str(), source.default_weight(), now])?;
            added += 1;
        }
        Ok(added)
    }

    /// Replace everything from one source, e.g. after re-indexing contacts.
    pub fn replace_source<I, S>(&mut self, source: Source, terms: I) -> Result<usize>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM terms WHERE source = ?1", [source.as_str()])?;
        let added = Self::insert_terms(&tx, &self.dm, source, terms)?;
        tx.commit()?;
        Ok(added)
    }

    pub fn len(&self) -> Result<usize> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM terms", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    /// Names seen on screen near the field about to be dictated into
    /// (capitalised words, nearest first), for this dictation's sound-alike
    /// matching and speech hints. Everyday words are dropped. Replaces the
    /// last dictation's; an empty list clears them. Returns the names kept.
    pub fn set_screen_names(&mut self, candidates: &[String]) -> Vec<String> {
        self.screen.clear();
        for word in candidates {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            let is_name = word.chars().count() >= 3
                && word.chars().all(char::is_alphabetic)
                && word.chars().next().is_some_and(char::is_uppercase)
                && !learn::is_everyday_word(&word.to_lowercase());
            let norm = normalize(word);
            if !is_name || self.screen.iter().any(|s| s.norm == norm) {
                continue;
            }
            let codes = self.dm.double_metaphone(&for_sound(&norm));
            self.screen.push(ScreenName { term: word.to_string(), norm, codes: (codes.primary(), codes.alternate()) });
            if self.screen.len() == SCREEN_NAMES {
                break;
            }
        }
        self.screen_set = Some(Instant::now());
        self.screen.iter().map(|s| s.term.clone()).collect()
    }

    fn screen_names(&self) -> &[ScreenName] {
        match self.screen_set {
            Some(at) if at.elapsed() < SCREEN_NAMES_LAST => &self.screen,
            _ => &[],
        }
    }

    /// Whether `word` is spelled exactly like a term or a name on screen.
    pub(crate) fn is_spelling(&self, word: &str) -> Result<bool> {
        if self.screen_names().iter().any(|n| n.term == word) {
            return Ok(true);
        }
        let mut stmt = self.conn.prepare_cached("SELECT 1 FROM terms WHERE normalized = ?1 AND term = ?2")?;
        Ok(stmt.exists(params![normalize(word), word])?)
    }

    /// Find spans of `text` that sound like vocabulary terms but aren't spelled like them.
    pub fn suggest(&self, text: &str) -> Result<Vec<Suggestion>> {
        let words = word_spans(text);
        let mut candidates = Vec::new();
        let mut lookup = self.conn.prepare_cached(
            "SELECT term, normalized FROM terms
             WHERE phonetic = ?1 OR phonetic_alt = ?1 OR phonetic = ?2 OR phonetic_alt = ?2",
        )?;

        // Words already spelled as a term.
        let mut right = Vec::with_capacity(words.len());
        for &(s, e) in &words {
            right.push(self.is_spelling(&text[s..e])?);
        }

        for n in 1..=MAX_WINDOW {
            for (first, window) in words.windows(n).enumerate() {
                let (start, end) = (window[0].0, window[n - 1].1);
                let heard = &text[start..end];
                // A name doesn't run from one sentence into the next.
                if window.windows(2).any(|w| ends_sentence_between(text, w[0], w[1])) {
                    continue;
                }
                // A term that's right, next to everyday words ("FnSpeak is"),
                // is no mishearing of a longer one. With a capital the other
                // word may be a surname: "Dana Read" for "Dana Reed".
                let plain = |&(s, e): &(usize, usize)| {
                    let word = &text[s..e];
                    !word.starts_with(char::is_uppercase) && learn::is_everyday_word(word)
                };
                let settled = (0..n).any(|i| right[first + i]) && (0..n).all(|i| right[first + i] || plain(&window[i]));
                let norm = normalize(heard);
                if norm.chars().count() < 3 {
                    continue;
                }
                let codes = self.dm.double_metaphone(&for_sound(&norm));
                let mut rows: Vec<(String, String)> = lookup
                    .query_map(params![codes.primary(), codes.alternate()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<std::result::Result<_, _>>()?;
                let (p, a) = (codes.primary(), codes.alternate());
                for name in self.screen_names() {
                    let (np, na) = (&name.codes.0, &name.codes.1);
                    let sounds = [&p, &a].iter().any(|c| !c.is_empty() && (*c == np || *c == na));
                    if sounds && !rows.iter().any(|(_, n)| *n == name.norm) {
                        rows.push((name.term.clone(), name.norm.clone()));
                    }
                }
                for (term, term_norm) in rows {
                    // A term that only sounds like everyday words doesn't get to
                    // replace them, and one everyday word isn't capitalized into a
                    // name: "been" is not "Ben", "rock" is not "Rock". Words that
                    // spell out a term still join ("git hub" → "GitHub"), unless
                    // one is a contraction ("I'm an" is not "Iman").
                    let joins = norm == term_norm && n > 1 && !heard.contains(['\'', '’']);
                    if !joins && learn::is_everyday_speech(text, start, end) {
                        continue;
                    }
                    // One of the words is the whole term: the others aren't
                    // part of it ("scaniverse a" is not "Scaniverse").
                    let within = n > 1 && window.iter().any(|&(s, e)| normalize(&text[s..e]) == term_norm);
                    if !joins && n > 1 && (settled || within) {
                        continue;
                    }
                    if let Some(score) = score_match(heard, &norm, n, &term, &term_norm) {
                        candidates.push(Suggestion { start, end, heard: heard.to_string(), term, score });
                    }
                }
            }
        }

        // Best first; drop anything overlapping a better match.
        candidates.sort_by(|a, b| b.score.total_cmp(&a.score).then((b.end - b.start).cmp(&(a.end - a.start))));
        let mut chosen: Vec<Suggestion> = Vec::new();
        for c in candidates {
            if chosen.iter().all(|s| c.end <= s.start || c.start >= s.end) {
                chosen.push(c);
            }
        }
        chosen.sort_by_key(|s| s.start);
        Ok(chosen)
    }

    /// Terms worth putting in front of the speech-to-text engine and the
    /// cleanup model: ones that sound like something in the transcript, ones
    /// that appear in the on-screen context, then the most used overall.
    pub fn relevant_terms(&self, context: &str, suggestions: &[Suggestion], limit: usize) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        let push = |t: &str, out: &mut Vec<String>| {
            if out.len() < limit && !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
        };
        for s in suggestions.iter().filter(|s| s.score >= HINT_SCORE) {
            push(&s.term, &mut out);
        }
        for name in self.screen_names() {
            push(&name.term, &mut out);
        }

        let context_norm = context.to_lowercase();
        let mut stmt = self.conn.prepare_cached("SELECT term, weight, hits FROM terms")?;
        let mut rows: Vec<(String, f64)> = stmt
            .query_map([], |r| {
                let (weight, hits): (f64, i64) = (r.get(1)?, r.get(2)?);
                Ok((r.get::<_, String>(0)?, weight * (1.0 + ((hits + 1) as f64).ln())))
            })?
            .collect::<std::result::Result<_, _>>()?;
        rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let ranked: Vec<String> = rows.into_iter().map(|(t, _)| t).collect();

        if !context_norm.is_empty() {
            for term in ranked.iter().filter(|t| context_norm.contains(&t.to_lowercase())) {
                push(term, &mut out);
            }
        }
        for term in &ranked {
            push(term, &mut out);
        }
        Ok(out)
    }

    /// The terms that came from the user's contacts.
    pub fn contact_terms(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT term FROM terms WHERE source = 'contact'")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Record that terms made it into inserted text, so they rank higher next time.
    pub fn record_usage(&mut self, final_text: &str) -> Result<()> {
        let lower = final_text.to_lowercase();
        // One commit for every hit, not one sync to disk per term.
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let terms: Vec<(i64, String)> = tx
            .prepare_cached("SELECT id, term FROM terms")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let now = now();
        for (id, term) in terms {
            if contains_word(&lower, &term.to_lowercase()) {
                tx.execute("UPDATE terms SET hits = hits + 1, last_used = ?2 WHERE id = ?1", params![id, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Compare inserted text with the user's edit of it and remember any
    /// respellings. Returns the corrections that start applying as a result.
    pub fn learn_from_edit(&mut self, inserted: &str, final_text: &str) -> Result<Vec<LearnedCorrection>> {
        let fixes = self.learn_from_fix(inserted, final_text, &[])?;
        Ok(fixes.into_iter().filter(|f| f.outcome == FixOutcome::Learned).map(|f| f.correction).collect())
    }

    /// [`Self::learn_from_edit`], saying what became of every fix it found.
    /// `known_words` are lowercase words from the two texts that the
    /// shell's own spelling dictionary knows.
    pub fn learn_from_fix(&mut self, inserted: &str, final_text: &str, known_words: &[String]) -> Result<Vec<Fix>> {
        self.learn_from_fix_in(inserted, final_text, known_words, &FixContext::default())
    }

    /// [`Self::learn_from_fix`], told where the fix was made. A lone name
    /// fix ("Karpathi" → "Karpathy", see [`learn::is_name_fix`]) made soon
    /// after the dictation, outside raw mode, applies from the next
    /// dictation on; every other respelling needs a second fix.
    pub fn learn_from_fix_in(&mut self, inserted: &str, final_text: &str, known_words: &[String], ctx: &FixContext) -> Result<Vec<Fix>> {
        let is_word = |w: &str| known_words.iter().any(|k| k == w);
        let fixes = learn::find_fixes(inserted, final_text, &is_word);
        if fixes.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut out = Vec::new();
        for found in fixes {
            let (correction, kind) = (found.correction, found.kind);
            let once = found.one_fix && ctx.allows_one_fix();
            let outcome = match kind {
                FixKind::SoundAlike => {
                    Self::insert_sound_alike(&tx, &correction.heard, &correction.corrected)?;
                    FixOutcome::SoundAlike
                }
                FixKind::Respelling => match Self::record(&tx, &self.dm, &correction.heard, &correction.corrected, once)? {
                    Some(true) => FixOutcome::Learned,
                    Some(false) => FixOutcome::NeedsAnother,
                    // Already applying: nothing new to say.
                    None => continue,
                },
            };
            out.push(Fix { correction, outcome });
        }
        tx.commit()?;
        Ok(out)
    }

    /// Store a user correction. Once it's trusted (seen twice, or once if it's
    /// a misheard name put right, see [`learn::is_name_fix`]) the corrected
    /// spelling joins the vocabulary. Returns true if this sighting made it
    /// trusted.
    pub fn record_correction(&mut self, heard: &str, corrected: &str) -> Result<bool> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let trusted = Self::record(&tx, &self.dm, heard, corrected, learn::is_name_fix(heard, corrected))? == Some(true);
        tx.commit()?;
        Ok(trusted)
    }

    /// Some(true): this sighting made it trusted. Some(false): not trusted
    /// yet. None: nothing to store, or it was trusted already.
    fn record(tx: &Transaction<'_>, dm: &DoubleMetaphone, heard: &str, corrected: &str, once: bool) -> Result<Option<bool>> {
        let (heard, corrected) = (learn::heard_key(heard), corrected.trim());
        if heard.is_empty() || corrected.is_empty() {
            return Ok(None);
        }
        Self::retarget_corrections(tx, &heard, corrected)?;
        let before: Option<(i64, bool)> = tx
            .query_row("SELECT count, once FROM corrections WHERE heard = ?1 AND corrected = ?2", params![heard, corrected], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        tx.execute(
            "INSERT INTO corrections (heard, corrected, last_seen, once) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (heard, corrected) DO UPDATE SET count = count + 1, last_seen = excluded.last_seen,
                 once = max(once, excluded.once)",
            params![heard, corrected, now(), once],
        )?;
        let (count, once): (i64, bool) = tx.query_row(
            "SELECT count, once FROM corrections WHERE heard = ?1 AND corrected = ?2",
            params![heard, corrected],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // An earlier fix pointed at this spelling by the retargeting above may
        // already be trusted, and its spelling needs to stay a term.
        let backed: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM corrections WHERE corrected = ?1 AND (count >= 2 OR once = 1))",
            [corrected],
            |r| r.get(0),
        )?;
        if backed {
            // A term the user already has from another source doesn't need a
            // learned copy.
            let known: bool =
                tx.query_row("SELECT EXISTS (SELECT 1 FROM terms WHERE normalized = ?1)", [normalize(corrected)], |r| r.get(0))?;
            if !known {
                Self::insert_terms(tx, dm, Source::Learned, [corrected])?;
            }
        }
        if !is_trusted(count, once) {
            return Ok(Some(false));
        }
        let was_trusted = before.is_some_and(|(count, once)| is_trusted(count, once));
        Ok((!was_trusted).then_some(true))
    }

    /// The user swapped `heard` for `meant`, and both are real words that
    /// sound the same. Kept as something to tell the cleanup model, never
    /// as a rule.
    pub fn record_sound_alike(&mut self, heard: &str, meant: &str) -> Result<()> {
        Self::insert_sound_alike(&self.conn, heard, meant)
    }

    fn insert_sound_alike(conn: &Connection, heard: &str, meant: &str) -> Result<()> {
        let (heard, meant) = (learn::heard_key(heard), meant.trim());
        if heard.is_empty() || meant.is_empty() {
            return Ok(());
        }
        conn.execute(
            "INSERT INTO sound_alikes (heard, meant, last_seen) VALUES (?1, ?2, ?3)
             ON CONFLICT (heard, meant) DO UPDATE SET count = count + 1, last_seen = excluded.last_seen",
            params![heard, meant, now()],
        )?;
        Ok(())
    }

    /// Every sound-alike swap the user has made, newest first, as
    /// (heard, meant).
    pub fn sound_alikes(&self) -> Result<Vec<LearnedCorrection>> {
        let mut stmt = self.conn.prepare_cached("SELECT heard, meant FROM sound_alikes ORDER BY last_seen DESC, rowid DESC")?;
        let rows = stmt
            .query_map([], |r| Ok(LearnedCorrection { heard: r.get(0)?, corrected: r.get(1)? }))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The swaps whose heard word is in `text`, as (heard, meant).
    pub fn sound_alikes_in(&self, text: &str) -> Result<Vec<(String, String)>> {
        let all = self.sound_alikes()?;
        if all.is_empty() {
            return Ok(Vec::new());
        }
        let said: std::collections::HashSet<String> = word_spans(text).iter().map(|&(s, e)| text[s..e].to_lowercase()).collect();
        Ok(all.into_iter().filter(|c| said.contains(&c.heard)).map(|c| (c.heard, c.corrected)).collect())
    }

    pub fn forget_sound_alike(&mut self, heard: &str, meant: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM sound_alikes WHERE heard = ?1 AND meant = ?2", params![learn::heard_key(heard), meant])?;
        Ok(n > 0)
    }

    /// The user is respelling a word FnSpeak only wrote because of an earlier
    /// correction ("whisper" became "Whispr", and now "Whispr" is being fixed
    /// to "Wispr"). Point the earlier correction at the new spelling, or it
    /// keeps producing the one the user just rejected.
    fn retarget_corrections(tx: &Transaction<'_>, heard: &str, corrected: &str) -> Result<()> {
        let rows: Vec<(String, String, i64, bool)> = {
            let mut stmt = tx.prepare_cached("SELECT heard, corrected, count, once FROM corrections")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<std::result::Result<_, _>>()?;
            rows
        };
        for (earlier, old, count, once) in rows {
            if earlier == heard || old == corrected || learn::heard_key(&old) != heard {
                continue;
            }
            tx.execute("DELETE FROM corrections WHERE heard = ?1 AND corrected = ?2", params![earlier, old])?;
            tx.execute(
                "INSERT INTO corrections (heard, corrected, count, last_seen, once) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (heard, corrected) DO UPDATE SET count = count + excluded.count, last_seen = excluded.last_seen,
                     once = max(once, excluded.once)",
                params![earlier, corrected, count, now(), once],
            )?;
            tx
                .execute("DELETE FROM terms WHERE normalized = ?1 AND source = ?2", params![normalize(&old), Source::Learned.as_str()])?;
        }
        Ok(())
    }

    /// Trusted corrections to apply to new dictations, best supported first.
    /// Phrases made only of dictionary words are left to the phonetic matcher,
    /// which knows when not to touch them; a blanket "can" → "Kahn" would not.
    pub fn corrections(&self) -> Result<Vec<LearnedCorrection>> {
        Ok(self.taught()?.into_iter().filter(|c| !learn::is_ordinary_phrase(&c.heard)).collect())
    }

    /// Every trusted correction, dictionary words included ("whisper" →
    /// "Wispr"). The cleanup model may make these where the sentence calls
    /// for it; they're never applied by rule.
    pub(crate) fn taught(&self) -> Result<Vec<LearnedCorrection>> {
        let mut stmt =
            self.conn.prepare_cached("SELECT heard, corrected, count, once FROM corrections ORDER BY count DESC, last_seen DESC")?;
        let rows: Vec<(String, String, i64, bool)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<std::result::Result<_, _>>()?;
        let mut out: Vec<LearnedCorrection> = Vec::new();
        for (heard, corrected, count, once) in rows {
            if is_trusted(count, once) && !out.iter().any(|c| c.heard == heard) {
                out.push(LearnedCorrection { heard, corrected });
            }
        }
        Ok(out)
    }

    /// Undo a learned correction, and the learned term if nothing else
    /// supports it.
    pub fn forget_correction(&mut self, heard: &str, corrected: &str) -> Result<bool> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute("DELETE FROM corrections WHERE heard = ?1 AND corrected = ?2", params![learn::heard_key(heard), corrected])?;
        let still_used: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM corrections WHERE corrected = ?1)", [corrected], |r| r.get(0))?;
        if !still_used {
            tx.execute("DELETE FROM terms WHERE normalized = ?1 AND source = ?2", params![normalize(corrected), Source::Learned.as_str()])?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    pub fn terms(&self, source: Option<Source>) -> Result<Vec<Term>> {
        let mut stmt = self.conn.prepare("SELECT term, source, weight, hits FROM terms WHERE ?1 IS NULL OR source = ?1 ORDER BY term")?;
        let rows = stmt.query_map([source.map(Source::as_str)], |r| {
            let src: String = r.get(1)?;
            Ok(Term { text: r.get(0)?, source: parse_source(&src), weight: r.get(2)?, hits: r.get(3)? })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn remove_term(&mut self, term: &str) -> Result<bool> {
        let norm = normalize(term);
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute("DELETE FROM terms WHERE normalized = ?1", [&norm])?;
        // Otherwise the corrections would keep writing the removed spelling.
        let targets: Vec<String> =
            tx.prepare_cached("SELECT DISTINCT corrected FROM corrections")?.query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        for corrected in targets.iter().filter(|c| normalize(c) == norm) {
            tx.execute("DELETE FROM corrections WHERE corrected = ?1", [corrected])?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// Exact spellings for a small set of normalized words, including names on screen.
    pub(crate) fn spellings_in(&self, normalized: &[&str]) -> Result<HashSet<String>> {
        let placeholders = vec!["?"; normalized.len()].join(", ");
        let mut stmt = self.conn.prepare_cached(&format!("SELECT term FROM terms WHERE normalized IN ({placeholders})"))?;
        let mut names = stmt.query_map(params_from_iter(normalized), |r| r.get(0))?.collect::<std::result::Result<HashSet<_>, _>>()?;
        names.extend(self.screen_names().iter().filter(|n| normalized.contains(&n.norm.as_str())).map(|n| n.term.clone()));
        Ok(names)
    }

    /// Distinct term spellings, keyed by normalized form. Used by the cleanup guardrail.
    pub fn spellings(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self.conn.prepare_cached("SELECT normalized, term FROM terms")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

/// Apply suggestions at or above `min_score` to `text`.
pub fn apply_suggestions(text: &str, suggestions: &[Suggestion], min_score: f64) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for s in suggestions.iter().filter(|s| s.score >= min_score) {
        if s.start < cursor {
            continue;
        }
        out.push_str(&text[cursor..s.start]);
        out.push_str(&s.term);
        cursor = s.end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Lowercase letters and digits only: "Pellam Fenwick-Transfer" → "marrow".
/// The phonetic encoder only understands ASCII, and slices its input by
/// byte, so an accented letter makes it panic. Accented Latin letters are
/// folded to their base letter and anything else outside ASCII is left out.
pub(crate) fn for_sound(normalized: &str) -> String {
    normalized
        .chars()
        .filter_map(|c| match c {
            c if c.is_ascii() => Some(c),
            'à'..='å' | 'ā' | 'ă' | 'ą' => Some('a'),
            'ç' | 'ć' | 'č' => Some('c'),
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => Some('e'),
            'ì'..='ï' | 'ī' | 'į' | 'ı' => Some('i'),
            'ñ' | 'ń' | 'ň' => Some('n'),
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => Some('o'),
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => Some('u'),
            'ý' | 'ÿ' => Some('y'),
            'ś' | 'š' | 'ß' => Some('s'),
            'ź' | 'ż' | 'ž' => Some('z'),
            'ł' => Some('l'),
            'đ' | 'ď' => Some('d'),
            'ř' => Some('r'),
            'ť' => Some('t'),
            'ğ' => Some('g'),
            _ => None,
        })
        .collect()
}

pub fn normalize(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn score_match(heard: &str, heard_norm: &str, words: usize, term: &str, term_norm: &str) -> Option<f64> {
    if heard_norm == term_norm {
        // Same letters. Only worth changing if the spelling actually differs
        // and the term carries capitalization or spacing the transcript lost.
        if heard == term {
            return None;
        }
        // An all-lowercase term only differs by case ("home" vs "Home"), which
        // isn't worth changing, unless the transcript split it into pieces
        // ("PG vector" → "pgvector").
        if !term.chars().any(char::is_uppercase) && words == 1 {
            return None;
        }
        return Some(if words > 1 || heard.chars().any(char::is_uppercase) { 0.97 } else { 0.93 });
    }
    let similarity = strsim::jaro_winkler(heard_norm, term_norm);
    // A sound-alike single word that's spelled very differently is usually a
    // real word ("can" vs "Kahn"), so demand more letter overlap for those.
    let floor = if words == 1 { 0.8 } else { 0.7 };
    if similarity < floor {
        return None;
    }
    Some(0.55 + 0.4 * similarity)
}

/// A sentence ends between these two words: not the dot in "node.js" or
/// after "Dr."
fn ends_sentence_between(text: &str, a: (usize, usize), b: (usize, usize)) -> bool {
    let between = &text[a.1..b.0];
    between.contains(['.', '!', '?'])
        && between.contains(char::is_whitespace)
        && !(between.trim_end() == "." && crate::filter::is_abbreviation(&text[..a.1]))
}

pub(crate) fn word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        let in_word = c.is_alphanumeric() || c == '\'' || c == '-';
        match (in_word, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                spans.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        spans.push((s, text.len()));
    }
    spans
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(i, _)| {
        let before = haystack[..i].chars().next_back();
        let after = haystack[i + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

fn parse_source(s: &str) -> Source {
    match s {
        "project" => Source::Project,
        "contact" => Source::Contact,
        "calendar" => Source::Calendar,
        "correction" => Source::Correction,
        "learned" => Source::Learned,
        "team" => Source::Team,
        _ => Source::User,
    }
}

/// Seen twice, or once when that one fix was a misheard name put right
/// straight after the dictation: nobody retypes "Karpathy" by accident.
fn is_trusted(count: i64, once: bool) -> bool {
    count >= 2 || (count >= 1 && once)
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_outside_ascii_do_not_crash_the_phonetic_index() {
        // rphonetic slices by byte and panicked on "Ôter" and friends.
        let mut index = VocabIndex::in_memory().unwrap();
        index.add_terms(Source::User, ["Siobhán", "Ôter", "Zoë", "北京", "naïve"]).unwrap();
        for text in ["Ôter le café à Zoë, c'est naïve.", "去北京 with Siobhán", "Ø Æ ß þ"] {
            index.suggest(text).unwrap();
        }
        assert_eq!(for_sound("siobhán"), "siobhan");
        assert_eq!(for_sound("北京"), "");
    }

    fn index() -> VocabIndex {
        let mut v = VocabIndex::in_memory().unwrap();
        v.add_terms(Source::Project, ["Corvane", "Tessaly", "Marrow", "home", "Brindle Ashdown"]).unwrap();
        v.add_terms(Source::Contact, ["Priya Raman", "Siobhan"]).unwrap();
        v
    }

    #[test]
    fn merges_split_names() {
        let v = index();
        let s = v.suggest("push the kin ju build").unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].heard, "kin ju");
        assert_eq!(s[0].term, "Corvane");
        assert!(s[0].score >= AUTO_APPLY_SCORE);
        assert_eq!(apply_suggestions("push the kin ju build", &s, AUTO_APPLY_SCORE), "push the Corvane build");
    }

    #[test]
    fn fixes_sound_alike_spelling() {
        let v = index();
        let s = v.suggest("the viressent repo").unwrap();
        assert_eq!(s.first().map(|s| s.term.as_str()), Some("Tessaly"));
    }

    #[test]
    fn restores_identifier_casing() {
        let v = index();
        let text = "deploy pellam fenwick transfer tonight";
        let s = v.suggest(text).unwrap();
        assert_eq!(apply_suggestions(text, &s, AUTO_APPLY_SCORE), "deploy Marrow tonight");
    }

    #[test]
    fn joins_split_lowercase_terms() {
        let mut v = index();
        v.add_terms(Source::User, ["pgvector"]).unwrap();
        let text = "review the PG vector migration";
        let s = v.suggest(text).unwrap();
        assert_eq!(apply_suggestions(text, &s, AUTO_APPLY_SCORE), "review the pgvector migration");
    }

    #[test]
    fn team_terms_round_trip_and_replace_only_their_source() {
        let mut v = index();
        v.replace_source(Source::Team, ["Kubernetes", "FnSpeak Cloud"]).unwrap();
        v.replace_source(Source::Team, ["FnSpeak Cloud"]).unwrap();
        let team: Vec<String> = v.terms(Some(Source::Team)).unwrap().into_iter().map(|t| t.text).collect();
        assert_eq!(team, vec!["FnSpeak Cloud".to_string()]);
        assert!(v.terms(None).unwrap().iter().any(|t| t.text == "Corvane" && t.source == Source::Project));
    }

    #[test]
    fn a_reader_sees_the_whole_source_during_replacement() {
        use std::sync::mpsc::channel;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mut writer = VocabIndex::open(dir.path().join("vocab.db")).unwrap();
        writer.add_terms(Source::Team, ["Old glossary"]).unwrap();
        let reader = writer.reopen().unwrap();

        let (inserting, is_inserting) = channel();
        let (resume, wait) = channel();
        let mid_edit = std::thread::scope(|scope| {
            let edit = scope.spawn(move || {
                let terms = std::iter::once_with(move || {
                    inserting.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    "New glossary"
                });
                writer.replace_source(Source::Team, terms).unwrap();
            });
            is_inserting.recv_timeout(Duration::from_secs(5)).unwrap();
            let mid_edit = reader.terms(Some(Source::Team));
            resume.send(()).unwrap();
            edit.join().unwrap();
            mid_edit.unwrap()
        });

        assert_eq!(mid_edit.into_iter().map(|t| t.text).collect::<Vec<_>>(), ["Old glossary"]);
        assert_eq!(reader.terms(Some(Source::Team)).unwrap().into_iter().map(|t| t.text).collect::<Vec<_>>(), ["New glossary"]);
    }

    #[test]
    fn a_name_that_is_right_does_not_swallow_its_neighbours() {
        let mut v = index();
        v.add_terms(Source::Learned, ["Scaniverse", "FnSpeak"]).unwrap();
        v.add_terms(Source::Project, ["fnspeak-ios"]).unwrap();
        v.add_terms(Source::Contact, ["Priya"]).unwrap();
        for said in ["Or is Scaniverse a catch-all?", "Can I do it with FnSpeak. Is it ready?", "I wonder if FnSpeak is ready."] {
            let s = v.suggest(said).unwrap();
            assert_eq!(apply_suggestions(said, &s, AUTO_APPLY_SCORE), said, "{s:?}");
        }
        // The name's own spelling is still put right, and nothing else.
        let said = "or is scaniverse a catch-all";
        assert_eq!(apply_suggestions(said, &v.suggest(said).unwrap(), AUTO_APPLY_SCORE), "or is Scaniverse a catch-all");
        // A dot that ends nothing.
        v.add_terms(Source::User, ["Node.js", "Dr. Rahman", "Dana", "Dana Reed"]).unwrap();
        assert!(v.suggest("we use node.js here").unwrap().iter().any(|s| s.term == "Node.js"));
        assert!(v.suggest("ask dr. Raman now").unwrap().iter().any(|s| s.term == "Dr. Rahman"));
        assert!(v.suggest("ask Dana Read about it").unwrap().iter().any(|s| s.term == "Dana Reed"));
        // A known first name next to a misspelled last name is still a match.
        assert!(v.suggest("ask Priya Rahman").unwrap().iter().any(|s| s.term == "Priya Raman"));
    }

    #[test]
    fn leaves_common_words_alone() {
        let v = index();
        assert!(v.suggest("I'm heading home now").unwrap().is_empty());
        assert!(v.suggest("you can do that").unwrap().is_empty());
    }

    #[test]
    fn a_name_does_not_replace_everyday_words_that_sound_like_it() {
        if !std::path::Path::new("/usr/share/dict/words").exists() {
            return;
        }
        let mut v = VocabIndex::in_memory().unwrap();
        v.add_terms(Source::Contact, ["Ben", "Trey", "Tom", "Andrew", "Rel", "Marc"]).unwrap();
        for said in [
            "that's been the big role of government",
            "we try to educate everyone",
            "it seems to me",
            "and we're continually putting into those",
            "I'm not real sure",
            "money be no object",
        ] {
            let s = v.suggest(said).unwrap();
            assert_eq!(apply_suggestions(said, &s, AUTO_APPLY_SCORE), said, "{s:?}");
        }
        // Written as a name mid-sentence, it is one, and may still be matched.
        assert!(v.suggest("I asked Mark about it").unwrap().iter().any(|s| s.term == "Marc"));
        assert!(v.suggest("there's a mark on it").unwrap().is_empty());
        v.add_terms(Source::Contact, ["Mom", "Rock", "Iman"]).unwrap();
        for said in ["I called my mom about the rock", "I'm an engineer"] {
            assert!(v.suggest(said).unwrap().is_empty(), "{said}");
        }
    }

    #[test]
    fn relevant_terms_prefers_matches_and_context() {
        let v = index();
        let s = v.suggest("ask priya raman").unwrap();
        let terms = v.relevant_terms("Re: Siobhan's notes", &s, 3).unwrap();
        assert_eq!(terms[0], "Priya Raman");
        assert_eq!(terms[1], "Siobhan");
        assert_eq!(terms.len(), 3);
    }

    #[test]
    fn a_fix_says_what_came_of_it() {
        let mut v = VocabIndex::in_memory().unwrap();
        let outcome = |v: &mut VocabIndex, a: &str, b: &str, known: &[&str]| {
            let known: Vec<String> = known.iter().map(|k| k.to_string()).collect();
            v.learn_from_fix(a, b, &known).unwrap().into_iter().map(|f| f.outcome).collect::<Vec<_>>()
        };
        // A name is learned at once.
        assert_eq!(outcome(&mut v, "Tell Kenju the build is ready.", "Tell Corvane the build is ready.", &[]), [FixOutcome::Learned]);
        // An ordinary-looking word takes two fixes, and says so.
        assert_eq!(outcome(&mut v, "Use pg vector for search.", "Use pgvector for search.", &[]), [FixOutcome::NeedsAnother]);
        assert_eq!(outcome(&mut v, "Does pg vector need it?", "Does pgvector need it?", &[]), [FixOutcome::Learned]);
        // Already learned: nothing more to say.
        assert!(outcome(&mut v, "Is pg vector slow?", "Is pgvector slow?", &[]).is_empty());
        // Two real words that sound the same are left to the sentence.
        assert_eq!(outcome(&mut v, "I wood like that.", "I would like that.", &[]), [FixOutcome::SoundAlike]);
        assert_eq!(outcome(&mut v, "Pass the mike over.", "Pass the mic over.", &[]), [FixOutcome::SoundAlike]);
        // Off the list, the shell's dictionary says what a real word is.
        assert!(outcome(&mut v, "It was a grate day out.", "It was a great day out.", &[]) == [FixOutcome::SoundAlike]);
        assert!(outcome(&mut v, "Call Bryn about the keys.", "Call Brynn about the keys.", &["bryn", "brynn"]) == [FixOutcome::SoundAlike]);
        // A change of word is still nothing.
        assert!(outcome(&mut v, "Let's ship it on Friday.", "Let's push it on Monday.", &["ship", "push", "friday", "monday"]).is_empty());

        let pairs: Vec<(String, String)> = v.sound_alikes().unwrap().into_iter().map(|c| (c.heard, c.corrected)).collect();
        assert!(pairs.contains(&("mike".into(), "mic".into())));
        assert_eq!(v.sound_alikes_in("Is Mike here, or would he rather not?").unwrap(), [("mike".to_string(), "mic".to_string())]);
        assert!(v.forget_sound_alike("mike", "mic").unwrap());
        assert!(v.sound_alikes_in("Is Mike here?").unwrap().is_empty());
        // Only "Corvane" and "pgvector" became rules.
        assert_eq!(v.corrections().unwrap().len(), 2);
    }

    #[test]
    fn names_on_screen_are_matched_for_this_dictation_only() {
        let mut v = VocabIndex::in_memory().unwrap();
        let seen: Vec<String> = ["Sure", "The", "Karpathy", "Hugging", "Face", "Karpathy", "GPT", "it", "Sutskever"].map(String::from).to_vec();
        let kept = v.set_screen_names(&seen);
        assert!(kept.contains(&"Karpathy".to_string()) && kept.contains(&"Sutskever".to_string()), "{kept:?}");
        assert!(!kept.iter().any(|k| k == "Sure" || k == "The" || k == "it"), "{kept:?}");
        assert_eq!(kept.iter().filter(|k| *k == "Karpathy").count(), 1);

        let said = "I watched the talk karpathi gave on tokenizers";
        let s = v.suggest(said).unwrap();
        assert_eq!(apply_suggestions(said, &s, AUTO_APPLY_SCORE), "I watched the talk Karpathy gave on tokenizers");
        // Everyday words still aren't turned into a name on screen.
        assert!(v.suggest("the face of it").unwrap().is_empty());
        // The speech engine hears about them first.
        assert_eq!(v.relevant_terms("", &[], 40).unwrap().first().map(String::as_str), Some("Karpathy"));
        // Never kept: not in the vocabulary, and gone with the next dictation.
        assert!(v.terms(None).unwrap().is_empty());
        v.set_screen_names(&[]);
        assert!(v.suggest(said).unwrap().is_empty());
        assert!(v.relevant_terms("", &[], 40).unwrap().is_empty());
    }

    #[test]
    fn karpathi_fixed_once_is_applied_from_the_next_dictation() {
        let mut v = VocabIndex::in_memory().unwrap();
        let ctx = FixContext { seconds_after: Some(9.0), raw: false };
        let fixes = v.learn_from_fix_in("Karpathi said tokenizers are the root of it.", "Karpathy said tokenizers are the root of it.", &[], &ctx).unwrap();
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].outcome, FixOutcome::Learned);
        assert_eq!(apply_corrections("Did Karpathi post the video?", &v.corrections().unwrap()), "Did Karpathy post the video?");
        // It shows in the vocabulary, and taking it out there undoes it.
        assert!(v.terms(Some(Source::Learned)).unwrap().iter().any(|t| t.text == "Karpathy"));
        assert!(v.remove_term("Karpathy").unwrap());
        assert!(v.corrections().unwrap().is_empty());
        // The pill's undo does the same.
        v.learn_from_fix_in("Karpathi again.", "Karpathy again.", &[], &ctx).unwrap();
        assert!(v.forget_correction("karpathi", "Karpathy").unwrap());
        assert!(v.corrections().unwrap().is_empty() && v.terms(None).unwrap().is_empty());
    }

    #[test]
    fn a_name_fix_waits_for_a_second_when_the_context_is_wrong() {
        let outcomes = |ctx: FixContext| {
            let mut v = VocabIndex::in_memory().unwrap();
            let mut out = v.learn_from_fix_in("Ask Karpathi.", "Ask Karpathy.", &[], &ctx).unwrap();
            out.extend(v.learn_from_fix_in("Ask Karpathi now.", "Ask Karpathy now.", &[], &ctx).unwrap());
            out.into_iter().map(|f| f.outcome).collect::<Vec<_>>()
        };
        // Raw mode, or a fix long after the dictation: two fixes, as before.
        assert_eq!(outcomes(FixContext { seconds_after: Some(5.0), raw: true }), [FixOutcome::NeedsAnother, FixOutcome::Learned]);
        assert_eq!(outcomes(FixContext { seconds_after: Some(600.0), raw: false }), [FixOutcome::NeedsAnother, FixOutcome::Learned]);
        // Soon after: learned at once, and the second fix is old news.
        assert_eq!(outcomes(FixContext { seconds_after: Some(30.0), raw: false }), [FixOutcome::Learned]);
    }

    #[test]
    fn several_fixed_names_in_one_edit_wait_for_a_second() {
        let mut v = VocabIndex::in_memory().unwrap();
        let fixes = v.learn_from_fix("Tell Kenju and Karpathi hi.", "Tell Corvane and Karpathy hi.", &[]).unwrap();
        assert!(fixes.iter().all(|f| f.outcome == FixOutcome::NeedsAnother), "{fixes:?}");
        assert!(v.corrections().unwrap().is_empty());
    }

    #[test]
    fn names_learned_once_before_the_rule_changed_keep_applying() {
        // A database from before the `once` column, with a name fixed once.
        let dir = std::env::temp_dir().join(format!("fnspeak-vocab-once-{}", std::process::id()));
        let clean = || ["", "-wal", "-shm"].iter().for_each(|ext| drop(std::fs::remove_file(format!("{}{ext}", dir.display()))));
        clean();
        {
            let conn = Connection::open(&dir).unwrap();
            conn.execute_batch(
                "CREATE TABLE corrections (heard TEXT NOT NULL, corrected TEXT NOT NULL, count INTEGER NOT NULL DEFAULT 1,
                     last_seen INTEGER NOT NULL, PRIMARY KEY (heard, corrected));
                 INSERT INTO corrections VALUES ('kenju', 'Corvane', 1, 1), ('pg vector', 'pgvector', 1, 1);",
            )
            .unwrap();
        }
        let v = VocabIndex::open(&dir).unwrap();
        assert_eq!(v.corrections().unwrap(), [LearnedCorrection { heard: "kenju".into(), corrected: "Corvane".into() }]);
        drop(v);
        // Opening again doesn't trip over the column it added.
        assert_eq!(VocabIndex::open(&dir).unwrap().corrections().unwrap().len(), 1);
        clean();
    }

    #[test]
    fn corrections_promote_after_two() {
        let mut v = VocabIndex::in_memory().unwrap();
        assert!(!v.record_correction("pg vector", "pgvector").unwrap());
        assert!(v.terms(Some(Source::Learned)).unwrap().is_empty());
        assert!(v.corrections().unwrap().is_empty());
        assert!(v.record_correction("PG vector", "pgvector").unwrap());
        assert_eq!(v.terms(Some(Source::Learned)).unwrap()[0].text, "pgvector");
        assert_eq!(v.corrections().unwrap()[0].heard, "pg vector");
    }

    #[test]
    fn names_promote_at_once() {
        let mut v = VocabIndex::in_memory().unwrap();
        let learned = v.learn_from_edit("Push the kin ju build.", "Push the Corvane build.").unwrap();
        assert_eq!(learned, [LearnedCorrection { heard: "kin ju".into(), corrected: "Corvane".into() }]);
        assert_eq!(v.terms(None).unwrap()[0].source, Source::Learned);
        // Already trusted: seeing it again isn't news.
        assert!(v.learn_from_edit("Push the kin ju build.", "Push the Corvane build.").unwrap().is_empty());
    }

    #[test]
    fn learned_terms_reach_speech_hints() {
        let mut v = index();
        v.learn_from_edit("Ask Priya about it.", "Ask Pria about it.").unwrap();
        assert!(v.relevant_terms("", &[], 40).unwrap().contains(&"Pria".to_string()));
    }

    #[test]
    fn known_terms_are_not_duplicated() {
        let mut v = index();
        assert!(v.record_correction("kenju", "Corvane").unwrap());
        assert!(v.terms(Some(Source::Learned)).unwrap().is_empty());
        assert_eq!(v.corrections().unwrap().len(), 1);
    }

    #[test]
    fn common_heard_words_are_not_blanket_replaced() {
        let mut v = VocabIndex::in_memory().unwrap();
        v.record_correction("can", "Kahn").unwrap();
        v.record_correction("can", "Kahn").unwrap();
        assert!(v.corrections().unwrap().is_empty());
        assert_eq!(v.terms(Some(Source::Learned)).unwrap()[0].text, "Kahn");
    }

    #[test]
    fn forgetting_removes_the_learned_term() {
        let mut v = VocabIndex::in_memory().unwrap();
        v.learn_from_edit("Kenju is live.", "Corvane is live.").unwrap();
        v.record_correction("kin ju", "Corvane").unwrap();
        assert!(v.forget_correction("kenju", "Corvane").unwrap());
        assert_eq!(v.terms(None).unwrap().len(), 1, "still backed by kin ju");
        v.forget_correction("kin ju", "Corvane").unwrap();
        assert!(v.terms(None).unwrap().is_empty());
        assert!(v.corrections().unwrap().is_empty());
    }

    #[test]
    fn a_second_fix_retargets_the_first() {
        let mut v = VocabIndex::in_memory().unwrap();
        // "kenju" was fixed to "Kenjoo", then "Kenjoo" itself to "Corvane".
        assert!(v.record_correction("kenju", "Kenjoo").unwrap());
        // Not a name fix on its own, but it carries the first one's trust.
        v.record_correction("Kenjoo", "Corvane").unwrap();
        let rules = v.corrections().unwrap();
        assert!(rules.contains(&LearnedCorrection { heard: "kenju".into(), corrected: "Corvane".into() }));
        assert!(!rules.iter().any(|c| c.corrected == "Kenjoo"));
        // The rejected spelling doesn't linger in the vocabulary either.
        let terms: Vec<String> = v.terms(None).unwrap().into_iter().map(|t| t.text).collect();
        assert!(terms.contains(&"Corvane".to_string()) && !terms.contains(&"Kenjoo".to_string()));
    }

    #[test]
    fn chains_learned_earlier_are_settled_on_open() {
        let mut v = VocabIndex::in_memory().unwrap();
        v.conn
            .execute_batch(
                "INSERT INTO corrections (heard, corrected, count, last_seen, once) VALUES
                     ('kenju', 'Kenjoo', 1, 100, 1), ('kenjoo', 'Corvane', 1, 200, 1);",
            )
            .unwrap();
        v.add_terms(Source::Learned, ["Kenjoo", "Corvane"]).unwrap();
        v.settle_correction_chains().unwrap();
        let rules = v.corrections().unwrap();
        assert!(rules.contains(&LearnedCorrection { heard: "kenju".into(), corrected: "Corvane".into() }));
        assert!(!rules.iter().any(|c| c.corrected == "Kenjoo"));
        assert!(!v.terms(None).unwrap().iter().any(|t| t.text == "Kenjoo"));
    }

    #[test]
    fn a_dictionary_word_is_never_rewritten_wholesale() {
        // Only where the system word list exists (macOS).
        if !std::path::Path::new("/usr/share/dict/words").exists() {
            return;
        }
        let mut v = VocabIndex::in_memory().unwrap();
        v.record_correction("whisper", "Wispr").unwrap();
        v.record_correction("whisper", "Wispr").unwrap();
        v.record_correction("kenju", "Corvane").unwrap();
        let rules = v.corrections().unwrap();
        assert!(!rules.iter().any(|c| c.heard == "whisper"));
        assert!(rules.iter().any(|c| c.heard == "kenju"));
        // The spelling is still learned, for the speech model and the phonetic matcher.
        assert!(v.terms(None).unwrap().iter().any(|t| t.text == "Wispr"));
    }

    #[test]
    fn removing_a_term_drops_its_corrections() {
        let mut v = VocabIndex::in_memory().unwrap();
        v.learn_from_edit("Kenju is live.", "Corvane is live.").unwrap();
        assert!(v.remove_term("Corvane").unwrap());
        assert!(v.corrections().unwrap().is_empty());
    }

    #[test]
    fn usage_increments_hits() {
        let mut v = index();
        v.record_usage("Shipped Corvane today").unwrap();
        let corvane = v.terms(Some(Source::Project)).unwrap().into_iter().find(|t| t.text == "Corvane").unwrap();
        assert_eq!(corvane.hits, 1);
    }
}
