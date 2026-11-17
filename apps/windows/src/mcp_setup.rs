// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! How to point an MCP client at the bundled fnspeak-mcp, after MCPSetup in
//! MCPTab.swift: the same apps, with where each keeps its servers on
//! Windows. The server is the same for all of them; only where its command
//! goes differs. Plain Rust, tested on every platform; the settings tab
//! reads and writes the files.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The apps the page has steps for, in the Mac's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    ClaudeDesktop,
    ClaudeCode,
    ChatGpt,
    Cursor,
    VsCode,
    Windsurf,
    Other,
}

/// Where a user's folders are, for finding the apps' config files.
pub struct Folders {
    /// %USERPROFILE%
    pub home: PathBuf,
    /// %APPDATA%
    pub app_data: PathBuf,
}

impl Client {
    pub const ALL: [Client; 7] =
        [Client::ClaudeDesktop, Client::ClaudeCode, Client::ChatGpt, Client::Cursor, Client::VsCode, Client::Windsurf, Client::Other];

    /// The key the settings page remembers the choice by.
    pub fn key(self) -> &'static str {
        match self {
            Client::ClaudeDesktop => "claudeDesktop",
            Client::ClaudeCode => "claudeCode",
            Client::ChatGpt => "chatgpt",
            Client::Cursor => "cursor",
            Client::VsCode => "vscode",
            Client::Windsurf => "windsurf",
            Client::Other => "other",
        }
    }

    pub fn from_key(key: &str) -> Option<Client> {
        Client::ALL.into_iter().find(|c| c.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Client::ClaudeDesktop => "Claude Desktop",
            Client::ClaudeCode => "Claude Code",
            Client::ChatGpt => "ChatGPT and Codex",
            Client::Cursor => "Cursor",
            Client::VsCode => "VS Code",
            Client::Windsurf => "Windsurf",
            Client::Other => "Something else",
        }
    }

    /// Where the app keeps its MCP servers on Windows, when that's a file we know.
    pub fn config_file(self, folders: &Folders) -> Option<PathBuf> {
        let home = &folders.home;
        Some(match self {
            Client::ClaudeDesktop => folders.app_data.join("Claude").join("claude_desktop_config.json"),
            Client::ClaudeCode => home.join(".claude.json"),
            Client::ChatGpt => home.join(".codex").join("config.toml"),
            Client::Cursor => home.join(".cursor").join("mcp.json"),
            Client::VsCode => folders.app_data.join("Code").join("User").join("mcp.json"),
            Client::Windsurf => home.join(".codeium").join("windsurf").join("mcp_config.json"),
            Client::Other => return None,
        })
    }

    /// Whether the app's config already mentions the server.
    pub fn is_connected_in(config: &str) -> bool {
        config.contains("fnspeak-mcp")
    }

    /// FnSpeak can write this app's config itself: it keeps its servers in
    /// a JSON file under `mcpServers` (and the app is installed, which the
    /// settings tab checks by the file's folder being there).
    pub fn can_add_for_you(self) -> bool {
        matches!(self, Client::ClaudeDesktop | Client::Cursor)
    }

    /// What to do with the snippet.
    pub fn steps(self) -> &'static str {
        match self {
            Client::ClaudeDesktop => "Use the button, or in Claude Desktop open Settings → Developer → Edit Config and add this.",
            Client::ClaudeCode => "Run this in a terminal.",
            Client::ChatGpt => "Run this in a terminal if you have the Codex CLI. Or in the ChatGPT desktop app, add an MCP server, choose STDIO, and give it the path below as the command.",
            Client::Cursor => "Use the button, or add this to %USERPROFILE%\\.cursor\\mcp.json.",
            Client::VsCode => "In VS Code, run MCP: Open User Configuration from the Command Palette and add this.",
            Client::Windsurf => "In Windsurf, open the MCP settings from the Cascade panel, choose to edit the config, and add this.",
            Client::Other => "Any app that can start a local MCP server works. Give it this as the command; it talks over stdio.",
        }
    }

    pub fn snippet_title(self) -> &'static str {
        match self {
            Client::ClaudeDesktop => "claude_desktop_config.json",
            Client::ClaudeCode | Client::ChatGpt => "Terminal",
            Client::Cursor | Client::VsCode => "mcp.json",
            Client::Windsurf => "mcp_config.json",
            Client::Other => "Command",
        }
    }

    pub fn snippet(self, server: &Path, allow_write: bool) -> String {
        let command = command_line(server, allow_write);
        match self {
            Client::ClaudeDesktop | Client::Cursor | Client::Windsurf => {
                pretty(&json!({ "mcpServers": { "fnspeak": entry(server, allow_write, false) } }))
            }
            Client::VsCode => pretty(&json!({ "servers": { "fnspeak": entry(server, allow_write, true) } })),
            Client::ClaudeCode => format!("claude mcp add fnspeak -- {command}"),
            Client::ChatGpt => format!("codex mcp add fnspeak -- {command}"),
            Client::Other => command,
        }
    }

    /// Something this app can't do, worth saying before someone goes looking.
    pub fn limit(self) -> Option<&'static str> {
        match self {
            Client::ChatGpt => Some("The ChatGPT desktop app, the Codex CLI and the Codex IDE extension share this setup. ChatGPT in a browser or on a phone only connects to servers on the internet, so it can't reach FnSpeak's, which never leaves this PC."),
            _ => None,
        }
    }
}

