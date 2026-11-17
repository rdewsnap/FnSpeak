// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A light Markdown reader for the note preview, as MarkdownPreview in
//! NoteEditorView.swift reads it: headings, tasks, lists, quotes and code
//! blocks line by line, and bold, italic, code and links inside a line.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(usize, String),
    /// `line` is where the task is in the text, for ticking it.
    Task {
        done: bool,
        text: String,
        line: usize,
        indent: usize,
    },
    Bullet {
        text: String,
        indent: usize,
    },
    Numbered {
        number: String,
        text: String,
        indent: usize,
    },
    Quote(String),
    Code(String),
    Paragraph(String),
    Blank,
}

pub fn blocks(text: &str) -> Vec<Block> {
    let mut result = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    for (index, raw) in text.split('\n').enumerate() {
        let raw = raw.trim_end_matches('\r');
        if raw.trim().starts_with("```") {
            match code.take() {
                Some(lines) => result.push(Block::Code(lines.join("\n"))),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = code.as_mut() {
            lines.push(raw);
            continue;
        }
        let indent = raw.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>() / 2;
        let line = raw.trim();
        result.push(if line.is_empty() {
            Block::Blank
        } else if let Some(level) = heading_level(line) {
            Block::Heading(level, line[level + 1..].to_string())
        } else if let Some(rest) = line.strip_prefix("- [ ] ") {
            Block::Task { done: false, text: rest.into(), line: index, indent }
        } else if let Some(rest) = line.strip_prefix("- [x] ").or_else(|| line.strip_prefix("- [X] ")) {
            Block::Task { done: true, text: rest.into(), line: index, indent }
        } else if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("+ ")) {
            Block::Bullet { text: rest.into(), indent }
        } else if let Some((number, rest)) = numbered(line) {
            Block::Numbered { number, text: rest, indent }
        } else if let Some(rest) = line.strip_prefix('>') {
            Block::Quote(rest.trim().into())
        } else {
            Block::Paragraph(line.into())
        });
    }
    if let Some(lines) = code {
        result.push(Block::Code(lines.join("\n")));
    }
    result
}

fn heading_level(line: &str) -> Option<usize> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    ((1..=6).contains(&hashes) && line[hashes..].starts_with(' ')).then_some(hashes)
}

/// "12. text" as ("12.", "text").
fn numbered(line: &str) -> Option<(String, String)> {
    let dot = line.find('.')?;
    let digits = &line[..dot];
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = line[dot + 1..].strip_prefix(' ')?;
    Some((line[..=dot].to_string(), rest.to_string()))
}

/// A run of text with one look.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}

/// The styled runs in one line. A marker without a partner is just text,
/// as it is in the Mac's AttributedString(markdown:).
pub fn inline(text: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let (mut bold, mut italic) = (false, false);
    let mut current = String::new();
    let flush = |spans: &mut Vec<Span>, current: &mut String, bold: bool, italic: bool| {
        if !current.is_empty() {
            spans.push(Span { text: std::mem::take(current), bold, italic, ..Default::default() });
        }
    };
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            if let Some(end) = rest[1..].find('`') {
                flush(&mut spans, &mut current, bold, italic);
                spans.push(Span { text: rest[1..1 + end].to_string(), code: true, ..Default::default() });
                rest = &rest[end + 2..];
                continue;
            }
        } else if let Some(after) = rest.strip_prefix("**") {
            if bold || after.contains("**") {
                flush(&mut spans, &mut current, bold, italic);
                bold = !bold;
                rest = after;
                continue;
            }
        } else if c == '*' {
            let after = &rest[1..];
            let opens = !italic && after.chars().next().is_some_and(|n| !n.is_whitespace()) && after.contains('*');
            if italic || opens {
                flush(&mut spans, &mut current, bold, italic);
                italic = !italic;
                rest = after;
                continue;
            }
        } else if c == '[' {
            if let Some((label, url, used)) = link(rest) {
                flush(&mut spans, &mut current, bold, italic);
                spans.push(Span { text: label, bold, italic, link: Some(url), ..Default::default() });
                rest = &rest[used..];
                continue;
            }
        }
        current.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut spans, &mut current, bold, italic);
    spans
}

/// `[label](url)` at the start of `text`: the label, the url and how many
/// bytes it took.
fn link(text: &str) -> Option<(String, String, usize)> {
    let close = text.find("](")?;
    let end = text[close + 2..].find(')')? + close + 2;
    let label = &text[1..close];
    let url = &text[close + 2..end];
    (!label.is_empty() && !url.is_empty() && !label.contains('[')).then(|| (label.to_string(), url.to_string(), end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_blocks_line_by_line() {
        let text = "# Title\n\n- [ ] milk\n  - [x] eggs\n- bread\n12. twelfth\n> said\n```\ncode here\n```\nplain #not-heading\n#nospace";
        assert_eq!(
            blocks(text),
            vec![
                Block::Heading(1, "Title".into()),
                Block::Blank,
                Block::Task { done: false, text: "milk".into(), line: 2, indent: 0 },
                Block::Task { done: true, text: "eggs".into(), line: 3, indent: 1 },
                Block::Bullet { text: "bread".into(), indent: 0 },
                Block::Numbered { number: "12.".into(), text: "twelfth".into(), indent: 0 },
                Block::Quote("said".into()),
                Block::Code("code here".into()),
                Block::Paragraph("plain #not-heading".into()),
                Block::Paragraph("#nospace".into()),
            ]
        );
    }

    #[test]
    fn keeps_an_unclosed_code_block() {
        assert_eq!(blocks("```\nlet x = 1;"), vec![Block::Code("let x = 1;".into())]);
    }

    #[test]
    fn reads_inline_styles() {
        let plain = |t: &str| Span { text: t.into(), ..Default::default() };
        assert_eq!(inline("a **bold** b"), vec![plain("a "), Span { text: "bold".into(), bold: true, ..Default::default() }, plain(" b")]);
        assert_eq!(
            inline("*it* `x*y`"),
            vec![
                Span { text: "it".into(), italic: true, ..Default::default() },
                plain(" "),
                Span { text: "x*y".into(), code: true, ..Default::default() }
            ]
        );
        assert_eq!(
            inline("see [docs](https://x.y) now"),
            vec![plain("see "), Span { text: "docs".into(), link: Some("https://x.y".into()), ..Default::default() }, plain(" now")]
        );
        // Lone markers stay as they are.
        assert_eq!(inline("2 * 3 ** 4 [x]"), vec![plain("2 * 3 ** 4 [x]")]);
        assert_eq!(inline("snake_case"), vec![plain("snake_case")]);
    }
}
