# Three desktop builds

The Mac app is built three ways from the same commit. Every release is the
customer build and the developer build; the tester build is made when a
tester needs one.

| | Customer build | Developer build | Tester build |
|---|---|---|---|
| Who | everyone | Ryan, on his own Mac | a tester who agreed to send us his data |
| Build | `scripts/build-mac.sh` → `build/FnSpeak.app` | `FNSPEAK_BUILD=developer scripts/build-mac.sh` → `build-developer/FnSpeak.app` | `FNSPEAK_BUILD=tester scripts/build-mac.sh` → `build-tester/FnSpeak.app` |
| Swift conditions | none | `FNSPEAK_CAPTURE` | `FNSPEAK_CAPTURE`, `FNSPEAK_TESTER` |
| Capture code | not compiled in | compiled in, on by default | compiled in, on by default |
| Report a Problem | no | no | Settings → Advanced and the menu bar menu |
| Bundle id | `com.fnspeak.FnSpeak` | the same | the same (permissions and data carry over) |
| Info.plist `FnSpeakBuildFlavor` | `customer` | `developer` | `tester` |
| About page | normal | says "Developer build" with the commit | says "Tester build" with the commit |
| Menu bar menu | normal | starts with "Developer build" and has a Capture submenu | normal, plus "Report a Problem…" |
| Onboarding | yes | yes | yes, with a line saying what it records |
| DMG | `FnSpeak-<version>.dmg` | never packaged | `FnSpeak-Tester-<version>.dmg`, volume "FnSpeak Tester" |

All three install as `/Applications/FnSpeak.app`. To tell which one is installed
without opening it:

    defaults read /Applications/FnSpeak.app/Contents/Info.plist FnSpeakBuildFlavor

## How the switch works

One variable, `FNSPEAK_BUILD` (`customer` by default, `developer` or
`tester`), read by `scripts/build-mac.sh`. For the developer build it:

- adds the cargo feature `capture` to `fnspeak-ffi`, which wraps the speech
  engine and the cleanup model in taps that note what each one returned, and
  exports `captureReset` / `captureTakeDetails` to Swift;
- passes `-Xswiftc -DFNSPEAK_CAPTURE` to `swift build`, which compiles
  `apps/mac/Sources/FnSpeak/Capture/` and the few `#if FNSPEAK_CAPTURE` hooks
  in `AppDelegate.swift`, `EditWatcher.swift`, the About and Privacy pages;
- builds Swift into `apps/mac/.build-developer` so the two flavours don't
  rebuild each other;
- writes `FnSpeakBuildFlavor` and `FnSpeakCommit` into Info.plist;
- puts the app in `build-developer/` instead of `build/`.

The tester build does the same with `-Xswiftc -DFNSPEAK_TESTER` added,
`apps/mac/.build-tester` and `build-tester/`. `FNSPEAK_TESTER` compiles
`apps/mac/Sources/FnSpeak/Tester/` (the problem report) and keeps the
developer-only parts of capture out: no Capture submenu or settings section,
no Flag item on the pill, no flag hotkeys. Everything else is the customer
app, with capture recording each dictation as below.

After building, the script runs `scripts/check-build-flavor.sh`, which fails the
build if a customer binary or Rust library contains any capture symbol or any
of the strings only capture uses, or a developer or tester binary lacks them.
It also fails a customer or developer binary that has the problem report's
symbols or its README heading, and a tester binary that lacks them. The
customer flavour's `swift test` runs the same symbol checks on the test
bundle, and `DiagnosticsExportTests` checks the customer's Export
diagnostics zip holds only the logs, settings.json and system.txt.

Releases can't pick up the developer or tester build: `scripts/publish-local.sh`
and the release workflow set `FNSPEAK_BUILD=customer` themselves.
`scripts/make-dmg.sh` and `scripts/notarize.sh` refuse a developer build;
`make-dmg.sh` also refuses a tester build unless the image's name has
`Tester` in it, and a customer build whose image name says tester. Run the
tests for a flavour with `scripts/build-mac.sh --test` (add
`FNSPEAK_BUILD=developer` or `tester` for the others).

