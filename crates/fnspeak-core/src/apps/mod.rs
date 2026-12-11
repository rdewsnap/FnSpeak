// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What each kind of app expects: its vocabulary, its commands, and which
//! spoken words stand for symbols there.
//!
//! Apps are grouped into families (terminals, chat, mail, ...). Each family
//! is one TOML file in `families/`, built into the binary. Files with the
//! same shape in the user's `Apps` folder add to a built-in family (same
//! `id`) or define a new one, and win wherever the two disagree.
//!
//! The context decides which families apply: the app's bundle id first, then
//! the page (URL or window title) for browsers, and the window title for
//! tools that run inside another app, such as a coding agent in a terminal.
//! The result is a [`Profile`], which the rule stage in [`rules`] and the
//! cleanup prompt both read.

pub mod rules;

use crate::context::{DictationContext, Style};
use crate::vocab::learn::{heard_key, is_ordinary_phrase};
use crate::vocab::{normalize, LearnedCorrection, Source, Suggestion, VocabIndex};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// The family every profile ends with: rules that hold in any app.
pub const COMMON: &str = "common";
/// Window titles name the page in these apps unless a family says otherwise.
const BROWSERS: &str = "browsers";

const BUILTIN: &[(&str, &str)] = &[
    ("agents", include_str!("families/agents.toml")),
    ("ai_chat", include_str!("families/ai_chat.toml")),
    ("browsers", include_str!("families/browsers.toml")),
    ("chat", include_str!("families/chat.toml")),
    ("code_hosts", include_str!("families/code_hosts.toml")),
    ("common", include_str!("families/common.toml")),
    ("design", include_str!("families/design.toml")),
    ("docs", include_str!("families/docs.toml")),
    ("editors", include_str!("families/editors.toml")),
    ("mail", include_str!("families/mail.toml")),
    ("notes", include_str!("families/notes.toml")),
    ("sheets", include_str!("families/sheets.toml")),
    ("social", include_str!("families/social.toml")),
    ("terminal", include_str!("families/terminal.toml")),
    ("trackers", include_str!("families/trackers.toml")),
];

/// How to write a family file. Put in the user's folder so the format is
/// at hand where the files go.
pub const README: &str = include_str!("families/README.md");

/// One family file.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Family {
    pub id: String,
    pub name: String,
    /// The writing style for these apps when the user hasn't picked one.
    pub style: Option<Style>,
    /// Bundle ids (or Windows exe names), any case.
    pub apps: Vec<String>,
    pub app_prefixes: Vec<String>,
    /// URL substrings.
    pub sites: Vec<String>,
    /// Window-title substrings, looked at inside the families in `inside`.
    pub titles: Vec<String>,
    /// Where `titles` count. Empty means browsers.
    pub inside: Vec<String>,
    /// Other families whose entries these apps also use.
    pub include: Vec<String>,
    /// Terms the speech model should expect here, most important first.
    pub vocabulary: Vec<String>,
    /// Words only the speech model is told to expect, such as code
    /// keywords. Unlike `vocabulary` they're never matched by sound or
    /// shown to the cleanup model, so prose can't be respelled to them.
    pub speech: Vec<String>,
    /// Conventions that need judgment, for the cleanup model.
    pub hints: Vec<String>,
    /// What gets transcribed, lowercase, and what was meant.
    pub heard: BTreeMap<String, String>,
    pub slash: Slash,
    /// Command-line tools and their subcommands.
    pub tools: BTreeMap<String, Vec<String>>,
    /// Long flags with a hyphen in them, so "dash dash no verify" joins up.
    pub flags: Vec<String>,
    /// Flags whose value is free text and gets quoted.
    pub quote_after: Vec<String>,
    pub extensions: Vec<String>,
    pub dotfiles: Vec<String>,
    pub tlds: Vec<String>,
    pub channels: Vec<String>,
    /// Names that take "@" at the start of a sentence whatever their case.
    pub mentions: Vec<String>,
    pub functions: Vec<String>,
    pub units: BTreeMap<String, String>,
    /// Rules with nothing to configure, switched on by name.
    pub rules: Vec<String>,
    pub symbol: Vec<Symbol>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Slash {
    pub position: Position,
    /// "slash" plus any word is a command, not only the listed ones.
    pub any: bool,
    pub commands: Vec<String>,
}

/// Where "slash" has to be said for it to start a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    /// First words of the dictation.
    #[default]
    Dictation,
    /// First words of the dictation, in an empty field.
    Field,
    /// First words of the dictation, at the start of a line.
    Line,
}

