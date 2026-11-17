// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Turns what was typed or dictated into a note, as NoteText.swift does:
//! `#tags` become tags, task lines are tidied into Markdown tasks, and the
//! title is taken from the first line (or left to the cleanup model).

/// A note ready to save: what NoteText.input makes on the Mac.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    /// Empty asks for one to be written.
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
}

pub fn input(text: &str, auto_title: bool) -> Input {
    let body = normalize_tasks(text.trim());
    let title = if auto_title { String::new() } else { first_line_title(&body) };
    Input { tags: tags(&body), title, body }
}

/// Letters, digits and the joiners a tag may continue with.
fn continues_tag(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// `#tag` words, lowercased, in order of first appearance. Headings
/// ("# Title"), `##` runs and anchors in links ("page#part", "&#38;") are
/// left alone.
pub fn tags(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let after_word = i > 0 && (chars[i - 1].is_alphanumeric() || matches!(chars[i - 1], '_' | '#' | '&' | '/'));
        if chars[i] != '#' || after_word || !chars.get(i + 1).is_some_and(|c| c.is_alphabetic()) {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        while end < chars.len() && continues_tag(chars[end]) {
            end += 1;
        }
        let tag: String = chars[start..end].iter().collect::<String>().to_lowercase();
        let tag = tag.trim_matches(['-', '/']).to_string();
        if !tag.is_empty() && !found.contains(&tag) {
            found.push(tag);
        }
        i = end;
    }
    found
}

/// Make every task line a proper `- [ ] ` / `- [x] ` Markdown task:
/// "-[ ]", "* [ ]", "[]" and "[X]" at the start of a line all count.
pub fn normalize_tasks(text: &str) -> String {
    text.split('\n').map(normalize_task_line).collect::<Vec<_>>().join("\n")
}

fn normalize_task_line(line: &str) -> String {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    let after_bullet = match rest.strip_prefix(['-', '*', '+']) {
        Some(r) => r.trim_start_matches([' ', '\t']),
        None => rest,
    };
    let Some(inside) = after_bullet.strip_prefix('[') else { return line.to_string() };
    let (mark, after) = match inside.chars().next() {
        Some(']') => (' ', &inside[1..]),
        Some(c @ (' ' | 'x' | 'X')) if inside[1..].starts_with(']') => (if c == ' ' { ' ' } else { 'x' }, &inside[2..]),
        _ => return line.to_string(),
    };
    format!("{indent}- [{mark}] {}", after.trim_start_matches([' ', '\t']))
}

/// The first non-empty line without Markdown markers, cut to a sensible length.
pub fn first_line_title(text: &str) -> String {
    let line = text.split(['\n', '\r']).find(|l| !l.is_empty()).unwrap_or_default();
    let mut title = line.trim().trim_start_matches('#').trim().to_string();
    for prefix in ["- [ ] ", "- [x] ", "- ", "* ", "> "] {
        if let Some(rest) = title.strip_prefix(prefix) {
            title = rest.to_string();
        }
    }
    let title = title.trim();
    let title = if title.chars().count() > 80 { format!("{}…", title.chars().take(79).collect::<String>()) } else { title.to_string() };
    if title.is_empty() {
        "Untitled".into()
    } else {
        title
    }
}

/// The notes bar's search query, when the text starts with `/` or `?`.
pub fn search_query(text: &str) -> Option<String> {
    let rest = text.strip_prefix('/').or_else(|| text.strip_prefix('?'))?;
    Some(rest.trim().to_string())
}

pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// The body without the title line, on one line, for the list.
pub fn preview(title: &str, body: &str) -> String {
    let mut lines: Vec<&str> = body.split(['\n', '\r']).filter(|l| !l.is_empty()).collect();
    if lines.first().is_some_and(|first| first_line_title(first) == title) {
        lines.remove(0);
    }
    let text = lines.join(" ").trim().to_string();
    if text.is_empty() {
        "No additional text".into()
    } else {
        text
    }
}

/// Tags typed in the tags field (split by commas or spaces, `#` optional)
/// plus `#tags` in the body, each once.
pub fn merge_tags(typed: &str, body: &str) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let typed = typed.split(|c: char| c == ',' || c.is_whitespace()).map(|t| t.trim_matches('#').to_lowercase());
    for tag in typed.chain(tags(body)) {
        if !tag.is_empty() && !result.contains(&tag) {
            result.push(tag);
        }
    }
    result
}