There is no hidden preference that turns capture on in a customer build: the
code is not there.

## What the developer build captures

Folder: `~/Library/Application Support/FnSpeak/Capture/` (or
`$FNSPEAK_DATA_DIR/Capture`). One folder per day, `YYYY-MM-DD/`, holding
`index.jsonl` (one JSON object per dictation, rewritten in place when a later
look, flag or note updates it) and one `<id>.flac` per dictation.

Audio is FLAC, 16 kHz, mono, 16-bit: lossless, about 0.9 MB per minute of
dictation (measured on 5 minutes of recorded microphone dictations; raw 16-bit
PCM is 1.92 MB a minute).

A record (`schema: 1`):

```json
{
  "schema": 1,
  "id": "20261129-143205-3f9a0c",
  "created_at": "2026-11-29T14:32:05Z",
  "audio": "20261129-143205-3f9a0c.flac",
  "audio_ms": 5120,
  "app": { "bundle_id": "com.tinyspeck.slackmacgap", "families": ["chat"] },
  "style": "casual",
  "style_source": "auto",
  "cleanup_mode": "local",
  "runs_on": "mac",
  "build": { "version": "1.0.5", "build": "10", "commit": "4c7f9e0", "flavor": "developer" },
  "field": { "before": "ends_sentence", "ends_with_space": true, "text_after": false, "target": "field" },
  "text": {
    "raw": "so um the build is green",
    "pieces": [ { "kind": "continuing", "samples": 36000, "text": "so um the build", "error": null } ],
    "filtered": "So the build is green",
    "model_input": "So the build is green",
    "model_answer": "So the build is green.",
    "model_turns": [ { "cleaner": "local", "input": "…", "answer": "…", "error": null, "ms": 412 } ],
    "final": "So the build is green.",
    "inserted": " So the build is green.",
    "typed": " So the build is green."
  },
  "cleanup": { "outcome": "used", "reason": null, "cleaner": "local", "cloud_fallback": null,
               "parts_reused": 0, "expanded_snippets": 0, "skipped": false },
  "timings": { "stt_ms": 180, "stt_live_ms": 900, "cleanup_ms": 420, "total_ms": 610, "release_to_text_ms": 650 },
  "delivery": "pasted",
  "delete_before": 0,
  "carried_on": false,
  "screen_names": 3,
  "error": null,
  "edit": { "state": "edited", "before": "So the build is green.", "after": "So the build is red.",
            "corrected": "So the build is red.", "spill": false, "seconds_after": 2.5,
            "seen_at": "2026-11-29T14:32:19Z" },
  "flag": "unreviewed",
  "note": null
}
```

Field notes:

- `field.before` is `empty`, `ends_sentence`, `mid_sentence` or `unknown`;
  `text_after` is true when the field has text after the caret. Only these
  classes are stored, never the text around the caret.
- `text.model_input` and `text.model_answer` are the last cleanup turn's. They
  are left out when the dictation was cleaned in parts while talking
  (`cleanup.parts_reused` > 0): each turn then holds only a piece, and all of
  them are in `text.model_turns`.
- `cleanup.outcome` is `used`, `skipped` (text already clean), `rejected` (the
  guardrail or the snippet check turned the answer down; `reason` says why),
  `timeout`, `failed`, `no_model` or `not_used` (filter-only or raw mode).
- `text.pieces` lists every speech pass made for the dictation, in order,
  including passes at a pause that were later redone because the speaker
  carried on. FnSpeak Cloud dictations have no pieces or model turns (both
  happen on the server); `raw`, `final` and `inserted` are still there.
- `text.inserted` is what the core said to insert; `text.typed` is what was
  actually typed (without the opening comma when the dictation would have
  carried on the last one but the cursor had moved).