/// A spoken form and the symbol it stands for. `rule` names the position
/// it's allowed in; see [`rules`] for the list.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Symbol {
    pub say: Vec<String>,
    pub write: String,
    pub rule: String,
    /// For `command_line` symbols: "both", "none" or "spaced".
    pub glue: String,
}

/// A slash command as spoken and as typed.
#[derive(Clone, Debug)]
pub struct SlashCommand {
    pub words: Vec<String>,
    pub write: String,
    pub position: Position,
}

/// Everything that applies to one dictation, most specific family first.
#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub ids: Vec<String>,
    /// The most specific family's name.
    pub name: String,
    pub vocabulary: Vec<String>,
    pub speech: Vec<String>,
    pub hints: Vec<String>,
    pub heard: Vec<LearnedCorrection>,
    pub slash: Vec<SlashCommand>,
    pub slash_any: Option<Position>,
    pub tools: HashMap<String, HashSet<String>>,
    /// Spoken words and the flag they make, longest first.
    pub flags: Vec<(Vec<String>, String)>,
    pub quote_after: HashSet<String>,
    pub extensions: HashSet<String>,
    pub dotfiles: Vec<(Vec<String>, String)>,
    pub tlds: HashSet<String>,
    pub channels: HashSet<String>,
    pub mentions: HashSet<String>,
    pub functions: HashSet<String>,
    pub units: HashMap<String, String>,
    pub rules: HashSet<String>,
    pub symbols: Vec<Symbol>,
}

impl Profile {
    pub fn is(&self, family: &str) -> bool {
        self.ids.iter().any(|id| id == family)
    }

    pub fn has(&self, rule: &str) -> bool {
        self.rules.contains(rule)
    }

    /// Symbols for one rule, as (spoken words, written), longest first.
    pub(crate) fn spoken(&self, rule: &str) -> Vec<(Vec<String>, &Symbol)> {
        let mut out: Vec<(Vec<String>, &Symbol)> = self
            .symbols
            .iter()
            .filter(|s| s.rule == rule)
            .flat_map(|s| s.say.iter().map(move |say| (say.split_whitespace().map(str::to_lowercase).collect(), s)))
            .collect();
        out.sort_by_key(|(words, _)| std::cmp::Reverse(words.len()));
        out
    }
}

type FamilyIndexes = HashMap<String, OnceLock<Option<Mutex<VocabIndex>>>>;

#[derive(Clone)]
pub struct AppKnowledge {
    /// The user's families first, so they're matched first.
    families: Arc<Vec<Family>>,
    /// A sound-alike index per family with vocabulary, built the first
    /// time a dictation in one of that family's apps needs it. A server
    /// makes a fresh `AppKnowledge` for every request, and building them
    /// all up front was most of the time its text rules took.
    indexes: Arc<FamilyIndexes>,
    /// Off, and every app gets an empty profile.
    pub enabled: bool,
    /// Files in the user's folder that couldn't be read, with the reason.
    pub errors: Vec<String>,
    /// How many files from the user's folder are in use.
    pub custom_files: usize,
}

/// Top-level lists. In TOML a key written after a `[table]` header belongs
/// to that table, so one of these turning up as a tool or a misheard phrase
/// means the file has its lists below its tables.
const LIST_KEYS: &[&str] = &[
    "apps",
    "app_prefixes",
    "sites",
    "titles",
    "inside",
    "include",
    "vocabulary",
    "speech",
    "hints",
    "flags",
    "quote_after",
    "extensions",
    "dotfiles",
    "tlds",
    "channels",
    "mentions",
    "functions",
    "rules",
    "name",
    "id",
    "style",
];

/// Read one family file. `fallback_id` names it when it has no `id`.
fn parse(text: &str, fallback_id: &str) -> Result<Family, String> {
    let mut family: Family = toml::from_str(text).map_err(|e| e.to_string().trim().to_string())?;
    if family.id.is_empty() {
        family.id = fallback_id.to_lowercase();
    }
    let misplaced = family.tools.keys().chain(family.heard.keys()).chain(family.units.keys()).find(|k| LIST_KEYS.contains(&k.as_str()));
    if let Some(key) = misplaced {
        return Err(format!("`{key}` is written after a [table] and was read as part of it; move it above the first [table]"));
    }
    if let Some(symbol) = family.symbol.iter().find(|s| !rules::SYMBOL_RULES.contains(&s.rule.as_str())) {
        return Err(format!("unknown symbol rule `{}`; the rules are {}", symbol.rule, rules::SYMBOL_RULES.join(", ")));
    }
    if let Some(rule) = family.rules.iter().find(|r| !rules::PLAIN_RULES.contains(&r.as_str())) {
        return Err(format!("unknown rule `{rule}`; the rules are {}", rules::PLAIN_RULES.join(", ")));
    }
    Ok(family)
}

