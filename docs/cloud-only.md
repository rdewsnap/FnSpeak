# FnSpeak Cloud without local models

FnSpeak Cloud does both speech and cleanup, so a Mac set up for Cloud should
not need any model on disk. Until now the engine refused to start without a
local speech model, and the local model was also the fallback when Cloud
couldn't take a dictation. This note says how it works now.

## States

| Local speech model | Cloud            | What happens                                                     |
| ------------------ | ---------------- | ---------------------------------------------------------------- |
| yes                | any              | Cloud when set up, this Mac when it can't be reached. The offline fallback now cleans with the local cleanup model when one is installed; with none it's the instant filter, as before. |
| no                 | signed in, works | Dictation goes through Cloud. History written as normal.         |
| no                 | can't take it    | The dictation fails with a clear reason. The pill says so and offers the download. Nothing is written to history. |
| no                 | not set up       | Key down shows the offline pill at once. Nothing is recorded.    |
| no                 | Local chosen     | The engine starts with no speech model, so notes, history and settings work. Key down shows the pill at once ("Download the models to dictate on this Mac.", code `no_model`) and nothing is recorded. Home, the sidebar, General and the menu say the models are needed. |

"Can't take it" is whatever the hosted client already reports as a failure
(`HostedError` in `crates/fnspeak-core/src/hosted.rs`). Nothing new is
detected:

- `offline`: no connection could be made. Connect timeout is 5 s, so a Mac
  with no network fails at once and an unreachable server within 5 s.
- `timeout`: the host took longer than the dictation's own timeout, 15 s
  plus half the clip length, capped at 120 s. The pass request has 8 s.
- `not_on_plan`, `sign_in_expired`, `signed_out`, `no_host`: answers about
  the account. The client remembers them for 10 minutes, so a repeat
  attempt fails at once instead of asking again.
- `host_error`, `bad_answer`, `pass_refused`: the host answered but not
  usefully.

A streamed dictation that fails falls back to one upload first, exactly as
before; only when that upload also fails does the dictation fail.

## What each screen says

Onboarding (cards since the onboarding redesign):

1. Welcome.
2. "Where should FnSpeak run?" On this Mac or FnSpeak Cloud as two cards,
   with neither picked, so Continue stays off until one is. The one the
   hardware check recommends wears a "Recommended" badge. Under Cloud: the
   plan row (sign in to see plans; signed in, the server's plan words and
   buttons, which open the website in the browser), and a checkbox, ticked
   by default: "Also download the models to this Mac, so you can dictate
   without a connection (recommended)". Then "I'll record meetings with
   FnSpeak", off by default on a new install; off means meetings never
   come up (see `MeetingsGate`).
3. "Get the models": the list of what will be installed and one button that
   installs all of it, with one progress bar. Never a choice of only the
   speech or only the cleanup model.
   - Local: Whisper + cleanup (+ speaker model, + summary model when needed,
     if meetings is on). Continue waits for the speech model, as before.
   - Cloud with the backup: Whisper + cleanup (+ speaker model if meetings is
     on). Continue doesn't wait: Cloud works now, the install carries on in
     the background, and it is started on Continue if it wasn't already.
   - Cloud without the backup: nothing for dictation, so the step is
     skipped, unless meetings is on (meetings need the speech model on this
     Mac, see below), in which case Whisper + speaker model.
   - On a Mac the hardware check rates as small, the step says these are
     already FnSpeak's smallest models. There are no smaller variants of
     either model to fall back to (one Whisper file, one cleanup file), so the
     standard ones are installed.
4. Connectors, skippable: calendars (only with meetings on), Contacts, a
   notes folder, Apple Notes. 5. Hotkey. 6. Try it.

Pill, when a dictation can't happen (with a Download button that opens the
"Download the offline models" window and starts the install):

- offline: "You're offline. Download the models to dictate offline."
- timeout / host trouble: "FnSpeak Cloud didn't answer. Download the models to dictate offline."
- not on plan: "Your plan doesn't include FnSpeak Cloud. Download the models to dictate here."
- signed out / sign-in expired / not set up: "Sign in under Account, or download the models to dictate here."
- meeting: "Meetings need the models on this Mac."

The menu bar menu has "Download offline models…" while there is no local
speech model. Lasting reasons (plan, sign-in) also go to Home's warning line.

A Whisper file that won't load: on Cloud the engine starts with no speech
model and Home, Advanced and the pill offer "Download Again" (the file is
removed and fetched again). On Local the engine fails as before, with the
same offer.

## Offline cleanup on Cloud

`Pipeline::offline_cleaner` holds the local cleanup model, loaded beside
FnSpeak Cloud when it is on disk (`set_offline_cleanup` in the FFI). When
the host can't take a dictation, the fallback cleans with it in local mode;
with none loaded it stays filter-only. This is the only change in
`pipeline.rs`. The Cloud server's copy of the core needs the same lines at
its next sync, though it never takes this path. Keeping the backup loaded
costs a running cleanup server (about 1.2 GB of memory) on a Cloud Mac that
has the model.

## Engine changes

- `SpeechEngine::CloudOnly`: no speech model on this computer. The engine
  starts with a stand-in recognizer that always fails.
- `FnSpeakError::NeedsSpeechModel(code)`: a dictation or meeting needed a
  local speech model and there isn't one. `code` is the hosted failure code
  above, `no_cloud` when Cloud isn't in use or signed in, or `meeting`.
- `dictate` and `finish_dictation` map a failure of the stand-in to
  `NeedsSpeechModel` with the hosted client's last failure. `begin_dictation`
  fails at once when there is no local model and no Cloud. `start_meeting`
  fails at once without a local model.
- `set_speech_engine` turns local speech on without restarting, so a
  downloaded Whisper is picked up straight away.
- `HostedSpeech::last_failure()` (core `hosted.rs`): what went wrong with the
  last dictation, cleared when one goes through.
- `has_local_speech()` on the engine, for the shell.

Nothing in `pipeline.rs`, `filter.rs`, `cleanup/` or `apps/` changes, so the
text a dictation produces is identical.

## Meetings

Meetings are transcribed on this Mac with the local speech model
(`Pipeline::transcribe_verbatim`); there is no hosted meeting transcription.
On a Mac without the speech model, starting a meeting shows "Meetings need
the models on this Mac." with the same install. Summaries still go to Cloud
when it is chosen.

## The older speech engine

The engine offered beside Whisper before is gone: not in onboarding, Settings, the gallery or
any download list, and Home never names it. Someone whose stored
`speechEngine` is `parakeet` keeps dictating on it (and keeps Cloud's
offline fallback) until Whisper is on disk and loads; only then is the
setting changed to `whisper`. Nothing is downloaded at launch: Home and
Settings offer Whisper through the single install, without the cleanup
model unless their setup runs cleanup on this Mac. A launch with Whisper
still missing simply tries again. The engine code and the `parakeet` cargo
feature stay (the speaker-label model is built under it).

## Meetings without the speech model

Recording isn't offered: no pill prompt, no call notification, no Record or
Join and Record in the menu. Starting one any other way shows the offline
pill with the install, and leaves any prompt where it was.

## Out of scope

- Keeping the audio of a dictation that failed so it can be retried.
- Smaller model variants; none exist yet.
- Hosted meeting transcription.