/// Tick or untick the task on `line` (counted from 0).
pub fn toggle_task(body: &str, line: usize) -> String {
    let mut lines: Vec<String> = body.split('\n').map(String::from).collect();
    if let Some(text) = lines.get_mut(line) {
        if let Some(at) = text.find("- [ ] ") {
            text.replace_range(at..at + 6, "- [x] ");
        } else if let Some(at) = text.find("- [x] ").or_else(|| text.find("- [X] ")) {
            text.replace_range(at..at + 6, "- [ ] ");
        }
    }
    lines.join("\n")
}

/// "# Title", a blank line, then the body: a note as one Markdown text.
pub fn markdown(title: &str, body: &str) -> String {
    let body = body.trim();
    if title.is_empty() || body.starts_with("# ") {
        return body.to_string();
    }
    format!("# {title}\n\n{body}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_tags_but_not_headings_or_anchors() {
        assert_eq!(tags("Call #Priya about #q3-plan, then #priya again"), vec!["priya", "q3-plan"]);
        assert_eq!(tags("# Heading\n## Sub\nsee page#part and &#38; or ##double"), Vec::<String>::new());
        assert_eq!(tags("#café/ideas- #2fast #a_b"), vec!["café/ideas", "a_b"]);
        assert_eq!(tags("(#paren) end #last"), vec!["paren", "last"]);
    }

    #[test]
    fn tidies_task_lines() {
        assert_eq!(normalize_tasks("[] milk\n-[ ] eggs\n  * [X] bread\n+ [x]jam"), "- [ ] milk\n- [ ] eggs\n  - [x] bread\n- [x] jam");
        assert_eq!(normalize_tasks("- [ ] already\n[link](x)\n[y] not a task\nplain"), "- [ ] already\n[link](x)\n[y] not a task\nplain");
    }

    #[test]
    fn titles_from_the_first_line() {
        assert_eq!(first_line_title("\n\n## Shopping list\nmilk"), "Shopping list");
        assert_eq!(first_line_title("- [ ] Call the bank"), "Call the bank");
        assert_eq!(first_line_title("> quoted"), "quoted");
        assert_eq!(first_line_title("   "), "Untitled");
        assert_eq!(first_line_title(""), "Untitled");
        let long = "word ".repeat(30);
        let title = first_line_title(&long);
        assert_eq!(title.chars().count(), 80);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn makes_an_input_like_the_mac() {
        let made = input("  Groceries #home\n[] milk  ", false);
        assert_eq!(made, Input { title: "Groceries #home".into(), body: "Groceries #home\n- [ ] milk".into(), tags: vec!["home".into()] });
        assert_eq!(input("Plan the week", true).title, "");
    }

    #[test]
    fn searches_after_a_slash_or_question_mark() {
        assert_eq!(search_query("/ milk "), Some("milk".into()));
        assert_eq!(search_query("?"), Some(String::new()));
        assert_eq!(search_query("buy milk"), None);
        assert_eq!(search_query(" /not at the start"), None);
    }

    #[test]
    fn counts_words_and_previews() {
        assert_eq!(word_count("one  two\nthree\tfour "), 4);
        assert_eq!(word_count("   "), 0);
        assert_eq!(preview("Groceries", "Groceries\nmilk\neggs"), "milk eggs");
        assert_eq!(preview("Groceries", "Groceries"), "No additional text");
        assert_eq!(preview("Other title", "first\nsecond"), "first second");
    }

    #[test]
    fn merges_typed_and_body_tags() {
        assert_eq!(merge_tags("#Work, ideas  work", "about #ideas and #new"), vec!["work", "ideas", "new"]);
        assert_eq!(merge_tags("", ""), Vec::<String>::new());
    }

    #[test]
    fn toggles_tasks() {
        let body = "list\n- [ ] milk\n  - [x] eggs";
        assert_eq!(toggle_task(body, 1), "list\n- [x] milk\n  - [x] eggs");
        assert_eq!(toggle_task(body, 2), "list\n- [ ] milk\n  - [ ] eggs");
        assert_eq!(toggle_task(body, 0), body);
        assert_eq!(toggle_task(body, 9), body);
    }

    #[test]
    fn writes_markdown_with_the_title_on_top() {
        assert_eq!(markdown("Plan", "  step one \n"), "# Plan\n\nstep one\n");
        assert_eq!(markdown("Plan", "# Plan\nstep"), "# Plan\nstep");
        assert_eq!(markdown("", "just text"), "just text");
    }
}