static BUILTIN_FAMILIES: LazyLock<Vec<Family>> =
    LazyLock::new(|| BUILTIN.iter().map(|(id, text)| parse(text, id).unwrap_or_else(|e| panic!("families/{id}.toml: {e}"))).collect());

impl Default for AppKnowledge {
    fn default() -> Self {
        Self::builtin()
    }
}

impl AppKnowledge {
    pub fn builtin() -> Self {
        Self::from_families(BUILTIN_FAMILIES.clone(), Vec::new())
    }

    /// The built-in families plus every `.toml` file in `dir`. A file that
    /// doesn't parse is skipped and reported in `errors`.
    pub fn with_user_dir(dir: &Path) -> Self {
        let mut user = Vec::new();
        let mut errors = Vec::new();
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect())
            .unwrap_or_default();
        paths.sort();
        for path in paths {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| parse(&text, &stem)) {
                Ok(family) => user.push(family),
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }
        let custom_files = user.len();
        AppKnowledge { custom_files, ..Self::from_families(Self::merge(user, BUILTIN_FAMILIES.clone()), errors) }
    }

    /// User families in front; one that shares an id with a built-in family
    /// is folded into it, user entries first.
    fn merge(user: Vec<Family>, builtin: Vec<Family>) -> Vec<Family> {
        let mut out: Vec<Family> = Vec::new();
        for family in user.into_iter().chain(builtin) {
            match out.iter_mut().find(|f| f.id == family.id) {
                Some(existing) => existing.absorb(family),
                None => out.push(family),
            }
        }
        out
    }

    fn from_families(families: Vec<Family>, errors: Vec<String>) -> Self {
        let indexes = families.iter().filter(|f| !f.vocabulary.is_empty()).map(|f| (f.id.clone(), OnceLock::new())).collect();
        AppKnowledge { families: Arc::new(families), indexes: Arc::new(indexes), enabled: true, errors, custom_files: 0 }
    }

    pub fn families(&self) -> &[Family] {
        &self.families
    }

    /// The sound-alike index for a family's vocabulary.
    fn index(&self, id: &str) -> Option<std::sync::MutexGuard<'_, VocabIndex>> {
        let built = self.indexes.get(id)?.get_or_init(|| {
            // The last family with this id, as when they were all built in order.
            let family = self.families.iter().rev().find(|f| f.id == id && !f.vocabulary.is_empty())?;
            let mut index = VocabIndex::in_memory().ok()?;
            index.add_terms(Source::Project, &family.vocabulary).ok()?;
            Some(Mutex::new(index))
        });
        built.as_ref().map(|index| index.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn family(&self, id: &str) -> Option<&Family> {
        self.families.iter().find(|f| f.id == id)
    }

    /// The families for this context, most specific first: the page or the
    /// tool inside the app, then the app itself.
    fn matching(&self, ctx: &DictationContext) -> Vec<&Family> {
        matching_in(&self.families, ctx)
    }

    /// The style these apps are written in, when a family sets one.
    pub fn style(&self, ctx: &DictationContext) -> Option<Style> {
        self.matching(ctx).iter().find_map(|f| f.style)
    }

    pub fn resolve(&self, ctx: &DictationContext) -> Profile {
        if !self.enabled {
            return Profile::default();
        }
        // Each family, then what it includes, then what's common to all.
        let mut order: Vec<&Family> = Vec::new();
        let mut queue: Vec<&Family> = self.matching(ctx);
        let direct: Vec<&str> = queue.iter().map(|f| f.id.as_str()).collect();
        queue.reverse();
        while let Some(family) = queue.pop() {
            if order.iter().any(|f| f.id == family.id) {
                continue;
            }
            order.push(family);
            queue.extend(family.include.iter().rev().filter_map(|id| self.family(id)));
        }
        if let Some(common) = self.family(COMMON) {
            if !order.iter().any(|f| f.id == COMMON) {
                order.push(common);
            }
        }

        let mut p =
            Profile { name: order.first().filter(|f| f.id != COMMON).map(|f| f.name.clone()).unwrap_or_default(), ..Default::default() };
        let mut seen_symbols: HashSet<(String, String)> = HashSet::new();
        for f in order {
            p.ids.push(f.id.clone());
            extend_unique(&mut p.vocabulary, &f.vocabulary);
            extend_unique(&mut p.speech, &f.speech);
            extend_unique(&mut p.hints, &f.hints);
            for (heard, corrected) in &f.heard {
                let heard = heard_key(heard);
                if !heard.is_empty() && !p.heard.iter().any(|c| c.heard == heard) {
                    p.heard.push(LearnedCorrection { heard, corrected: corrected.clone() });
                }
            }
            for command in &f.slash.commands {
                let name = command.trim_start_matches('/');
                let words: Vec<String> =
                    name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
                if !words.is_empty() && !p.slash.iter().any(|c| c.words == words) {
                    p.slash.push(SlashCommand { words, write: format!("/{name}"), position: f.slash.position });
                }
            }
            // Included families lend their commands, not their leniency.
            if f.slash.any && p.slash_any.is_none() && direct.contains(&f.id.as_str()) {
                p.slash_any = Some(f.slash.position);
            }
            for (tool, subcommands) in &f.tools {
                p.tools.entry(tool.to_lowercase()).or_default().extend(subcommands.iter().map(|s| s.to_lowercase()));
            }
            for flag in &f.flags {
                let words: Vec<String> = flag.trim_start_matches('-').split('-').map(str::to_lowercase).collect();
                if !p.flags.iter().any(|(w, _)| *w == words) {
                    p.flags.push((words, flag.clone()));
                }
            }
            for name in &f.dotfiles {
                let words: Vec<String> = name.trim_start_matches('.').split('.').map(str::to_lowercase).collect();
                if !p.dotfiles.iter().any(|(w, _)| *w == words) {
                    p.dotfiles.push((words, format!(".{}", name.trim_start_matches('.'))));
                }
            }
            p.quote_after.extend(f.quote_after.iter().cloned());
            p.extensions.extend(f.extensions.iter().map(|s| s.to_lowercase()));
            p.tlds.extend(f.tlds.iter().map(|s| s.to_lowercase()));
            p.channels.extend(f.channels.iter().map(|s| s.to_lowercase()));
            p.mentions.extend(f.mentions.iter().map(|s| s.to_lowercase()));
            p.functions.extend(f.functions.iter().map(|s| s.to_uppercase()));
            for (spoken, written) in &f.units {
                p.units.entry(spoken.to_lowercase()).or_insert_with(|| written.clone());
            }
            p.rules.extend(f.rules.iter().cloned());
            for symbol in &f.symbol {
                // The first family to define a spoken form for a rule keeps
                // it; an empty `write` there switches it off.
                let fresh: Vec<String> =
                    symbol.say.iter().filter(|say| seen_symbols.insert((symbol.rule.clone(), say.to_lowercase()))).cloned().collect();
                if !fresh.is_empty() && !symbol.write.is_empty() {
                    p.symbols.push(Symbol { say: fresh, ..symbol.clone() });
                }
            }
        }
        p.flags.sort_by_key(|(words, _)| std::cmp::Reverse(words.len()));
        p.dotfiles.sort_by_key(|(words, _)| std::cmp::Reverse(words.len()));
        p.slash.sort_by_key(|c| std::cmp::Reverse(c.words.len()));
        p
    }

    /// Spans of `text` that sound like a term from the profile's families.
    pub fn suggest(&self, profile: &Profile, text: &str) -> Vec<Suggestion> {
        let mut out: Vec<Suggestion> = Vec::new();
        for id in &profile.ids {
            let Some(found) = self.index(id).and_then(|index| index.suggest(text).ok()) else { continue };
            for s in found {
                // Only the same letters with different spacing or capitals
                // ("git hub", "type script"). Sound-alikes are listed by
                // hand in `heard`: a family's terms are too many, and too
                // close to ordinary words, to trust a phonetic guess.
                if normalize(&s.heard) != normalize(&s.term) {
                    continue;
                }
                // A product named after a word ("Linear", "Warp") mustn't
                // capitalize the word every time it's said.
                if s.heard.to_lowercase() == s.term.to_lowercase() && is_ordinary_phrase(&s.heard) {
                    continue;
                }
                if out.iter().all(|o| s.end <= o.start || s.start >= o.end) {
                    out.push(s);
                }
            }
        }
        out.sort_by_key(|s| s.start);
        out
    }
}