/// The server's entry in an app's config.
fn entry(server: &Path, allow_write: bool, stdio_type: bool) -> Value {
    let mut entry = Map::new();
    entry.insert("command".into(), Value::String(server.display().to_string()));
    if allow_write {
        entry.insert("args".into(), json!(["--allow-write"]));
    }
    if stdio_type {
        entry.insert("type".into(), Value::String("stdio".into()));
    }
    Value::Object(entry)
}

/// The command as a terminal takes it, the path quoted when it needs to be.
pub fn command_line(server: &Path, allow_write: bool) -> String {
    let path = server.display().to_string();
    let safe = path.chars().all(|c| c.is_ascii_alphanumeric() || "\\/:._-+".contains(c));
    let quoted = if safe { path } else { format!("\"{path}\"") };
    quoted + if allow_write { " --allow-write" } else { "" }
}

/// Pretty JSON with sorted keys, as the Mac writes it.
fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(&sorted(value.clone())).unwrap_or_default()
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// `existing` (the app's config as it is, empty when there's none) with the
/// server added under `mcpServers`, everything else kept. An error when the
/// file isn't valid JSON, so it's left alone.
pub fn add_to_config(existing: &str, server: &Path, allow_write: bool, label: &str) -> Result<String, String> {
    let mut config = if existing.trim().is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Value>(existing) {
            Ok(Value::Object(map)) => map,
            _ => return Err(format!("{label}'s config isn't valid JSON, so it was left alone. Paste the snippet in by hand.")),
        }
    };
    let mut servers = match config.remove("mcpServers") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    servers.insert("fnspeak".into(), entry(server, allow_write, false));
    config.insert("mcpServers".into(), Value::Object(servers));
    Ok(pretty(&Value::Object(config)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> Folders {
        Folders { home: PathBuf::from(r"C:\Users\ana"), app_data: PathBuf::from(r"C:\Users\ana\AppData\Roaming") }
    }

    #[test]
    fn lists_the_macs_apps_in_its_order() {
        let labels: Vec<&str> = Client::ALL.iter().map(|c| c.label()).collect();
        assert_eq!(labels, ["Claude Desktop", "Claude Code", "ChatGPT and Codex", "Cursor", "VS Code", "Windsurf", "Something else"]);
        for client in Client::ALL {
            assert_eq!(Client::from_key(client.key()), Some(client));
        }
    }

    #[test]
    fn knows_where_each_app_keeps_its_servers_on_windows() {
        let f = folders();
        // The paths are joined with the separator of whatever runs the tests.
        let path = |c: Client| c.config_file(&f).map(|p| p.display().to_string().replace('/', "\\"));
        assert_eq!(path(Client::ClaudeDesktop).as_deref(), Some(r"C:\Users\ana\AppData\Roaming\Claude\claude_desktop_config.json"));
        assert_eq!(path(Client::ClaudeCode).as_deref(), Some(r"C:\Users\ana\.claude.json"));
        assert_eq!(path(Client::ChatGpt).as_deref(), Some(r"C:\Users\ana\.codex\config.toml"));
        assert_eq!(path(Client::Cursor).as_deref(), Some(r"C:\Users\ana\.cursor\mcp.json"));
        assert_eq!(path(Client::VsCode).as_deref(), Some(r"C:\Users\ana\AppData\Roaming\Code\User\mcp.json"));
        assert_eq!(path(Client::Windsurf).as_deref(), Some(r"C:\Users\ana\.codeium\windsurf\mcp_config.json"));
        assert_eq!(path(Client::Other), None);
    }

    #[test]
    fn writes_each_apps_snippet() {
        let server = Path::new(r"C:\Program Files\FnSpeak\fnspeak-mcp.exe");
        assert_eq!(Client::ClaudeCode.snippet(server, false), r#"claude mcp add fnspeak -- "C:\Program Files\FnSpeak\fnspeak-mcp.exe""#);
        assert_eq!(
            Client::ChatGpt.snippet(server, true),
            r#"codex mcp add fnspeak -- "C:\Program Files\FnSpeak\fnspeak-mcp.exe" --allow-write"#
        );
        assert_eq!(Client::Other.snippet(Path::new(r"C:\Apps\fnspeak-mcp.exe"), false), r"C:\Apps\fnspeak-mcp.exe");
        let desktop = Client::ClaudeDesktop.snippet(server, true);
        assert_eq!(
            serde_json::from_str::<Value>(&desktop).unwrap(),
            json!({"mcpServers": {"fnspeak": {"args": ["--allow-write"], "command": r"C:\Program Files\FnSpeak\fnspeak-mcp.exe"}}})
        );
        assert!(desktop.find("\"args\"").unwrap() < desktop.find("\"command\"").unwrap(), "keys are sorted");
        let vscode = Client::VsCode.snippet(server, false);
        assert_eq!(
            serde_json::from_str::<Value>(&vscode).unwrap(),
            json!({"servers": {"fnspeak": {"command": r"C:\Program Files\FnSpeak\fnspeak-mcp.exe", "type": "stdio"}}})
        );
        assert_eq!(Client::Windsurf.snippet_title(), "mcp_config.json");
        assert!(Client::ChatGpt.limit().is_some() && Client::Cursor.limit().is_none());
    }

    #[test]
    fn adds_the_server_and_keeps_the_rest() {
        let server = Path::new(r"C:\FnSpeak\fnspeak-mcp.exe");
        let existing = r#"{"globalShortcut": "Ctrl+Space", "mcpServers": {"other": {"command": "x"}}}"#;
        let written: Value = serde_json::from_str(&add_to_config(existing, server, false, "Claude Desktop").unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"globalShortcut": "Ctrl+Space", "mcpServers": {"other": {"command": "x"}, "fnspeak": {"command": r"C:\FnSpeak\fnspeak-mcp.exe"}}})
        );
        assert!(Client::is_connected_in(&add_to_config("", server, true, "Cursor").unwrap()));
        assert!(add_to_config("{not json", server, false, "Cursor").unwrap_err().starts_with("Cursor's config isn't valid JSON"));
        assert!(add_to_config("[1]", server, false, "Cursor").is_err());
    }
}
