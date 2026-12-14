# Build flavours

The Mac app is built three ways from the same commit. Releases are always the
customer build; the developer and tester builds exist for working on the app.

| | Customer | Developer | Tester |
|---|---|---|---|
| For | everyone | the person developing FnSpeak, on their own Mac | someone testing a build who has agreed to send problem reports |
| Build | `scripts/build-mac.sh` → `build/` | `FNSPEAK_BUILD=developer scripts/build-mac.sh` → `build-developer/` | `FNSPEAK_BUILD=tester scripts/build-mac.sh` → `build-tester/` |
| Swift conditions | none | `FNSPEAK_CAPTURE` | `FNSPEAK_CAPTURE`, `FNSPEAK_TESTER` |
| Dictation capture | not compiled in | compiled in, on by default | compiled in, on by default |
| Report a Problem | no | no | Settings → Advanced and the menu bar menu |
| Info.plist `FnSpeakBuildFlavor` | `customer` | `developer` | `tester` |
| About page | normal | says "Developer build" and the commit | says "Tester build" and the commit |

All three use the bundle id `com.fnspeak.FnSpeak` and install as
`/Applications/FnSpeak.app`. To see which one is installed:

    defaults read /Applications/FnSpeak.app/Contents/Info.plist FnSpeakBuildFlavor

## How the switch works

`FNSPEAK_BUILD` (`customer` by default) is read by `scripts/build-mac.sh`. The
developer and tester builds add the `capture` cargo feature to `fnspeak-ffi`
and the Swift conditions above, build Swift in a scratch folder of their own
(`apps/mac/.build-developer`, `.build-tester`) so the flavours don't rebuild
each other, and write the app to their own output folder.

After every build, `scripts/check-build-flavor.sh` checks the binary matches
its flavour: a customer binary must contain no capture or problem-report code,
and the other two must contain theirs. There is no setting that turns a
customer build into either of the others; the code isn't there.

`scripts/make-dmg.sh` and `scripts/notarize.sh` refuse a developer build, and
the release scripts always build the customer flavour.

Run the tests for a flavour with:

    FNSPEAK_BUILD=developer scripts/build-mac.sh --test

## Capture (developer and tester builds)

Capture keeps each dictation's audio (16 kHz mono FLAC) and its text at every
step in `~/Library/Application Support/FnSpeak/Capture/`, one folder per day.
The record format is `CaptureRecord` in
`apps/mac/Sources/FnSpeak/Capture/CaptureRecord.swift`.

- Password fields, apps excluded from dictation and apps on the capture
  exclude list (password managers by default) are never captured.
- The folder is readable only by the user's account, excluded from Time
  Machine and Spotlight, and never uploaded or synced. Retention defaults to
  90 days, and Settings can delete everything.
- `fnspeak-capture-export` (in `crates/fnspeak-bench`) turns captures into a
  bench manifest for `fnspeak-bench`, plus before-and-after pairs from
  dictations that were corrected by hand.

## Report a Problem (tester build)

The tester build adds Report a Problem, which writes a zip on the tester's Mac
with a note, a system summary, settings, logs, captures and copies of the
app's databases for a chosen time range. Nothing is uploaded; the tester sends
the zip themselves. Secrets (API keys, tokens, passwords, webhook secrets)
appear only as "set" or "not set". The code is in
`apps/mac/Sources/FnSpeak/Tester/`.

## Test-data runs

A run with `FNSPEAK_DATA_DIR` set uses that folder as a stand-in for the
app's data. It keeps its settings in `settings.plist` inside the folder,
never reads or writes the real app's settings, Keychain items or logs, and
refuses to start if the folder is really the app's own data folder. It also
leaves Calendar, Contacts and the projects folder alone unless
`FNSPEAK_STANDIN_PERSONAL_DATA=1` is set. `FNSPEAK_SNAPSHOTS=/some/dir` writes
renders of the app's screens there.

To see a fresh install's onboarding, quit FnSpeak and run a copy on an empty
stand-in folder:

    T=$(mktemp -d)
    CFFIXED_USER_HOME="$T/home" FNSPEAK_DATA_DIR="$T/data" FNSPEAK_SNAPSHOTS="$T/shots" \
        build/FnSpeak.app/Contents/MacOS/FnSpeak

The developer build has two more hooks, ignored on real data and rejected by
the flavour check in customer and tester builds:

- `FNSPEAK_TEST_AUDIO=clip.wav` (16-bit, 16 kHz mono) plays the clip in place
  of the microphone for every dictation and meeting.
- `FNSPEAK_DRIVER=/some/dir` takes commands appended to `/some/dir/inbox` and
  answers in `/some/dir/outbox`; `TestDriver.swift` lists the commands.