impl Family {
    /// Fold a later family with the same id into this one. What's here
    /// already comes first and wins.
    fn absorb(&mut self, other: Family) {
        if self.name.is_empty() {
            self.name = other.name;
        }
        self.style = self.style.or(other.style);
        for (mine, theirs) in [
            (&mut self.apps, other.apps),
            (&mut self.app_prefixes, other.app_prefixes),
            (&mut self.sites, other.sites),
            (&mut self.titles, other.titles),
            (&mut self.inside, other.inside),
            (&mut self.include, other.include),
            (&mut self.vocabulary, other.vocabulary),
            (&mut self.speech, other.speech),
            (&mut self.hints, other.hints),
            (&mut self.flags, other.flags),
            (&mut self.quote_after, other.quote_after),
            (&mut self.extensions, other.extensions),
            (&mut self.dotfiles, other.dotfiles),
            (&mut self.tlds, other.tlds),
            (&mut self.channels, other.channels),
            (&mut self.mentions, other.mentions),
            (&mut self.functions, other.functions),
            (&mut self.rules, other.rules),
            (&mut self.slash.commands, other.slash.commands),
        ] {
            extend_unique(mine, &theirs);
        }
        self.slash.any |= other.slash.any;
        if self.slash.commands.is_empty() || self.slash.position == Position::default() {
            self.slash.position = other.slash.position;
        }
        for (k, v) in other.heard {
            self.heard.entry(k).or_insert(v);
        }
        for (k, v) in other.units {
            self.units.entry(k).or_insert(v);
        }
        for (tool, subcommands) in other.tools {
            extend_unique(self.tools.entry(tool).or_default(), &subcommands);
        }
        self.symbol.extend(other.symbol);
    }
}

