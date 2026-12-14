# App families

FnSpeak knows which app you're dictating into. Each file here describes one
family of apps: which apps belong to it, the words the speech model tends to
get wrong there, the app's own commands, and which spoken words stand for
symbols.

The built-in files ship inside FnSpeak. To add your own, put a `.toml` file
in your `Apps` folder (Settings → Context → App words and commands → Open
folder) and press Reload.

- A file whose `id` matches a built-in family adds to it. Your entries come
  first and win where the two disagree.
- A file with a new `id` (or none: the file name is used) is a new family.
  If it lists an app a built-in family also lists, yours takes the app.

## A small example

Add two commands of your own to the coding agents, and a misheard name:

```toml
id = "agents"

[heard]
"bright water" = "Brightwater"

[slash]
commands = ["/ship-it", "/review-pr"]
```

Now "slash ship it" types `/ship-it`.

## What a file can hold

Plain lists go first and `[tables]` last. In TOML, a list written after a
`[table]` line is read as part of that table. FnSpeak tells you when that
happened.

| Key | What it is |
|---|---|
| `id`, `name` | The family. `id` is short and lowercase. |
| `style` | `casual`, `professional`, `email`, `code` or `notes`: how these apps are written in when you haven't picked a style yourself. |
| `apps` | Bundle ids, such as `com.tinyspeck.slackmacgap`. |
| `app_prefixes` | For a vendor whose apps share a prefix, such as `com.jetbrains.`. |
| `sites` | Parts of a URL, for the web version. |
| `titles`, `inside` | Parts of a window title, and the families whose windows to look at (browsers unless you say otherwise). This is how a coding agent in a terminal is told apart from the terminal. |
| `include` | Other families whose entries these apps use too. |
| `vocabulary` | Terms the speech model should expect, most important first. |
| `speech` | Words only the speech model is told to expect, such as code keywords. Never matched by sound or shown to the cleanup model. |
| `hints` | Short sentences for the cleanup model about conventions that need judgment. |
| `[heard]` | What gets written, lowercase, and what was meant: `"cube control" = "kubectl"`. |
| `[slash]` | `commands`: the app's slash commands. `position`: `dictation` (first words you say), `field` (and the box is empty) or `line` (and the line is empty). `any = true`: one unlisted word after "slash" is a command too. |
| `[tools]` | Command-line tools and their subcommands: `git = ["commit", "push"]`. |
| `flags` | Long flags with a hyphen inside, so "dash dash no verify" comes out as `--no-verify`. |
| `quote_after` | Flags followed by free text, which gets quoted: `-m`. |
| `extensions`, `dotfiles` | What can follow "dot": `main dot rs`, `dot env`. |
| `channels`, `mentions` | Channel names "pound" always applies to, and names "at" always applies to. |
| `functions`, `[units]` | Spreadsheet functions, and unit words after a number: `pixels = "px"`. |
| `rules` | Rules with nothing to set: `command_line`, `files`, `domain`, `email`, `cell`, `formula`, `units`, `issue_key`. |
| `[[symbol]]` | A spoken form, what it writes, and the rule that says where. |

## Symbols

A symbol entry is what you say, what gets typed, and where it applies:

```toml
[[symbol]]
say = ["dash dash", "double dash"]
write = "--"
rule = "long_flag"
```

The word alone never decides. The rule does:

| Rule | Where the spoken form becomes the symbol |
|---|---|
| `long_flag` | Before a word: "dash dash force". |
| `short_flag` | Before a single letter, or anything inside a command line: "dash m", "ls dash la". |
| `command_line` | Only inside a command line, which is a dictation that opens with a tool from `[tools]` and one of its subcommands. `glue` is `both`, `none` or `spaced`. |
| `join` | Between two words: "parse underscore config". |
| `mention` | Where a sentence opens with a name: "At Priya, can you look". |
| `prefix` | Anywhere, before a word: "at sign priya". |
| `tag` | Before a word, unless it's "the hashtag" or "what hashtag": "hashtag launch". |
| `channel` | Before a name in `channels`, or after "in", "to" or "join": "post it in pound general". |
| `number` | Before digits: "pound 123". |
| `hex` | Before three, six or eight hex digits: "hash FF5733". |
| `wrap` | Said twice, around what it wraps: "backtick foo backtick". |

To switch a built-in symbol off for a family, repeat it in your file with
`write = ""`.

Everything a rule doesn't cover is left as the words you said, for the
cleanup model to judge with the family's `hints`.
