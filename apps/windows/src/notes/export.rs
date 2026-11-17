// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Mirrors notes into a folder as Markdown files with YAML front matter, so
//! Obsidian and other Markdown tools can read them, as NoteExporter.swift
//! does. Files are named `<title>-<id>.md`: the id keeps the name unique and
//! lets a renamed note replace its old file.

use std::path::{Path, PathBuf};

/// What a note's file is made from.
pub struct Export<'a> {
    pub id: i64,
    pub title: &'a str,
    pub body: &'a str,
    pub created_at: i64,
    pub updated_at: i64,
    pub tags: &'a [String],
    /// `quick`, `dictation` or `meeting`.
    pub source: &'a str,
    pub pinned: bool,
}

pub fn file_name(title: &str, id: i64) -> String {
    format!("{}-{id}.md", safe_title(title))
}

/// The file's contents: front matter, then the body. `stamp` writes a time
/// (Unix seconds) the way the front matter wants it, in local time.
pub fn document(note: &Export, stamp: impl Fn(i64) -> String) -> String {
    let mut lines = vec!["---".to_string()];
    lines.push(format!("title: {}", quoted(if note.title.is_empty() { "Untitled" } else { note.title })));
    lines.push(format!("created: {}", stamp(note.created_at)));
    lines.push(format!("updated: {}", stamp(note.updated_at)));
    if note.tags.is_empty() {
        lines.push("tags: []".into());
    } else {
        lines.push("tags:".into());
        lines.extend(note.tags.iter().map(|t| format!("  - {}", quoted(t))));
    }
    lines.push(format!("source: {}", note.source));
    if note.pinned {
        lines.push("pinned: true".into());
    }
    lines.push(format!("fnspeak_id: {}", note.id));
    lines.push("---".into());
    lines.push(String::new());
    lines.join("\n") + "\n" + note.body.trim() + "\n"
}

/// Write the note's file into `folder`, and remove the file it had under an
/// older title. Returns where it went.
pub fn write(note: &Export, folder: &Path, stamp: impl Fn(i64) -> String) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = file_name(note.title, note.id);
    let path = folder.join(&name);
    let tmp = folder.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, document(note, stamp))?;
    std::fs::rename(&tmp, &path)?;
    for old in files_for(note.id, folder) {
        if old.file_name().is_some_and(|n| n != name.as_str()) {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(path)
}

/// Delete a note's file, after the note was deleted.
pub fn remove(id: i64, folder: &Path) {
    for file in files_for(id, folder) {
        let _ = std::fs::remove_file(file);
    }
}

fn files_for(id: i64, folder: &Path) -> Vec<PathBuf> {
    let suffix = format!("-{id}.md");
    std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)))
                .collect()
        })
        .unwrap_or_default()
}

/// A title that's safe as a file name everywhere Obsidian syncs to.
pub fn safe_title(title: &str) -> String {
    let cleaned: String = title.chars().map(|c| if "/\\:*?\"<>|#^[]".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let mut name = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    name = name.trim_start_matches('.').to_string();
    if name.chars().count() > 80 {
        name = name.chars().take(80).collect::<String>().trim().to_string();
    }
    if name.is_empty() {
        "Untitled".into()
    } else {
        name
    }
}

/// A YAML string in double quotes, on one line.
pub fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " "))
}

/// `2026-11-17T09:30:00-05:00`, or `…Z` at UTC: ISO 8601 as the Mac's
/// ISO8601DateFormatter writes it, for a time `offset` seconds from UTC.
pub fn iso8601(seconds: i64, offset: i32) -> String {
    let local = seconds + offset as i64;
    let (days, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    let time = format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60);
    if offset == 0 {
        return time + "Z";
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let off = offset.unsigned_abs();
    format!("{time}{sign}{:02}:{:02}", off / 3600, off % 3600 / 60)
}

/// Days since 1970-01-01 to a calendar date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample<'a>(tags: &'a [String]) -> Export<'a> {
        Export {
            id: 42,
            title: "Plan: \"Q3\" / next",
            body: "\n- [ ] ship it\n",
            created_at: 1_700_000_000,
            updated_at: 1_700_000_600,
            tags,
            source: "quick",
            pinned: true,
        }
    }

    #[test]
    fn writes_front_matter_like_the_mac() {
        let tags = vec!["work".to_string(), "q3".to_string()];
        let doc = document(&sample(&tags), |s| iso8601(s, 0));
        assert_eq!(
            doc,
            "---\ntitle: \"Plan: \\\"Q3\\\" / next\"\ncreated: 2023-11-14T22:13:20Z\nupdated: 2023-11-14T22:23:20Z\ntags:\n  - \"work\"\n  - \"q3\"\nsource: quick\npinned: true\nfnspeak_id: 42\n---\n\n- [ ] ship it\n"
        );
        let none: Vec<String> = vec![];
        let plain = Export { title: "", pinned: false, ..sample(&none) };
        let doc = document(&plain, |s| iso8601(s, 0));
        assert!(doc.contains("title: \"Untitled\"\n") && doc.contains("tags: []\n") && !doc.contains("pinned"));
    }

    #[test]
    fn names_files_safely() {
        assert_eq!(file_name("Plan: \"Q3\" / next", 42), "Plan Q3 next-42.md");
        assert_eq!(file_name("...hidden", 1), "hidden-1.md");
        assert_eq!(file_name(" #[]^ ", 2), "Untitled-2.md");
        assert_eq!(file_name(&"x".repeat(100), 3), format!("{}-3.md", "x".repeat(80)));
    }

    #[test]
    fn writes_times_in_iso_8601() {
        assert_eq!(iso8601(0, 0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(1_700_000_000, -5 * 3600), "2023-11-14T17:13:20-05:00");
        assert_eq!(iso8601(1_700_000_000, 5 * 3600 + 1800), "2023-11-15T03:43:20+05:30");
        assert_eq!(iso8601(951_782_400, 0), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn replaces_the_old_file_when_a_note_is_renamed() {
        let dir = std::env::temp_dir().join(format!("fnspeak-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tags: Vec<String> = vec![];
        let first = Export { title: "Old name", ..sample(&tags) };
        write(&first, &dir, |s| iso8601(s, 0)).unwrap();
        let renamed = Export { title: "New name", ..sample(&tags) };
        let path = write(&renamed, &dir, |s| iso8601(s, 0)).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["New name-42.md".to_string()]);
        assert!(std::fs::read_to_string(&path).unwrap().contains("title: \"New name\""));
        remove(42, &dir);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
