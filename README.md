# FnSpeak

Dictation for macOS that runs on your Mac and learns how you talk.

I tried one of the paid dictation apps, loved what it did to my rambling, and couldn't justify a subscription for something my laptop can clearly do itself. So I built the one I wanted. Hold Fn, talk, let go. It drops the ums, fixes "send it to Sam, sorry, Priya", and spells my company's name right because I corrected it once and it remembered.

By default speech-to-text runs on your Mac, and on most Apple Silicon Macs the cleanup model does too. No account needed. FnSpeak Cloud is optional: if you choose it, your audio goes to FnSpeak's servers to be transcribed and cleaned up. Open source under the AGPL.

## What it does

Hold Fn and talk. When you let go, the text lands in whatever field you were in, cleaned up: fillers gone, stutters and repeats gone, and if you corrected yourself mid-sentence ("book it for Monday, actually Tuesday") you get the corrected version. It reads the field you're typing into, so Slack gets casual, Mail gets prose, and the terminal gets exactly what you said. It also knows each app's own words: say "slash goal clear" in a coding agent and it types `/goal clear`, "git rebase dash i" in a terminal types `git rebase -i`, and "pound general" in Slack types `#general`. In Mail, "I had to slash the budget" stays a sentence. The lists are plain files you can add to; see [the format](crates/fnspeak-core/src/apps/families/README.md).

It knows your words. It picks names up from your projects folder, contacts and calendar, and it learns from you: if it hears "kin ju" and you retype it to Corvane, next time it's Corvane. There's an undo on the pill if it guessed wrong.

Say "scratch that" to drop the last sentence, "new line" or "new paragraph" for what you'd expect, and "send it" to press Return if you've turned that on.

A few things grew out of using it every day:

- **Notes.** ⌥Space opens a little bar for a quick note, typed or dictated. Everything's searchable. Notes can mirror to a folder as Markdown if you live in Obsidian.
- **Meetings.** It records your mic and the call's audio, transcribes as you go, and when you stop you get a summary with decisions and action items. The other side's voices get names from the invite when it's clear who's who: the only other person on a 1:1, or someone who answers to their name or introduces themselves. Click a name to fix it. Only names are kept, never anything about how people sound, and the audio isn't kept either. Connect your calendar and the menu bar shows the next meeting with its Zoom, Meet or Teams link, so you can join and start recording in one click. Google and Outlook calendars work once the account is added to macOS.
- **Your AI tools can read your notes.** There's a small MCP server in the app bundle, so Claude, Cursor or whatever you use can search your notes and meetings. Read-only, local, no network.
- **Connectors.** Google, Outlook and iCloud calendars through macOS, Apple Notes, a signed webhook, meeting summaries written back to the calendar event, Shortcuts actions and `fnspeak://` links.
- **Snippets.** Save a phrase like "my calendar link" with the text it stands for, and saying it types the text. Share one with your team from its menu.
- **History.** Everything you've dictated is in the app's window, searchable, with what the speech model heard next to what got typed. Text only, on your Mac, deleted after 30 days unless you change that.
- **Your clipboard is left alone.** Pasting the dictation saves and restores whatever you had copied, and tells clipboard managers to ignore it.

If the cleanup model is slow, missing or makes something up, you get the rule-cleaned text instead. You never lose a dictation.

## Install

