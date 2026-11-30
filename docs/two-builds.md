# Two desktop builds

Every Mac release is built twice from the same commit:

| | Customer build | Developer build |
|---|---|---|
| Who | testers and everyone else | Ryan, on his own Mac |
| Build | `scripts/build-mac.sh` → `build/FnSpeak.app` | `FNSPEAK_BUILD=developer scripts/build-mac.sh` → `build-developer/FnSpeak.app` |
| Capture code | not compiled in | compiled in, on by default |
| Bundle id | `com.fnspeak.FnSpeak` | `com.fnspeak.FnSpeak` (same, so permissions and data carry over) |
| Info.plist `FnSpeakBuildFlavor` | `customer` | `developer` |
| About page | normal | says "Developer build" with the commit |
| Menu bar menu | normal | starts with "Developer build" and has a Capture submenu |

Both install as `/Applications/FnSpeak.app`. To tell which one is installed
without opening it:

    defaults read /Applications/FnSpeak.app/Contents/Info.plist FnSpeakBuildFlavor

## How the switch works

One variable, `FNSPEAK_BUILD` (`customer` by default, or `developer`), read by
`scripts/build-mac.sh`. For the developer build it:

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

After building, the script runs `scripts/check-build-flavor.sh`, which fails the
build if a customer binary or Rust library contains any capture symbol or any
of the strings only capture uses, or a developer binary lacks them. The
customer flavour's `swift test` runs the same symbol check on the test bundle.

Releases can't pick up the developer build: `scripts/publish-local.sh` and the
release workflow set `FNSPEAK_BUILD=customer` themselves, and
`scripts/make-dmg.sh` and `scripts/notarize.sh` refuse an app whose
`FnSpeakBuildFlavor` isn't `customer`. Run the tests for a flavour with
`scripts/build-mac.sh --test` (add `FNSPEAK_BUILD=developer` for the other).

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

## A customer build for a tester on another Mac

See the header of `scripts/build-mac.sh` and the "Tester build" section below.

### Tester build

What exists: `scripts/build-mac.sh` signs ad hoc unless `SIGN_ID` is set;
`scripts/notarize.sh` re-signs with a Developer ID (hardened runtime,
timestamp), submits to Apple's notary service, waits and staples;
`scripts/make-dmg.sh` makes the drag-to-Applications disk image;
`scripts/publish-local.sh` runs all of it for a release.

Steps, from a clean checkout of the commit to test:

1. Build the customer flavour (the default) with the cleanup server bundled:

        LLAMA_SERVER=build/llama-server scripts/build-mac.sh

   Check it: `defaults read "$PWD/build/FnSpeak.app/Contents/Info.plist" FnSpeakBuildFlavor`
   prints `customer`, and the build log ends with the flavour check passing.
2. Sign and notarize the app (staples the ticket to it):

        NOTARY_PROFILE=fnspeak SIGN_IDENTITY="Developer ID Application: …" scripts/notarize.sh build/FnSpeak.app

3. Package it, then sign, notarize and staple the disk image:

        scripts/make-dmg.sh build/FnSpeak.app build/FnSpeak-tester.dmg
        NOTARY_PROFILE=fnspeak SIGN_IDENTITY="Developer ID Application: …" scripts/notarize.sh build/FnSpeak-tester.dmg

4. Check it the way the tester's Mac will:

        spctl --assess --type open --context context:primary-signature -v build/FnSpeak-tester.dmg
        xcrun stapler validate build/FnSpeak-tester.dmg

What Ryan supplies: the "Developer ID Application" certificate in his
keychain (or `DEVELOPER_ID_CERT_P12_BASE64` and `DEVELOPER_ID_CERT_PASSWORD`),
and the notary login, either as the `fnspeak` keychain profile made once with
`xcrun notarytool store-credentials fnspeak --apple-id … --team-id …`, or as
`APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD` (an app-specific
password). Notarizing uploads the app to Apple, so it is his call each time.

A fresh install lands in onboarding: with no `onboarded` default the app opens
the setup window instead of Home. To see what a new user gets without a second
Mac, render a throwaway copy under another bundle id (so it reads empty
defaults, not yours) with an empty data folder:

    T=$(mktemp -d)
    ditto build/FnSpeak.app "$T/FnSpeak.app"
    /usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier com.fnspeak.FnSpeak.freshcheck" "$T/FnSpeak.app/Contents/Info.plist"
    codesign --force --deep --sign - "$T/FnSpeak.app"
    # Its own process name, so a quit meant for the real app can't reach it.
    ln "$T/FnSpeak.app/Contents/MacOS/FnSpeak" "$T/FnSpeak.app/Contents/MacOS/FnSpeakFreshCheck"
    # As on a new Mac: nothing to bring over from the app's old FnSpeak name.
    defaults write com.fnspeak.FnSpeak.freshcheck migratedFromFnSpeak -bool true
    CFFIXED_USER_HOME="$T/home" FNSPEAK_DATA_DIR="$T/data" FNSPEAK_SNAPSHOTS="$T/shots" \
        "$T/FnSpeak.app/Contents/MacOS/FnSpeakFreshCheck"
    defaults delete com.fnspeak.FnSpeak.freshcheck

`launch.txt` in the snapshot folder says which build it is, whether
onboarding was finished, and what a normal launch would open; the
`onboarding-*.png` files are the setup steps. `CFFIXED_USER_HOME` keeps the
log out of your own `~/Library/Logs`. The screen must be unlocked, or the
renders wait. Without the `migratedFromFnSpeak` line the copy brings over
this Mac's old FnSpeak settings (and reads its Keychain items), which is
not what a new user has.
