// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Word packs: shared datasets of known terms, such as the apps people have
//! on their phones. One JSON file per pack in `wordpacks/packs/`, read by
//! this module on the desktop and by the iPhone app's own loader, so both
//! correct transcripts against the same data. `wordpacks/README.md`
//! documents the format and the matching rules.
//!
//! A pack entry gives a term's written form (`DoorDash`), the ways speech
//! models mangle it (`door dash`), and whether a wrongly cased copy of the
//! term itself may be fixed (`doordash` → `DoorDash`). Packs are parsed once;
//! the enabled ones compile into one [`PhraseRules`] index.

use super::learn::{self, match_key, PhraseRules};
use super::normalize;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The newest pack format this build reads. A file with a higher `format`
/// is skipped rather than half understood.
pub const FORMAT: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("pack format {found} is newer than this version reads ({FORMAT})")]
    Format { found: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WordPack {
    pub format: u32,
    /// Stable identifier, also the file name: `phone-apps`.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    /// BCP 47 language the pack is for, e.g. `en`.
    #[serde(default)]
    pub locale: Option<String>,
    /// Where the pack applies (`ios`, `macos`, `windows`). Empty means everywhere.
    #[serde(default)]
    pub platforms: Vec<String>,
    /// Whether the pack is on until the user says otherwise.
    #[serde(default = "yes")]
    pub default_enabled: bool,
    /// Where the data came from, for whoever maintains it.
    #[serde(default)]
    pub sources: Vec<String>,
    pub entries: Vec<PackEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackEntry {
    /// The written form: `DoorDash`.
    pub term: String,
    /// How speech-to-text writes it instead: `door dash`. Matched as whole
    /// words, ignoring case.
    #[serde(default)]
    pub sounds_like: Vec<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// The term written in the wrong case (`youtube`) may be fixed. Only for
    /// names that aren't ordinary words.
    #[serde(default)]
    pub fix_case: bool,
    /// Worth giving a speech model as a hint even when nothing on screen
    /// mentions it. Used where there's no personal vocabulary to send.
    #[serde(default)]
    pub hint: bool,
}

fn yes() -> bool {
    true
}

impl WordPack {
    pub fn parse(json: &str) -> Result<Self, PackError> {
        #[derive(Deserialize)]
        struct Header {
            format: u32,
        }
        let found = serde_json::from_str::<Header>(json)?.format;
        if found > FORMAT {
            return Err(PackError::Format { found });
        }
        Ok(serde_json::from_str(json)?)
    }

    /// Every `*.json` in `dir`, sorted by file name. A file that doesn't
    /// parse is skipped and described in the second list.
    pub fn load_dir(dir: &Path) -> std::io::Result<(Vec<WordPack>, Vec<String>)> {
        let mut files: Vec<_> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        let (mut packs, mut skipped) = (Vec::new(), Vec::new());
        for path in files {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| WordPack::parse(&t).map_err(|e| e.to_string())) {
                Ok(pack) => packs.push(pack),
                Err(e) => {
                    log::warn!("word pack {name} skipped: {e}");
                    skipped.push(format!("{name}: {e}"));
                }
            }
        }
        Ok((packs, skipped))
    }

    pub fn applies_to(&self, platform: &str) -> bool {
        self.platforms.is_empty() || self.platforms.iter().any(|p| p == platform)
    }

    /// Mistakes in the data: duplicates, a mangled form claimed by two
    /// terms, a rule that would rewrite an everyday word. The shipped packs
    /// must have none (a test checks).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.format == 0 || self.format > FORMAT {
            out.push(format!("unsupported format {}", self.format));
        }
        if self.id.is_empty() || !self.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            out.push(format!("id {:?} should be lowercase letters, digits and hyphens", self.id));
        }
        if self.title.trim().is_empty() || self.version.trim().is_empty() {
            out.push("title and version are required".into());
        }

        let terms: HashMap<String, &str> = self.entries.iter().map(|e| (match_key(&e.term), e.term.as_str())).collect();
        let mut seen_terms: HashSet<String> = HashSet::new();
        let mut claimed: HashMap<String, &str> = HashMap::new();
        for e in &self.entries {
            let term_key = match_key(&e.term);
            if e.term.trim() != e.term || term_key.is_empty() {
                out.push(format!("{:?}: term is empty or has spaces around it", e.term));
            }
            // A trailing apostrophe isn't part of the matched word, so a
            // second pass would add another one.
            if e.term.starts_with(['\'', '’', '-']) || e.term.ends_with(['\'', '’', '-']) {
                out.push(format!("{:?}: term can't start or end with an apostrophe or hyphen", e.term));
            }
            if !seen_terms.insert(term_key.clone()) {
                out.push(format!("{:?}: listed twice", e.term));
            }
            if e.fix_case {
                if !e.term.chars().any(char::is_uppercase) {
                    out.push(format!("{:?}: fix_case on an all-lowercase term does nothing", e.term));
                }
                if learn::is_ordinary_phrase(&e.term) {
                    out.push(format!("{:?}: fix_case would capitalize an everyday word", e.term));
                }
            }
            let mut own: HashSet<String> = HashSet::new();
            for heard in &e.sounds_like {
                let key = match_key(heard);
                if key.is_empty() {
                    out.push(format!("{:?}: empty sounds_like", e.term));
                    continue;
                }
                if !own.insert(key.clone()) {
                    out.push(format!("{:?}: sounds_like {heard:?} listed twice", e.term));
                }
                if key == term_key {
                    out.push(format!("{:?}: sounds_like {heard:?} is the term itself; use fix_case", e.term));
                    continue;
                }
                if let Some(other) = terms.get(&key) {
                    out.push(format!("{:?}: sounds_like {heard:?} is the term {other:?}", e.term));
                }
                if let Some(other) = claimed.insert(key.clone(), &e.term) {
                    if other != e.term {
                        out.push(format!("sounds_like {heard:?} points at both {other:?} and {:?}", e.term));
                    }
                }
                if !key.contains(' ') && learn::is_ordinary_phrase(&key) {
                    out.push(format!("{:?}: sounds_like {heard:?} is an everyday word", e.term));
                }
            }
        }
        out
    }
}