- `delivery` is `pasted`, `paste_offering_copy` (pasted, with Copy offered on
  the pill in case it went nowhere), `card` (nowhere to paste: the copy card in
  the pill), `notes` (the notes bar), `not_typed` (nothing to type) or `failed`
  (`error` says why; the audio is kept).
- `delete_before` is how many characters were deleted before typing, and
  `carried_on` says the dictation carried on the last one (its full stop
  became a comma).
- `screen_names` is how many on-screen names the app passed with the
  dictation, a count only; the names are never stored. The core drops them for
  FnSpeak Cloud and own-key cleanup.
- `edit` is the correction watcher's verdict (see below). `state` is `edited`,
  `continued` (more was typed straight after it), `replaced` (something else is
  there now, fewer than half the dictated words left), `gone` (the dictation
  left the field as typed, sent or deleted, with no fix seen) or `no_fix` (still
  there unfixed, or the field closed, when the watch ended). `after` is kept
  only for `edited`; for the rest it would be the user's own writing.
- `flag` is `unreviewed` until Ryan marks it `good` or `bad`. A dictation left
  alone is not evidence it was right.

### Manual edits

The developer build runs its own copy of the app's correction watcher
(`EditWatcher` with its `EditTracker`) after every pasted dictation, whether
or not "learn from corrections" is on, and records the same verdict the
learning gets, through a small `onNoEdit` hook for the watches that end
without one. Small fields are read twice a second; an edit counts once it has
held still for two looks, or, when the dictation leaves the field (a chat
box sent with Return), the last edit that held still before it went. Bigger
fields (documents) are looked at 8 seconds after insertion and every 4
seconds after that. The watch also looks when focus leaves the field or the
app, and one last time when the next dictation starts or after 2 minutes.

The tracker compares the field with how it was right after insertion and
keeps the region between the unchanged text before and after the dictation.
That region before and after is stored as `edit.before` / `edit.after`;
`edit.corrected` is the part that stands for the dictated text (equal to
`after` unless the edit reached into text around it), and `seconds_after` is
how long after typing the fix was first seen. `spill` is set when the edit
reached into the text around the dictation and couldn't be separated from
it, or when the result is much longer than what was said (a fix followed by
new writing can't be told apart); spilled edits aren't used for training.

Limits: apps that don't expose their text through Accessibility (some
Electron apps, terminals that draw their own text) give no verdict, so `edit`
stays null; the field must still have focus 0.6 s after insertion for the
watch to start; one verdict per dictation, so a second fix after the first
one settled isn't seen; edits made more than 2 minutes later, or after the
next dictation, are not seen; a fix typed and sent within one half-second
look is seen as `gone`; in a large document a fix is only taken at the
slower looks; text retyped wholesale shows up as `replaced`; Swap to Raw after
a dictation isn't recorded.

### Flags and notes

- Hotkeys (registered with `RegisterEventHotKey`, so they don't type
  anything): Control-Option-Command-G marks the last dictation good,
  Control-Option-Command-B marks it bad, Control-Option-Command-N asks for a
  short note.
- The idle pill's menu has a "Flag" item, and the menu bar menu has
  Capture → Mark Last Good / Mark Last Bad / Add Note….

### Privacy, even on Ryan's own Mac

- Never captured: password fields (`AXSecureTextField` role or subrole,
  checked when the dictation starts and again when it ends, along with the app
  in front), apps excluded from dictation, and apps on the capture exclude
  list. A skipped dictation also stops flags, notes and the edit verdict landing on
  the one before it. Limits: an app that doesn't report Accessibility roles
  can't show a password field as one, and a terminal's `sudo` or ssh password
  prompt isn't marked as a password field. The exclude list starts with the common password managers and
  Keychain Access; terminals and coding agents are captured. This default is
  not settled: change it in Settings → Privacy → Developer capture.