fn extend_unique(into: &mut Vec<String>, from: &[String]) {
    for item in from {
        if !into.contains(item) {
            into.push(item.clone());
        }
    }
}

/// [`AppKnowledge::matching`] over any list of families.
fn matching_in<'a>(families: &'a [Family], ctx: &DictationContext) -> Vec<&'a Family> {
    let base = app_family(families, &ctx.app_id);
    let mut found: Vec<&Family> = Vec::new();
    if let Some(url) = ctx.url.as_deref() {
        found.extend(site_family(families, url));
    }
    if found.is_empty() && !ctx.window_title.is_empty() {
        if let Some(base) = base {
            found.extend(title_family(families, base, &ctx.window_title).map(|(f, _)| f));
        }
    }
    if let Some(base) = base {
        if !found.iter().any(|f| f.id == base.id) {
            found.push(base);
        }
    }
    found
}

/// The family that lists this app, by bundle id or prefix.
fn app_family<'a>(families: &'a [Family], app_id: &str) -> Option<&'a Family> {
    let app = app_id.to_lowercase();
    if app.is_empty() {
        return None;
    }
    families
        .iter()
        .find(|f| f.apps.iter().any(|a| a.to_lowercase() == app) || f.app_prefixes.iter().any(|p| app.starts_with(&p.to_lowercase())))
}

/// The first family with a site in this address.
fn site_family<'a>(families: &'a [Family], url: &str) -> Option<&'a Family> {
    families.iter().find(|f| f.sites.iter().any(|s| url.contains(s.as_str())))
}

/// The first family, other than the app's own, whose window-title words are
/// in `title` and count inside the app's family, with the words matched.
fn title_family<'a>(families: &'a [Family], base: &Family, title: &str) -> Option<(&'a Family, &'a str)> {
    let inside = |f: &Family| if f.inside.is_empty() { base.id == BROWSERS } else { f.inside.contains(&base.id) };
    families
        .iter()
        .filter(|f| f.id != base.id && inside(f))
        .find_map(|f| f.titles.iter().find(|t| title.contains(t.as_str())).map(|t| (f, t.as_str())))
}

/// What of the page goes to FnSpeak Cloud with a dictation, so the server
/// can pick the app's family the way the Mac does. Window titles and
/// addresses can hold private text (a document's name, a coding agent's
/// task, a search), so only what one of the built-in family rules needs is
/// sent, and only when it picks a family: of the address, only the site
/// rule it met, written out as an address (`https://github.com`,
/// `https://docs.google.com/document`, `https://site.atlassian.net` for a
/// company's own Jira), so no part of the user's own host or path goes;
/// and of the title
/// only the words a family rule matched (`Claude Code`, ` - Google Docs`),
/// and only when the address picked nothing, as the server only looks at
/// the title then. The user's own family files never reach the server, so
/// only the built-in ones count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloudPage {
    pub url: Option<String>,
    pub window_title: Option<String>,
}

pub fn page_for_cloud(ctx: &DictationContext) -> CloudPage {
    let families = BUILTIN_FAMILIES.as_slice();
    if let Some(url) = ctx.url.as_deref().and_then(|u| site_address(families, u)) {
        return CloudPage { url: Some(url), window_title: None };
    }
    let window_title = app_family(families, &ctx.app_id)
        .filter(|_| !ctx.window_title.is_empty())
        .and_then(|base| title_family(families, base, &ctx.window_title))
        .map(|(_, words)| words.to_string());
    CloudPage { url: None, window_title }
}