/// Mangled forms claimed by different terms in different packs.
pub fn conflicts(packs: &[WordPack]) -> Vec<String> {
    let mut claimed: HashMap<String, (&str, &str)> = HashMap::new();
    let mut out = Vec::new();
    for pack in packs {
        for e in &pack.entries {
            let keys = e.sounds_like.iter().map(|s| match_key(s)).chain(e.fix_case.then(|| match_key(&e.term)));
            for key in keys {
                match claimed.get(&key) {
                    Some((other_pack, other)) if *other != e.term && *other_pack != pack.id => {
                        out.push(format!("{key:?} is {other:?} in {other_pack} but {:?} in {}", e.term, pack.id))
                    }
                    Some(_) => {}
                    None => {
                        claimed.insert(key, (&pack.id, &e.term));
                    }
                }
            }
        }
    }
    out
}

/// What the user has taught FnSpeak, which always wins over a pack.
#[derive(Clone, Debug, Default)]
pub struct UserVocab {
    /// Heard phrases the user has their own correction for (match keys).
    pub heard: HashSet<String>,
    /// The user's terms by normalized form ("doordash" → "Doordash").
    pub spellings: HashMap<String, String>,
}

impl UserVocab {
    pub fn from_terms<I, S>(terms: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let spellings = terms.into_iter().map(|t| (normalize(t.as_ref()), t.as_ref().to_string())).collect();
        UserVocab { heard: HashSet::new(), spellings }
    }
}

/// The packs that are loaded, which of them are on, and the compiled
/// matcher for those.
#[derive(Clone, Debug, Default)]
pub struct WordPacks {
    packs: Vec<WordPack>,
    enabled: HashSet<String>,
    rules: PhraseRules,
    /// Terms of the enabled packs, each once, in pack order.
    terms: Vec<String>,
    hints: Vec<String>,
}

impl WordPacks {
    /// Packs sorted by id, the default-on ones enabled.
    pub fn new(mut packs: Vec<WordPack>) -> Self {
        packs.sort_by(|a, b| a.id.cmp(&b.id));
        packs.dedup_by(|a, b| a.id == b.id);
        let enabled = packs.iter().filter(|p| p.default_enabled).map(|p| p.id.clone()).collect();
        let mut out = WordPacks { packs, enabled, ..Default::default() };
        out.compile();
        out
    }

    /// Only the packs meant for `platform` ("macos", "ios", "windows").
    pub fn for_platform(packs: Vec<WordPack>, platform: &str) -> Self {
        Self::new(packs.into_iter().filter(|p| p.applies_to(platform)).collect())
    }

    pub fn load_dir(dir: &Path, platform: &str) -> std::io::Result<Self> {
        Ok(Self::for_platform(WordPack::load_dir(dir)?.0, platform))
    }

    pub fn packs(&self) -> &[WordPack] {
        &self.packs
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.contains(id)
    }

    /// Turn a pack on or off. False if no such pack is loaded.
    pub fn set_enabled(&mut self, id: &str, on: bool) -> bool {
        if !self.packs.iter().any(|p| p.id == id) {
            return false;
        }
        let changed = if on { self.enabled.insert(id.to_string()) } else { self.enabled.remove(id) };
        if changed {
            self.compile();
        }
        true
    }