Grab the dmg from the newest `vX.Y.Z` release on [Releases](https://github.com/rdewsnap/FnSpeak/releases), drag FnSpeak to Applications and open it. It's signed and notarized. You need an Apple Silicon Mac on macOS 14 or later.

First launch asks for microphone and Accessibility access, picks a cleanup mode based on your hardware, and downloads the speech model (about 550 MB, plus 2.5 GB if you want cleanup to run locally). After that, dictating on your Mac needs no network. FnSpeak Cloud, your own cleanup model and Sync do.

To build it yourself you need Rust (rustup), Xcode 16 and CMake:

```bash
scripts/fetch-models.sh         # Whisper and a 4B cleanup model, about 3.1 GB
scripts/build-llama-server.sh   # llama-server for local cleanup
LLAMA_SERVER=build/llama-server scripts/build-mac.sh
open build/FnSpeak.app
```

Homebrew's llama.cpp currently fails to compile its Metal shaders on macOS 15, which is why the second script builds a pinned version.

If Fn opens the emoji picker, set System Settings → Keyboard → "Press 🌐 key to" → Do Nothing.

| | |
|---|---|
| Hold Fn | dictate while held |
| Double-tap Fn | hands-free, press Fn again to stop |
| ⌃⌥Z | swap the last dictation for the raw transcript |
| ⌥Space | notes bar |

## Windows

There's a Windows version too, newer and with less in it. Dictation works the same way: hold a key, talk, let go, and the cleaned-up text is pasted where your cursor is. Windows never tells apps about the Fn key, so it's Right Ctrl by default. Settings, history, vocabulary, snippets, per-app writing styles, notes and meetings are all there, laid out like the Mac's. Speech runs on the CPU, which is fast enough that I haven't missed a GPU.

First launch walks you through the microphone, the cleanup mode (picked from your hardware, as on the Mac) and the downloads: the speech model (about 650 MB), and for local cleanup the same 2.5 GB model the Mac uses plus llama.cpp's server (under 40 MB). Settings live in `%APPDATA%\FnSpeak`, models in `%LOCALAPPDATA%\FnSpeak\Models`, and the log is `%LOCALAPPDATA%\FnSpeak\Logs\fnspeak.log`.

Local cleanup runs llama.cpp's `llama-server` from a pinned official release (b12000), checked against its published hash. FnSpeak takes the Vulkan build when there's a graphics card, since it works on NVIDIA, AMD and Intel without installing CUDA, and the CPU build otherwise. On an RTX 3070 a cleanup takes 100 to 450 ms once warm, about 1.2 s for a 40-second ramble. The server stops with FnSpeak, even if FnSpeak crashes. To run your own build (CUDA, say), choose its `llama-server.exe` in Settings → Cleanup. Cloud cleanup works with Anthropic, Groq or anything OpenAI-compatible, and keys are encrypted for your Windows account.

To build it you need Rust (rustup, MSVC toolchain), the Visual Studio C++ build tools and LLVM (`winget install LLVM.LLVM`, for the speech library's bindings):

```powershell
scripts\fetch-models.ps1 all         # optional: the app downloads what it needs itself
scripts\build-windows.ps1            # build\FnSpeak\FnSpeak.exe with its DLLs, word packs and llama-server
build\FnSpeak\FnSpeak.exe
```

The build bundles the `llama-server` that `fetch-models.ps1` downloaded (or `$env:LLAMA_SERVER`) into `build\FnSpeak\llama`. `-Whisper` adds Whisper as a second engine; it uses Visual Studio's CMake if there's none on PATH. Whisper runs on the CPU on Windows and takes about 6 seconds a dictation on a recent desktop, against about 0.2 s for the standard engine, which is why Whisper is not the default here.

| | |
|---|---|
| Hold Right Ctrl | dictate while held |
| Double-tap Right Ctrl | hands-free, press it again to stop |
| Esc | cancel |
| Ctrl+Alt+Z | swap the last dictation for the raw transcript |
| Ctrl+Alt+Space | the notes bar |

Right Alt, Ctrl+Win, Ctrl+Space or any key you record work too (Settings → Dictation). FnSpeak keeps a lone press of the key to itself, so Right Alt doesn't open menus and Win doesn't open Start, but Right Ctrl+C is still copy.

A few command-line switches help when something's off: `FnSpeak.exe --transcribe clip.wav` runs files through the same engine and settings (`--repeat 2` to see warm timings), `--list-devices` lists microphones, `--record-test 5` records five seconds and prints the level and transcript, `--system-audio-test 5` checks that a meeting can hear what the PC plays, `--test-connection` tries the saved cloud provider and key, `--fetch-models cleanup` downloads local cleanup, and `--quit` stops the running app.

Notes work as on the Mac. Ctrl+Alt+Space (or the pill's note button) opens the notes bar on top of whatever you're in; type or dictate, Enter saves, Esc puts it away and hands the keyboard back, and `/` searches. The cleanup model titles each note in the background, `#words` become tags, the Notes page lists, searches and edits them with a Markdown preview, and Settings → Notes can mirror them into a folder as Markdown for Obsidian. A dictation with nowhere to go can be kept from the copy bar, and long dictations can be kept as notes on their own.

Meetings work as on the Mac. Start one from Home, the tray menu, the pill or `fnspeak://meeting/start`; it docks to the edge of the screen with your notes, the live transcript and, when you stop, a summary with action items, and the pill shows a red dot while it records. Your microphone is "Me" and what the PC plays is the other side, recorded with Windows' process loopback, which leaves FnSpeak's own sounds out; with the speaker model (Settings → Meetings) far-side voices are told apart as Speaker 1, Speaker 2 and so on, and named from the invite when the transcript makes it clear who's who. Summaries come from the local or cloud cleanup model, and dictation keeps working during a meeting. When Zoom, Teams, Slack, Webex or a Meet tab looks like a call, the pill and a notification offer to record it. There's no echo cancellation on Windows yet, so on a call through speakers wear headphones, or the other side can show up under "Me" as well. The audio is never kept.

`fnspeak://` links work for scripts and launchers: `fnspeak://note?text=…` saves a note, `fnspeak://dictate` starts or finishes a dictation, `fnspeak://meeting/start?title=…` and `fnspeak://meeting/stop` start and stop a meeting, and `fnspeak://open?page=notes` opens a page. They can be switched off in Connectors.

Connectors has the Mac's webhook: notes and finished meetings are posted as JSON (`note.created`, `note.updated` once you stop typing, `meeting.finished`), signed with HMAC-SHA256 when you set a secret, and retried twice. Notes and meetings can be saved as Markdown for Obsidian. The MCP server is included (`fnspeak-mcp.exe`), so your AI can search your notes, meetings and dictation history; Settings → MCP has the setup for Claude Desktop, Claude Code, ChatGPT and Codex, Cursor, VS Code and Windsurf, and adds it to Claude Desktop or Cursor for you.

The optional account works as on the Mac (Settings → Account): sign in with an emailed link, which opens FnSpeak and only works on the PC that asked for it, or with Google when the server offers it. The session token is encrypted for your Windows account. Signed in, notes and meetings sync between your PCs and Macs (newest edit wins, deletions travel), teams share a glossary that's pulled into your vocabulary and snippets that expand in your dictations, a note or meeting can be shared with a team, word packs can be chosen for your Mac, iPhone and PC from any of them, and Cleanup can use FnSpeak Cloud. To use your own server, open "Use a self-hosted server" at the bottom of the Account tab, or set `serverURL` in `settings.json`.

The iPhone link works as on the Mac (Settings → iPhone): turn it on, scan the code with the FnSpeak iPhone app, and the phone's keyboard sends its recordings to the PC and gets the text back, so phone dictations get your vocabulary, snippets and cleanup and show up in History. It's TLS 1.2 keyed by the code (the same protocol as the Mac's, so the phone can't tell them apart), on port 47823, and the PC announces itself on the network through Windows' own mDNS. The first time it's on, Windows may ask whether FnSpeak can use your network; allow it on private networks, or the phone can't reach the PC. Reset Pairing unpairs every phone. `scripts\phone-link-client.py` (Python 3.13) stands in for the phone when testing.

Calendars come in differently: Windows has nothing like the Mac's Calendar app to read, so in Connectors you paste each calendar's private address (Google's "secret address in iCal format", Outlook's published ICS link, or an iCloud public calendar link), and FnSpeak downloads it every five minutes. From there it's the Mac's behaviour: the event on now names a meeting and lists who's in it, Home and the tray menu show the next meeting with Join and Join and Record, the pill offers it ten minutes before, a call during an event is offered by the event's name, and short titles and attendees' names go into the vocabulary. Repeating events, exceptions, time zones (including Outlook's Windows zone names) and all-day, cancelled, declined and free events are handled. The addresses are read-only, so a summary can't be added to the calendar event as it is on the Mac, and they're kept encrypted for your Windows account, since each works like a password to its calendar. Google can take a few hours to show changes in its address.

Not on Windows yet: Apple Notes and the other Apple-only connectors. Their settings are in the same places, marked as not available.

For testing, `FNSPEAK_DATA_DIR` runs FnSpeak on another data folder: its settings, notes and logs go there, and it keeps apart from the installed FnSpeak (and leaves `fnspeak://` links registered to it), so a test copy can run alongside. `FNSPEAK_LINK_LOOPBACK=1` keeps the iPhone link on this PC (127.0.0.1, announced on the loopback interface only), so testing it never reaches the network or brings up the firewall prompt.

## How it works

Audio goes to Whisper (whisper.cpp), with your vocabulary passed in as a prompt. A rule-based filter strips um/uh, `I-I`, `the the`. Misheard names get matched by sound against your vocabulary (`PG vector` → `pgvector`). Commands and symbols for the app you're in are written by fixed rules, so they work with cleanup off. Then a small language model handles the judgment calls: `like`, `you know`, restarts, and corrections that reach back a few sentences. Last, a guardrail rejects any rewrite that adds words you didn't say, or that drops, spells out or invents a command or symbol. A dictation that's already clean, with no fillers, corrections or lists in it, skips the model altogether, which is most of them and saves about half the wait.

The cleanup model runs through llama.cpp as a sidecar on localhost. If your Mac can't run it comfortably you can point it at your own API key (Anthropic, Groq, anything OpenAI-compatible), or turn it off and just get the rule-based cleanup, which is instant. With your own key only text is sent, never audio (FnSpeak Cloud is different: it takes the audio and does both steps), and dictations with no self-corrections go to a cheaper model. Locally you can do the same: drop a second, smaller GGUF into the models folder and pick it under Settings → Advanced → Fast model. FnSpeak also keeps the local model warm while idle so the first dictation after a break isn't slower.

## Is it any good?

`fnspeak-bench` scores the pipeline on word error rate, whether your vocabulary came out spelled right, fillers left behind, and whether self-corrections were applied. You can paste other tools' output into the manifest and score them on the same clips.

```bash
cargo run -p fnspeak-bench -- --manifest bench/manifest.example.jsonl --vocab bench/vocab.example.txt
```

Record clips as 16 kHz mono WAV, e.g. `ffmpeg -f avfoundation -i ":0" -ar 16000 -ac 1 bench/clips/vocab-01.wav`, and run with `--features whisper` for the full pipeline. `--beam N` sets Whisper's beam size (1 is greedy), and the table reports STT and cleanup latency separately. Add `--live` to also run the clips the way the app does, transcribing at pauses while the audio comes in, so the latency shown is what's left after you let go of the key.

There is also a small fine-tuned cleanup model, so slower Macs can do cleanup locally. It never learns from your recordings, and it comes under its own [model license](MODEL-LICENSE.md).

## Connecting an AI assistant

```json
{"mcpServers":{"fnspeak":{"command":"/Applications/FnSpeak.app/Contents/MacOS/fnspeak-mcp"}}}
```

Or for Claude Code: `claude mcp add fnspeak -- /Applications/FnSpeak.app/Contents/MacOS/fnspeak-mcp`. Add `--allow-write` if you want the assistant to be able to save notes.

## Sync and teams

Everything above works with no account. If you want your notes on two Macs, a shared glossary with your team, or cleanup without running a model or managing a key, the app can sign in to a server. The server is in this repo (`crates/fnspeak-server`), one binary, SQLite or Postgres, docker compose in `deploy/`. Run your own or use mine once it's up. Syncing sends only the text you choose to sync. The one thing that sends audio is FnSpeak Cloud, if you pick it for speech and cleanup: then each dictation's audio goes to FnSpeak's servers to be transcribed and cleaned up.

Signed in, word packs (the lists of names in `wordpacks/`, like the apps on your phone) can be switched on or off separately for your Mac, iPhone and PC: Vocabulary shows a checkbox for each pack on each, and the choices follow you to every device. Signed out, each device has its own switches, as before.

## Layout

```
crates/fnspeak-core     the pipeline: STT, filter, vocabulary, cleanup, commands, notes, meetings
crates/fnspeak-ffi      the engine the apps drive: UniFFI bindings for the Mac app, a Rust library for Windows
crates/fnspeak-mcp      the local MCP server
crates/fnspeak-bench    benchmark CLI
crates/fnspeak-server   optional backend: accounts, teams, sync, hosted cleanup
apps/mac                  the menu bar app (Swift)
apps/windows              the Windows tray app (Rust)
prompts/                  model prompts
wordpacks/                known names shared by both apps (phone apps today)
deploy/                   Dockerfile, compose, Fly config
```

Contributions welcome; see CONTRIBUTING.md for how branches work here. First-time contributors sign a short [Contributor License Agreement](CLA.md).

## License

FnSpeak is free software under the [GNU Affero General Public License](LICENSE), version 3 or later. © 2026 Ryan Dewsnap.

Use it for anything, at home or at work, at no cost. If you distribute a modified version, or run one as a service for other people, you have to publish your source under the same license.

The fine-tuned cleanup model is not covered by the AGPL either. Its weights have their own [model license](MODEL-LICENSE.md): free to use for your own dictation, at home or at work, but not to sell or build into a commercial product.

The name FnSpeak and the keycap icon are not covered by the license. Forks need their own name and icon. See [TRADEMARKS.md](TRADEMARKS.md).