/// The site rule a web address belongs to, written out as an address of its
/// own: `https://docs.google.com/document` for any Google Doc,
/// `https://site.atlassian.net/wiki` for any company's Confluence. Nothing
/// of the user's address is in it but which rule it met. A rule counts only
/// when the address's host is the rule's host or ends in `.` and it (a rule
/// starting with a dot is a suffix), and the path starts with the rule's
/// folders, so `github.company.example` or `intranet.example/notion.so`
/// meet no rule. `None` when no rule is met, the address isn't a web
/// address, or the written-out address wouldn't pick the same family where
/// a rule is matched as text, as the server does.
fn site_address(families: &[Family], url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split(':').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.starts_with('[') {
        return None;
    }
    let folders: Vec<&str> = path.split('/').filter(|f| !f.is_empty()).collect();
    let (family, rule_host, rule_path) = families.iter().find_map(|f| {
        f.sites.iter().find_map(|site| {
            let rule = site.trim_start_matches("//");
            let (rule_host, rule_path) = rule.split_once('/').unwrap_or((rule, ""));
            let host_ok = if rule_host.starts_with('.') {
                host.ends_with(rule_host)
            } else {
                host == rule_host || host.strip_suffix(rule_host).is_some_and(|sub| sub.ends_with('.'))
            };
            let wanted: Vec<&str> = rule_path.split('/').filter(|f| !f.is_empty()).collect();
            let path_ok = folders.len() >= wanted.len() && folders.iter().zip(&wanted).all(|(a, b)| a.eq_ignore_ascii_case(b));
            (host_ok && path_ok && !rule_host.is_empty()).then_some((f, rule_host, rule_path))
        })
    })?;
    let placeholder = if rule_host.starts_with('.') { "site" } else { "" };
    let path = if rule_path.is_empty() { String::new() } else { format!("/{rule_path}") };
    let written = format!("https://{placeholder}{rule_host}{path}");
    site_family(families, &written).filter(|f| f.id == family.id).map(|_| written)
}