- Capture → Pause Capture in the menu bar menu stops capture without stopping
  dictation, including the dictation under way and the edit verdict for the last one.
- Retention (default 90 days) is applied at launch, every 6 hours, and as soon
  as the setting is shortened. "Delete All Captures" removes the folder.
- The folder and day folders are `0700` and every file `0600`: readable only by
  Ryan's user account. Captures can hold secrets he dictated; the settings text
  says so.
- The folder is excluded from Time Machine and carries a
  `.metadata_never_index` file for Spotlight (recent macOS may only honour
  that at a volume's root; not verified). Nothing in the app's sync (notes
  only), diagnostics export (log, settings, system summary) or any upload reads
  it. Nothing is ever uploaded.

## Tester build

For a tester running the customer experience on his own Mac, who has agreed
that it records his dictations and meetings and that he sends them to us.

### What he sees

- Onboarding's first step, under the welcome line: "This is a tester build.
  It records your dictations (audio and text) and your meetings on this Mac.
  When you report a problem, they go into a zip that you send us yourself.
  Nothing is sent automatically." Installed over an app that was already set
  up, onboarding is skipped, so the first launch shows the same words once in
  an alert instead.
- Settings → Advanced → Troubleshooting: "Report a Problem…" beside "Export
  diagnostics…", with "Tester build: your dictations (audio and text) and
  meetings are recorded on this Mac. A report puts them in a zip on your Mac
  for you to send us. Nothing is uploaded." The menu bar menu has "Report a
  Problem…" above Settings. About says "Tester build" and the commit.
- The lines that tell a customer audio is never saved (the Microphone
  permission, Privacy → Your voice, the History page) say instead that this
  build saves a copy of each dictation for problem reports, and Privacy shows
  the same notice as Advanced.

### Report a Problem

A sheet with an optional "What happened?" box, how far back to go (last 24
hours, last 7 days (the default), or everything), the list of what goes in
with sizes, and where to save (the Desktop unless he picks another folder).
"Make Report" writes `FnSpeak-report-<yyyy-MM-dd-HHmm>.zip`, shows its size
and reveals it in Finder. He sends it by whatever means suits; nothing is
uploaded. The code is `apps/mac/Sources/FnSpeak/Tester/`, the tests
`ProblemReportTests`.

Inside the zip, one folder:

- `README.txt`: every file with its size and what it is, the time range, what
  was left out for size, and the privacy rule below.
- `note.txt`: what he wrote.
- `system.txt`: macOS version and build, Mac model, chip, memory, free disk;
  app version, commit and flavour; engine status, last dictation's timings,
  meeting state; permissions (Accessibility, Microphone, Screen Recording,
  Calendar, Contacts, Input Monitoring, posting key events; System Audio
  Recording can't be read without asking); the Globe key setting, F-key
  setting, keyboards and input sources; every audio device with channels,
  sample rate and which are the defaults; displays; installed models with
  sizes; FnSpeak Cloud sign-in, plan, sync and phone link.
- `settings/stored.json` (the preferences domain as stored) and
  `settings/effective.json` (every setting as used, with the hotkey's key code
  and modifiers, and capture's settings).
- `logs/`: every file in `~/Library/Logs/FnSpeak`.
- `captures/`: each day's `index.jsonl` and FLAC audio in range, and
  `dictations.txt` with the same dictations as text.
- `databases/`: consistent copies (SQLite `VACUUM INTO`, write-ahead log
  included) of `history.db`, `notes.db`, `vocabulary.db` and `snippets.db`,
  whole.
- `history/dictations.txt`, `meetings/<id>-<date>-<title>.txt` (summary,
  action items, notes, transcript with speakers and the speech model's words
  where cleanup changed them), `notes/notes.txt`: readable text, in range.
- `meetings/diagnostics/`: every per-meeting speaker diagnostics file.
- `vocabulary/`: terms, learned corrections, sound-alikes and snippets as text.
- `crash-reports/`: FnSpeak's, llama-server's and fnspeak-mcp's reports from
  `~/Library/Logs/DiagnosticReports` and `/Library/Logs/DiagnosticReports`, in range.
- `data/`: `word-packs.json`, the `Apps` folder, and a listing of the whole
  data folder with sizes. `Models/` is listed, not copied.

The app keeps no meeting audio and throws away llama-server's output, so
neither is in a report.

A file that can't be read (a crash report owned by another user, say) is
listed in the README instead of stopping the report. If the chosen folder
can't be written, the sheet says so before any work is done.

Privacy rule: dictated text, captures and meeting content go in unredacted;
secrets that open accounts never do. API keys, the FnSpeak Cloud token and its
id, webhook secrets and addresses, passwords and Stripe ids appear only as
"set" or "not set"; URLs lose their credentials and query; anything in the
logs or system.txt that looks like a token or a URL password becomes `[removed]`.

### Making and sending the DMG

Steps, from a clean checkout of the commit to test:

1. Build the tester flavour with the cleanup server bundled:

        LLAMA_SERVER=build/llama-server FNSPEAK_BUILD=tester scripts/build-mac.sh

   `defaults read "$PWD/build-tester/FnSpeak.app/Contents/Info.plist" FnSpeakBuildFlavor`
   prints `tester`, and the log ends with the flavour check passing.
2. Sign and notarize the app (staples the ticket to it):

        NOTARY_PROFILE=fnspeak SIGN_IDENTITY="Developer ID Application: …" scripts/notarize.sh build-tester/FnSpeak.app

3. Package it, then sign, notarize and staple the disk image:

        scripts/make-dmg.sh build-tester/FnSpeak.app build-tester/FnSpeak-Tester-<version>.dmg
        NOTARY_PROFILE=fnspeak SIGN_IDENTITY="Developer ID Application: …" scripts/notarize.sh build-tester/FnSpeak-Tester-<version>.dmg

4. Check it the way the tester's Mac will:

        spctl --assess --type open --context context:primary-signature -v build-tester/FnSpeak-Tester-<version>.dmg
        xcrun stapler validate build-tester/FnSpeak-Tester-<version>.dmg

The same steps with `FNSPEAK_BUILD` left out and `build/` make a customer
DMG. What Ryan supplies: the "Developer ID Application" certificate in his
keychain (or `DEVELOPER_ID_CERT_P12_BASE64` and `DEVELOPER_ID_CERT_PASSWORD`),
and the notary login, either as the `fnspeak` keychain profile made once with
`xcrun notarytool store-credentials fnspeak --apple-id … --team-id …`, or as
`APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD` (an app-specific
password). Notarizing uploads the app to Apple, so it is his call each time.

#### What the disk image window looks like

`scripts/make-dmg.sh` lays out the image so it opens as a fixed 660 by 400
window with no toolbar, sidebar or status bar: the FnSpeak icon on the left,
the Applications folder on the right (128 point icons, Finder's own names under
them), a light grey radial-gradient background, the word FnSpeak at the top, a
solid dark block arrow between the icons, and a quiet "Drag FnSpeak to
Applications" line. No pills or rims. Finder draws icon names in black whatever
the appearance and can't be told otherwise, so the background is light so they
read clearly. The volume also gets the app icon.

The background is `assets/dmg-background.tiff` (a 1x and 2x picture in one
TIFF), drawn by `scripts/dmg-background.swift` with AppKit and the system
font. After changing the look or the icon spots, regenerate and commit it:

    swift scripts/dmg-background.swift assets/dmg-background.tiff

The icon positions in `make-dmg.sh` (`APP_X`, `APPS_X`, `APP_Y`) and the
arrow in the script have to agree: the picture is drawn for icon centres at
(170, 175) and (490, 175). Hidden items are handled for anyone
who shows hidden files (Cmd+Shift+.): `.fseventsd` is deleted before the image
is detached, and `.background` is tucked behind the Applications icon, because
parking it outside the window makes scroll bars appear for people who always
show them. With hidden files shown you may see a faint "background" label
under "Applications".

Laying out the window drives Finder with AppleScript, so it needs a logged-in
desktop session, and the first run asks for Automation permission for the
terminal (System Settings, Privacy and Security, Automation). If that step
fails or hangs past 90 seconds, `make-dmg.sh` warns and still writes a working
plain image (app plus Applications link, opens as a bare folder). Check the
last line it prints: `(designed window)` or `(plain window)`. A release should
say designed. `FNSPEAK_DMG_PLAIN=1` skips the step on purpose. Any mount of
the same volume name is detached first, so close the image before you run it.
The result is a normal compressed read-only image, so signing, notarizing and
stapling are unchanged. To look at it, open the DMG and check it in both
appearances; a Finder with "Show Path Bar" on shows a strip over the bottom of
the picture.

#### Eject after installing (not built yet)

A disk image can't run anything when it is opened or when the app is copied,
so it can't eject itself. The app can offer it, on first launch only (a
`Defaults` flag, so it never nags):

- If the app is running from a path under `/Volumes/` (opened straight off the
  image), offer "Move FnSpeak to Applications?". Copy the bundle to
  `/Applications` (replacing an older copy once it has quit), relaunch from
  there, and have the new copy do the next bullet.
- If the app is running from `/Applications` and a mounted volume named
  "FnSpeak" or "FnSpeak Tester" (see `FileManager.mountedVolumeURLs`) holds a
  `FnSpeak.app`, offer "Eject the FnSpeak disk image?". Eject with
  `NSWorkspace.shared.unmountAndEjectDevice(at:)` and say so quietly if it is
  busy rather than retrying.

This belongs in the onboarding flow, before the first step, in the Mac app
source. A tester build should word the prompt the same way.

"Check for Updates" in a tester build points at the public releases, which are
customer builds; installing one replaces the tester build.

### Seeing a fresh install

A fresh install lands in onboarding: with no `onboarded` default the app opens
the setup window instead of Home. To see what a new user gets without a second
Mac, render a throwaway copy under another bundle id (so it reads empty
defaults, not yours) with an empty data folder:

A run with `FNSPEAK_DATA_DIR` set keeps its settings in `settings.plist`
inside that folder: that file is its defaults domain, so each stand-in has
its own and nothing is left in `~/Library/Preferences`.

Known limit: AppKit keeps a few keys of its own in the app's real defaults
whatever the app does (the open and save panels' last folder and size, the
menu bar icon's position), and a stand-in run still writes those. None of
them is a setting, a note or anything a snapshot draws. A stand-in also
never reads an AI app's MCP config (so the MCP page shows nothing set up),
Calendar, Contacts or the projects folder, unless
`FNSPEAK_STANDIN_PERSONAL_DATA=1` asks for the last three. It never reads or writes the
app's own defaults, so the real app's settings, ticked action items and
onboarding stay as they were.
Nor does it hold the Mac's Globe key setting at Do Nothing with Fn as the
hotkey: that's a system setting, so a test run leaves it as it finds it.

    # Quit the real app first: two copies means two hotkey listeners and
    # two pills, and every press drives both.
    osascript -e 'tell application id "com.fnspeak.FnSpeak" to quit'
    T=$(mktemp -d)
    ditto build/FnSpeak.app "$T/FnSpeak.app"
    /usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier com.fnspeak.FnSpeak.freshcheck" "$T/FnSpeak.app/Contents/Info.plist"
    # Re-sign the parts, then the app WITH its entitlements. Signing the app
    # without them drops com.apple.security.device.audio-input, and the copy
    # can never get past the Microphone step.
    for f in "$T"/FnSpeak.app/Contents/Frameworks/*.dylib "$T"/FnSpeak.app/Contents/MacOS/fnspeak-mcp \
             "$T"/FnSpeak.app/Contents/Resources/llama-server; do
        [ -f "$f" ] && codesign --force --sign - "$f"
    done
    codesign --force --sign - --entitlements apps/mac/Support/FnSpeak.entitlements "$T/FnSpeak.app"
    codesign -d --entitlements - "$T/FnSpeak.app" | grep -q audio-input || echo "microphone entitlement missing"
    # Its own process name, so a quit meant for the real app can't reach it.
    ln "$T/FnSpeak.app/Contents/MacOS/FnSpeak" "$T/FnSpeak.app/Contents/MacOS/FnSpeakFreshCheck"
    # As on a new Mac: nothing to bring over from the app's old FnSpeak name.
    defaults write com.fnspeak.FnSpeak.freshcheck migratedFromFnSpeak -bool true
    # CFFIXED_USER_HOME keeps the copy's other per-user files apart. The
    # app finds the real folders from the user database, not from it, so
    # it can't make the real data pass as the stand-in.
    CFFIXED_USER_HOME="$T/home" FNSPEAK_DATA_DIR="$T/data" FNSPEAK_SNAPSHOTS="$T/shots" \
        "$T/FnSpeak.app/Contents/MacOS/FnSpeakFreshCheck"
    # Afterwards: forget the copy completely, then reopen the real app.
    defaults delete com.fnspeak.FnSpeak.freshcheck
    tccutil reset Microphone com.fnspeak.FnSpeak.freshcheck
    rm -rf "$T"
    open -b com.fnspeak.FnSpeak

Use `build-tester/` in the first line to see the tester build's onboarding.
`launch.txt` in the snapshot folder says which build it is, whether
onboarding was finished, and what a normal launch would open; the
`onboarding-*.png` files are the setup steps. `CFFIXED_USER_HOME` keeps the
log out of your own `~/Library/Logs`. The screen must be unlocked, or the
renders wait. Without the `migratedFromFnSpeak` line the copy brings over
this Mac's old FnSpeak settings (and reads its Keychain items), which is
not what a new user has.

macOS asks for the microphone again for the copy, because it is a separate
app to macOS (its own bundle id and an ad-hoc signature). The real app keeps
its own permission, so seeing one copy with microphone access and the other
asking for it is expected. Accessibility and Input Monitoring are the same:
the copy has to be allowed separately, and `tccutil reset` only clears the
microphone; remove the copy from the other two lists in System Settings by
hand if it was added.

### Live checks without a person

The developer build, and only it, has two hooks for checking a running app
on stand-in data (`FNSPEAK_DATA_DIR`); a real run ignores both, and
`scripts/check-build-flavor.sh` fails a customer or tester build that has
either (or `DevTools`' `FNSPEAK_SELFTEST`) in it.

- `FNSPEAK_TEST_AUDIO=clip.wav` (16-bit, 16 kHz mono: `say -o c.aiff "..."`
  then `afconvert -f WAVE -d LEI16@16000 -c 1 c.aiff clip.wav`) plays the
  clip in place of the microphone, in real time, for every dictation and
  meeting; no microphone permission is needed and none is opened. A meeting
  records no system audio on such a run.
- `FNSPEAK_DRIVER=/some/dir` takes commands appended to `/some/dir/inbox` and
  answers in `/some/dir/outbox` (`TestDriver.swift` lists them): list, move,
  minimise and close windows; click and type into them; switch light and
  dark; run app actions (open a page, the notes bar, start and stop a
  meeting or a dictation, show the try-again card); report the pill's state.
  Events go straight to the app's windows, so it works without
  Accessibility for the script and with the screen locked. To find a
  button, capture the window (`screencapture -l <window id>`) and read the
  text's position from it.

What it can't stand in for: the hotkey itself and pasting into another app
need real key events through the window server, so an unlocked screen, and
borderless icon buttons and list rows in a window that isn't key ignore its
clicks.