    /// True when no enabled pack would change anything.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.terms.is_empty()
    }

    /// Fix misheard and miscased pack terms in `text`. A phrase the user has
    /// their own correction for is left to it, and a term the user spells
    /// their own way is written their way.
    pub fn apply(&self, text: &str, user: &UserVocab) -> String {
        self.rules.apply_with(text, |heard, term| {
            if user.heard.contains(heard) {
                return None;
            }
            let (heard_norm, term_norm) = (normalize(heard), normalize(term));
            if heard_norm != term_norm && user.spellings.contains_key(&heard_norm) {
                return None;
            }
            Some(user.spellings.get(&term_norm).cloned().unwrap_or_else(|| term.to_string()))
        })
    }

    /// Enabled terms written exactly (same case, whole words) in `text`,
    /// for speech hints: a name on screen is likely to be said.
    pub fn terms_in(&self, text: &str) -> Vec<String> {
        if text.trim().is_empty() {
            return Vec::new();
        }
        self.terms.iter().filter(|t| contains_exact(text, t)).cloned().collect()
    }

    /// Enabled terms marked as hints, in pack order.
    pub fn hint_terms(&self) -> &[String] {
        &self.hints
    }

    fn compile(&mut self) {
        let mut rules = PhraseRules::default();
        let (mut terms, mut hints) = (Vec::new(), Vec::new());
        let mut seen = HashSet::new();
        for pack in self.packs.iter().filter(|p| self.enabled.contains(&p.id)) {
            for e in &pack.entries {
                // First pack (by id) to claim a phrase keeps it.
                for heard in &e.sounds_like {
                    rules.push(heard, &e.term);
                }
                if e.fix_case {
                    rules.push(&e.term, &e.term);
                }
                if seen.insert(e.term.clone()) {
                    terms.push(e.term.clone());
                    if e.hint {
                        hints.push(e.term.clone());
                    }
                }
            }
        }
        self.rules = rules;
        self.terms = terms;
        self.hints = hints;
    }
}

/// `term` appears in `text` with the same spelling and case, as whole words.
fn contains_exact(text: &str, term: &str) -> bool {
    text.match_indices(term).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + term.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(json_entries: &str) -> WordPack {
        WordPack::parse(&format!(r#"{{"format":1,"id":"test","title":"Test","version":"1","entries":[{json_entries}]}}"#)).unwrap()
    }

    #[test]
    fn parses_and_ignores_unknown_fields() {
        let p = WordPack::parse(
            r#"{"format":1,"id":"x","title":"X","version":"1","shiny":true,
                "entries":[{"term":"DoorDash","sounds_like":["door dash"],"fix_case":true,"aliases":["DD"]}]}"#,
        )
        .unwrap();
        assert_eq!(p.entries[0].sounds_like, ["door dash"]);
        assert!(p.default_enabled && p.platforms.is_empty() && !p.entries[0].hint);
    }

    #[test]
    fn rejects_a_newer_format() {
        let err = WordPack::parse(r#"{"format":2,"id":"x","title":"X","version":"1","entries":[]}"#).unwrap_err();
        assert!(matches!(err, PackError::Format { found: 2 }));
        assert!(WordPack::parse("{\"id\":1}").is_err());
    }

    #[test]
    fn finds_contradictions() {
        let p = pack(
            r#"{"term":"DoorDash","sounds_like":["door dash","doordash"]},
               {"term":"Door Dasher","sounds_like":["door  dash"]},
               {"term":"Lyft","sounds_like":["lift"]},
               {"term":"Signal","fix_case":true},
               {"term":"Venmo","sounds_like":["DoorDash"]}"#,
        );
        let problems = p.problems().join("\n");
        assert!(problems.contains("is the term itself"), "{problems}");
        assert!(problems.contains("points at both"), "{problems}");
        assert!(problems.contains("is the term \"DoorDash\""), "{problems}");
        if Path::new("/usr/share/dict/words").exists() {
            assert!(problems.contains("\"lift\" is an everyday word"), "{problems}");
            assert!(problems.contains("capitalize an everyday word"), "{problems}");
        }
    }

    #[test]
    fn toggles_and_respects_the_user() {
        let mut packs = WordPacks::new(vec![pack(r#"{"term":"DoorDash","sounds_like":["door dash"],"fix_case":true,"hint":true}"#)]);
        let none = UserVocab::default();
        assert_eq!(packs.apply("order on door dash", &none), "order on DoorDash");
        assert_eq!(packs.hint_terms(), ["DoorDash"]);
        assert!(packs.set_enabled("test", false));
        assert_eq!(packs.apply("order on door dash", &none), "order on door dash");
        assert!(!packs.set_enabled("nope", true));
        packs.set_enabled("test", true);

        let user = UserVocab::from_terms(["Doordash"]);
        assert_eq!(packs.apply("order on door dash", &user), "order on Doordash");
        let mut user = UserVocab::default();
        user.heard.insert("door dash".into());
        assert_eq!(packs.apply("order on door dash", &user), "order on door dash");
    }

    #[test]
    fn finds_terms_on_screen() {
        let packs = WordPacks::new(vec![pack(r#"{"term":"DoorDash"},{"term":"Disney+"},{"term":"Target"}"#)]);
        assert_eq!(packs.terms_in("Your DoorDash order and Disney+ trial"), ["DoorDash", "Disney+"]);
        assert!(packs.terms_in("the target for doordash").is_empty());
        assert!(packs.terms_in("DoorDashers").is_empty());
    }
}