/// The style the built-in families give an app, for callers without an
/// [`AppKnowledge`] to hand.
pub fn builtin_style(app_id: &str, url: Option<&str>) -> Option<Style> {
    static KNOWLEDGE: LazyLock<Vec<Family>> = LazyLock::new(|| BUILTIN_FAMILIES.clone());
    let app = app_id.to_lowercase();
    if let Some(url) = url {
        if let Some(style) = KNOWLEDGE.iter().filter(|f| f.sites.iter().any(|s| url.contains(s.as_str()))).find_map(|f| f.style) {
            return Some(style);
        }
    }
    KNOWLEDGE
        .iter()
        .find(|f| f.apps.iter().any(|a| a.to_lowercase() == app) || f.app_prefixes.iter().any(|p| app.starts_with(&p.to_lowercase())))
        .and_then(|f| f.style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(app: &str, title: &str, url: Option<&str>) -> DictationContext {
        DictationContext { app_id: app.into(), window_title: title.into(), url: url.map(String::from), ..Default::default() }
    }

    #[test]
    fn every_built_in_family_parses_and_is_named() {
        let k = AppKnowledge::builtin();
        assert_eq!(k.families().len(), BUILTIN.len());
        for f in k.families() {
            assert!(!f.name.is_empty(), "{} has no name", f.id);
            for id in f.include.iter().chain(&f.inside) {
                assert!(k.family(id).is_some(), "{} refers to unknown family {id}", f.id);
            }
            for command in &f.slash.commands {
                assert!(command.starts_with('/') && command.len() > 1, "{}: {command}", f.id);
            }
            for symbol in &f.symbol {
                assert!(rules::SYMBOL_RULES.contains(&symbol.rule.as_str()), "{}: unknown symbol rule {}", f.id, symbol.rule);
            }
            for rule in &f.rules {
                assert!(rules::PLAIN_RULES.contains(&rule.as_str()), "{}: unknown rule {rule}", f.id);
            }
        }
    }

    #[test]
    fn no_app_is_in_two_families() {
        let k = AppKnowledge::builtin();
        let mut seen: HashMap<String, &str> = HashMap::new();
        for f in k.families() {
            for app in &f.apps {
                if let Some(other) = seen.insert(app.to_lowercase(), &f.id) {
                    panic!("{app} is in both {other} and {}", f.id);
                }
            }
        }
    }

    #[test]
    fn resolves_by_app_page_and_title() {
        let k = AppKnowledge::builtin();
        assert_eq!(k.resolve(&ctx("com.tinyspeck.slackmacgap", "", None)).ids, ["chat", "common"]);
        assert_eq!(k.resolve(&ctx("com.jetbrains.intellij", "", None)).ids[0], "editors");
        // A page in a browser: the page's family, then the browser's.
        let docs = k.resolve(&ctx("com.google.Chrome", "Plan - Google Docs - Google Chrome", None));
        assert_eq!(&docs.ids[..2], ["docs", "browsers"]);
        let x = k.resolve(&ctx("com.apple.Safari", "", Some("https://x.com/home")));
        assert_eq!(&x.ids[..2], ["social", "browsers"]);
        // A coding agent in a terminal.
        let agent = k.resolve(&ctx("com.mitchellh.ghostty", "✳ Claude Code", None));
        assert_eq!(&agent.ids[..2], ["agents", "terminal"]);
        // A page title means nothing outside a browser.
        assert_eq!(k.resolve(&ctx("com.apple.mail", "Re: the plan - Google Docs", None)).ids[0], "mail");
        assert_eq!(k.resolve(&ctx("com.example.unknown", "", None)).ids, ["common"]);
    }

    fn page(app: &str, title: &str, url: Option<&str>) -> CloudPage {
        page_for_cloud(&ctx(app, title, url))
    }

    fn sent(url: Option<&str>, title: Option<&str>) -> CloudPage {
        CloudPage { url: url.map(String::from), window_title: title.map(String::from) }
    }

    #[test]
    fn cloud_gets_only_the_part_of_the_page_a_family_needs() {
        // A site known by its host: the address up to the host.
        assert_eq!(
            page(
                "com.google.Chrome",
                "Fix it · Issue #12 · me/secret-repo · GitHub",
                Some("https://github.com/me/secret-repo/issues/12?q=x#c")
            ),
            sent(Some("https://github.com"), None)
        );
        assert_eq!(page("com.apple.Safari", "", Some("https://x.com/someone/status/1")), sent(Some("https://x.com"), None));
        assert_eq!(page("com.apple.Safari", "", Some("HTTPS://WWW.Figma.com:443/design/abc")), sent(Some("https://figma.com"), None));
        // A company's own subdomain stays home.
        assert_eq!(
            page("com.google.Chrome", "", Some("https://acme.atlassian.net/wiki/spaces/X")),
            sent(Some("https://site.atlassian.net/wiki"), None)
        );
        assert_eq!(
            page("com.google.Chrome", "", Some("https://acme.atlassian.net/browse/ENG-1")),
            sent(Some("https://site.atlassian.net"), None)
        );
        // A site known by its first folder keeps that folder and no more.
        assert_eq!(
            page("com.google.Chrome", "", Some("https://docs.google.com/document/d/abc123/edit")),
            sent(Some("https://docs.google.com/document"), None)
        );
        assert_eq!(page("com.google.Chrome", "", Some("https://claude.ai/code/session_9")), sent(Some("https://claude.ai/code"), None));
        assert_eq!(page("com.google.Chrome", "", Some("https://claude.ai/chat/42")), sent(Some("https://claude.ai"), None));
        // Sign-in details in the address never go.
        assert_eq!(page("com.google.Chrome", "", Some("https://me:pw@github.com/x")), sent(Some("https://github.com"), None));
        // A page no family knows: nothing of it is sent.
        assert_eq!(page("com.google.Chrome", "My bank - Statement", Some("https://bank.example/acct/1")), sent(None, None));
        assert_eq!(page("com.google.Chrome", "", Some("file:///Users/me/notes.html")), sent(None, None));
        assert_eq!(page("com.google.Chrome", "", Some("not a url")), sent(None, None));
        // A rule's text inside some other host or path is not that site.
        for url in [
            "https://github.company.example/team/secret",
            "https://notion.something.internal/page",
            "https://drive.apple.example/x",
            "https://mail.google.com.evil/x",
            "https://notx.com/home",
            "https://intranet.example/notion.so/secret",
            "https://foo.example/x@github.com/y",
            "https://[::1]:8080/github.com",
            "https://user:pa/ss@github.com/x",
            "https://www.google.com/search?q=github.com",
        ] {
            assert_eq!(page("com.google.Chrome", "", Some(url)), sent(None, None), "{url}");
        }
    }

    #[test]
    fn cloud_gets_only_the_words_of_a_title_a_family_matches() {
        // A coding agent in a terminal: the rule's words, not the task.
        assert_eq!(page("com.mitchellh.ghostty", "✳ Fix the login bug for Acme", None), sent(None, Some("✳")));
        assert_eq!(page("com.apple.Terminal", "Claude Code — ~/secret", None), sent(None, Some("Claude Code")));
        // A browser page known by its title when there is no address.
        assert_eq!(page("com.google.Chrome", "Q3 layoffs plan - Google Docs - Google Chrome", None), sent(None, Some(" - Google Docs")));
        // A title that picks no family, or that means nothing in this app.
        assert_eq!(page("com.apple.Terminal", "ryan@mac: ~/taxes", None), sent(None, None));
        assert_eq!(page("com.apple.mail", "Re: the plan - Google Docs", None), sent(None, None));
        // With an address that picks a family the title isn't needed.
        assert_eq!(
            page("com.google.Chrome", "Inbox (3) - me@x.com - Gmail", Some("https://mail.google.com/mail/u/0")),
            sent(Some("https://mail.google.com"), None)
        );
    }

    #[test]
    fn what_cloud_is_sent_picks_the_same_families() {
        let k = AppKnowledge::builtin();
        for (app, title, url) in [
            ("com.google.Chrome", "", Some("https://acme.atlassian.net/wiki/spaces/X/pages/1")),
            ("com.google.Chrome", "", Some("https://acme.atlassian.net/browse/ENG-1")),
            ("com.google.Chrome", "", Some("https://mail.google.com/chat/u/0/#chat/space/1")),
            ("com.google.Chrome", "", Some("https://docs.google.com/spreadsheets/d/1/edit")),
            ("com.google.Chrome", "", Some("https://chatgpt.com/codex/tasks/1")),
            ("com.google.Chrome", "Standup - Slack", None),
            ("com.microsoft.VSCode", "main.rs — Codex", None),
            ("com.apple.Safari", "", Some("https://www.figma.com/design/abc/Thing")),
        ] {
            let full = ctx(app, title, url);
            let page = page_for_cloud(&full);
            let reduced = DictationContext {
                app_id: app.into(),
                window_title: page.window_title.clone().unwrap_or_default(),
                url: page.url.clone(),
                ..Default::default()
            };
            assert_eq!(k.resolve(&reduced).ids, k.resolve(&full).ids, "{app} {title} {url:?} sent as {page:?}");
            assert!(page.url.is_some() || page.window_title.is_some(), "{app} {title} {url:?}");
        }
    }

    #[test]
    fn switched_off_means_an_empty_profile() {
        let mut k = AppKnowledge::builtin();
        k.enabled = false;
        let p = k.resolve(&ctx("com.apple.Terminal", "", None));
        assert!(p.ids.is_empty() && p.symbols.is_empty() && p.slash.is_empty());
    }

    #[test]
    fn user_files_add_to_and_override_the_built_ins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("agents.toml"),
            "id = \"agents\"\nvocabulary = [\"Corvane\"]\n[slash]\ncommands = [\"/ship-it\"]\n[[symbol]]\nsay = [\"dash dash\"]\nwrite = \"\"\nrule = \"long_flag\"\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("mine.toml"), "name = \"Mine\"\napps = [\"com.apple.Terminal\"]\nvocabulary = [\"zellij\"]\n")
            .unwrap();
        std::fs::write(dir.path().join("broken.toml"), "apps = \"not a list\"\n").unwrap();
        let k = AppKnowledge::with_user_dir(dir.path());
        assert_eq!(k.errors.len(), 1);
        assert!(k.errors[0].starts_with("broken.toml"));

        let agent = k.resolve(&ctx("com.anthropic.claudefordesktop", "", None));
        assert_eq!(agent.vocabulary[0], "Corvane");
        assert!(agent.slash.iter().any(|c| c.write == "/ship-it" && c.words == ["ship", "it"]));
        assert!(agent.slash.iter().any(|c| c.write == "/clear"), "built-in commands are still there");
        assert!(agent.spoken("long_flag").iter().all(|(words, _)| words.join(" ") != "dash dash"));

        // A user family that claims an app takes it from the built-in one.
        let mine = k.resolve(&ctx("com.apple.Terminal", "", None));
        assert_eq!(mine.ids, ["mine", "common"]);
    }

    #[test]
    fn a_familys_index_is_only_built_when_a_dictation_needs_it() {
        let k = AppKnowledge::builtin();
        let built = |k: &AppKnowledge| k.indexes.values().filter(|i| i.get().is_some()).count();
        assert!(k.indexes.len() > 1);
        assert_eq!(built(&k), 0);
        let p = k.resolve(&ctx("com.apple.Terminal", "", None));
        assert!(!k.suggest(&p, "push it to git hub").is_empty());
        assert!((1..=p.ids.len()).contains(&built(&k)));
    }

    #[test]
    fn family_vocabulary_is_matched_by_sound() {
        let k = AppKnowledge::builtin();
        let p = k.resolve(&ctx("com.apple.Terminal", "", None));
        let s = k.suggest(&p, "push it to git hub");
        assert_eq!(s.first().map(|s| (s.heard.as_str(), s.term.as_str())), Some(("git hub", "GitHub")));
    }
}
