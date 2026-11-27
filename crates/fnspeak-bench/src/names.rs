// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! fnspeak-names: score how often meeting voices get the right name, from
//! transcripts where who spoke is already known.
//!
//! Voices are taken from the reference as they are (each reference speaker
//! is one voice, "Speaker 1" in the order they first speak), so this scores
//! the naming alone, not telling voices apart. Pair it with fnspeak-diarize
//! for that.
//!
//! The manifest is tab-separated, one meeting per line:
//!
//!   <id>  <reference>  <participants, comma-separated>  <answers>
//!
//! where the reference is fnspeak-diarize's (`<start s> <end s> <speaker>
//! <words>`), and the answers say who some reference speakers are, as
//! `SPK=Name,SPK=Name` (blank for none). A voice with no answer should be
//! left unnamed. An optional fifth column names a reference speaker to
//! treat as the user ("me").
//!
//! Per meeting and overall: voices named right, named wrong, left unnamed
//! though their name was known, and named though nobody knew who they were.

use anyhow::{bail, Context as _, Result};
use clap::Parser;
use fnspeak_core::speaker_names::{name_speakers, Line};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Score putting names to meeting voices on transcripts with known speakers")]
struct Args {
    /// Tab-separated list of meetings: id, reference, participants, answers.
    manifest: PathBuf,
}

#[derive(Default)]
struct Score {
    right: usize,
    wrong: usize,
    missed: usize,
    invented: usize,
    known: usize,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let manifest = fs::read_to_string(&args.manifest).with_context(|| format!("reading {}", args.manifest.display()))?;
    let mut total = Score::default();
    println!("{:<10} {:>6} {:>6} {:>6} {:>7} {:>8}  names", "meeting", "known", "right", "wrong", "missed", "invented");
    for row in manifest.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 3 {
            bail!("expected id, reference, participants[, answers[, me]]: {row}");
        }
        let participants: Vec<String> = cols[2].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        let answers: HashMap<&str, &str> = cols.get(3).unwrap_or(&"").split(',').filter_map(|a| a.trim().split_once('=')).collect();
        let me = cols.get(4).map(|s| s.trim()).filter(|s| !s.is_empty());

        let reference = fs::read_to_string(cols[1]).with_context(|| format!("reading {}", cols[1]))?;
        let mut voice_of: BTreeMap<String, String> = BTreeMap::new();
        let mut order = 0;
        let mut rows = Vec::new();
        for line in reference.lines() {
            let f: Vec<&str> = line.splitn(4, '\t').collect();
            let [start, end, speaker, words] = f[..] else { continue };
            let label = if Some(speaker) == me {
                "me".to_string()
            } else {
                voice_of
                    .entry(speaker.to_string())
                    .or_insert_with(|| {
                        order += 1;
                        format!("Speaker {order}")
                    })
                    .clone()
            };
            let ms = |s: &str| (s.parse::<f64>().unwrap_or(0.0) * 1000.0) as i64;
            rows.push((label, words.to_string(), ms(start), ms(end)));
        }
        let lines: Vec<Line> = rows.iter().map(|(s, t, a, b)| Line { speaker: s, text: t, started_ms: *a, ended_ms: *b }).collect();
        let names = name_speakers(&lines, &participants, &BTreeMap::new());

        let mut score = Score::default();
        let mut shown = Vec::new();
        for (speaker, label) in &voice_of {
            let got = names.get(label);
            let want = answers.get(speaker.as_str());
            if want.is_some() {
                score.known += 1;
            }
            match (want, got) {
                (Some(w), Some(g)) if w.eq_ignore_ascii_case(g) => score.right += 1,
                (Some(_), Some(_)) => score.wrong += 1,
                (Some(_), None) => score.missed += 1,
                (None, Some(_)) => score.invented += 1,
                (None, None) => {}
            }
            if let Some(g) = got {
                shown.push(format!("{speaker}={g}"));
            }
        }
        println!(
            "{:<10} {:>6} {:>6} {:>6} {:>7} {:>8}  {}",
            cols[0],
            score.known,
            score.right,
            score.wrong,
            score.missed,
            score.invented,
            shown.join(" ")
        );
        total.known += score.known;
        total.right += score.right;
        total.wrong += score.wrong;
        total.missed += score.missed;
        total.invented += score.invented;
    }
    println!("{:<10} {:>6} {:>6} {:>6} {:>7} {:>8}", "all", total.known, total.right, total.wrong, total.missed, total.invented);
    Ok(())
}
