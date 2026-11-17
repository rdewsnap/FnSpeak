// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What's kept and where: old transcripts removed after the retention
//! setting, as MeetingController.purgeOld does, and finished meetings saved
//! as Markdown with front matter, as NoteExporter does on the Mac.

use crate::notes::export::{quoted, safe_title};
use std::path::{Path, PathBuf};

/// Meetings to delete: started more than `days` ago and not being
/// recorded. `days` of 0 keeps everything. Each is (id, started_at, recording).
pub fn expired(meetings: &[(i64, i64, bool)], now: i64, days: u32) -> Vec<i64> {
    if days == 0 {
        return vec![];
    }
    let cutoff = now - days as i64 * 86_400;
    meetings.iter().filter(|(_, started, recording)| *started < cutoff && !recording).map(|(id, _, _)| *id).collect()
}

/// What a meeting's file is made from.
pub struct Export<'a> {
    pub id: i64,
    pub title: &'a str,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub participants: &'a [String],
    /// The core's Markdown: summary, action items, transcript.
    pub markdown: &'a str,
}

/// `<date> <title>-meeting-<id>.md`; like notes, the id lets a renamed
/// meeting replace its old file. `day` is the local date, 2026-11-17.
pub fn file_name(day: &str, title: &str, id: i64) -> String {
    format!("{day} {}-meeting-{id}.md", safe_title(title))
}

/// Front matter (title, date, participants, tags), then the Markdown.
/// `stamp` writes a time the way the front matter wants it.
pub fn document(meeting: &Export, stamp: impl Fn(i64) -> String) -> String {
    let mut lines = vec!["---".to_string()];
    lines.push(format!("title: {}", quoted(if meeting.title.is_empty() { "Meeting" } else { meeting.title })));
    lines.push(format!("date: {}", stamp(meeting.started_at)));
    if let Some(end) = meeting.ended_at {
        lines.push(format!("ended: {}", stamp(end)));
    }
    if meeting.participants.is_empty() {
        lines.push("participants: []".into());
    } else {
        lines.push("participants:".into());
        lines.extend(meeting.participants.iter().map(|p| format!("  - {}", quoted(p))));
    }
    lines.push("tags:".into());
    lines.push("  - \"meeting\"".into());
    lines.push(format!("fnspeak_meeting_id: {}", meeting.id));
    lines.push("---".into());
    lines.push(String::new());
    lines.join("\n") + "\n" + meeting.markdown.trim() + "\n"
}

/// Write the meeting's file into `folder`, removing the one it had under an
/// older title. Returns where it went.
pub fn write(meeting: &Export, day: &str, folder: &Path, stamp: impl Fn(i64) -> String) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = file_name(day, meeting.title, meeting.id);
    let path = folder.join(&name);
    let tmp = folder.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, document(meeting, stamp))?;
    std::fs::rename(&tmp, &path)?;
    let suffix = format!("-meeting-{}.md", meeting.id);
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let other = entry.file_name().to_string_lossy().into_owned();
            if other.ends_with(&suffix) && other != name {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::export::iso8601;

    #[test]
    fn deletes_only_old_finished_meetings() {
        let now = 100 * 86_400;
        let meetings = [(1, now - 31 * 86_400, false), (2, now - 29 * 86_400, false), (3, now - 400 * 86_400, true)];
        assert_eq!(expired(&meetings, now, 30), vec![1]);
        assert_eq!(expired(&meetings, now, 0), Vec::<i64>::new());
        assert_eq!(expired(&meetings, now, 7), vec![1, 2]);
    }

    #[test]
    fn writes_front_matter_like_the_mac() {
        let people = vec!["Ana".to_string(), "Sam \"S\"".to_string()];
        let meeting = Export {
            id: 7,
            title: "Sync: Q3",
            started_at: 1_700_000_000,
            ended_at: Some(1_700_003_600),
            participants: &people,
            markdown: "\n# Sync: Q3\n\n## Summary\n- ok\n",
        };
        assert_eq!(
            document(&meeting, |s| iso8601(s, 0)),
            "---\ntitle: \"Sync: Q3\"\ndate: 2023-11-14T22:13:20Z\nended: 2023-11-14T23:13:20Z\nparticipants:\n  - \"Ana\"\n  - \"Sam \\\"S\\\"\"\ntags:\n  - \"meeting\"\nfnspeak_meeting_id: 7\n---\n\n# Sync: Q3\n\n## Summary\n- ok\n"
        );
        assert_eq!(file_name("2023-11-14", "Sync: Q3", 7), "2023-11-14 Sync Q3-meeting-7.md");
        let none: Vec<String> = vec![];
        let bare = Export { title: "", ended_at: None, participants: &none, ..meeting };
        let doc = document(&bare, |s| iso8601(s, 0));
        assert!(doc.contains("title: \"Meeting\"\n") && doc.contains("participants: []\n") && !doc.contains("ended:"));
    }

    #[test]
    fn replaces_the_file_of_a_renamed_meeting() {
        let dir = std::env::temp_dir().join(format!("fnspeak-meeting-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let none: Vec<String> = vec![];
        let first = Export { id: 3, title: "Old", started_at: 0, ended_at: None, participants: &none, markdown: "x" };
        write(&first, "1970-01-01", &dir, |s| iso8601(s, 0)).unwrap();
        let renamed = Export { title: "New", ..first };
        write(&renamed, "1970-01-01", &dir, |s| iso8601(s, 0)).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["1970-01-01 New-meeting-3.md".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
