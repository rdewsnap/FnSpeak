# Word packs

A word pack is a list of names that speech-to-text tends to get wrong, with the ways it gets them wrong. Dictation corrects against it: "door dash" becomes DoorDash, "what's app" becomes WhatsApp, "youtube" becomes YouTube.

The same files are used by the Mac app (through the Rust core) and the iPhone app, so a name added here is fixed everywhere.

```
wordpacks/
  packs/phone-apps.json   apps and services people have on their phones
  tests/cases.json        test cases both implementations run
```

## Format

One pack per file, `packs/<id>.json`. JSON so both apps can read it without extra code and a diff shows exactly what changed. Entries are one per line for the same reason.

```json
{
  "format": 1,
  "id": "phone-apps",
  "title": "Phone apps",
  "description": "Apps and services people have on their phones.",
  "version": "2026.11.16",
  "locale": "en",
  "default_enabled": true,
  "sources": ["Where the list came from"],
  "entries": [
    {"term": "DoorDash", "sounds_like": ["door dash", "door-dash"], "category": "food", "fix_case": true, "hint": true},
    {"term": "Venmo", "sounds_like": ["ven mo"], "category": "payments", "hint": true},
    {"term": "Target", "category": "shopping"}
  ]
}
```

Pack fields:

| Field | | |
|---|---|---|
| `format` | required | Format version. Readers skip a pack whose format is newer than they know. |
| `id` | required | Lowercase letters, digits, hyphens. Same as the file name. |
| `title`, `version` | required | Shown in settings. Bump `version` when you edit the pack. |
| `description` | optional | One sentence, shown as help text. |
| `locale` | optional | Language the pack is for, e.g. `en`. |
| `platforms` | optional | `macos`, `ios`, `windows`. Missing or empty means everywhere. |
| `default_enabled` | optional | On until the user turns it off. Default `true`. |
| `sources` | optional | Where the data came from. Not used by the apps. |

Entry fields:

| Field | | |
|---|---|---|
| `term` | required | The written form. |
| `sounds_like` | optional | How speech-to-text writes it instead. Matched as whole words, ignoring case. |
| `category` | optional | Free text for grouping (`social`, `food`, `games`). |
| `fix_case` | optional | The term written in another case (`youtube`, `Youtube`) is fixed. Only for names that aren't ordinary words. |
| `hint` | optional | Worth telling a speech model about even when nothing on screen mentions it. Keep these to a few dozen per pack; each app trims the list to what its speech model takes. |

Readers ignore fields they don't know, so new optional fields can be added without breaking older app versions. Anything that would change what an existing field means, or a new kind of entry that old readers must not treat as a name (spoken commands, say), goes in a new top-level array or bumps `format`.

An entry with no `sounds_like` and no `fix_case` changes no text. It's still useful: it's a known name, used as a speech hint when it's on screen, and available to future features.

## Matching rules

These are the same in `crates/fnspeak-core/src/vocab/learn.rs` (`PhraseRules`, which also applies the corrections you teach the Mac by editing) and `apps/ios/App/WordPacks/WordPacks.swift`. `tests/cases.json` is the shared table of examples; both test suites run every case, so change the code on both sides together.

1. **Whole words, any case.** `sounds_like` matches whole words only, ignoring case, so "door dash" fixes "Door Dash" but nothing inside "doordasher". Curly and straight apostrophes are the same.
2. **Longest first.** At each word the longest matching phrase wins: "you tube music" is YouTube Music, not YouTube music.
3. **Spaces only.** A phrase's words must be separated by spaces in the transcript. "the door, dash over" is left alone.
4. **Punctuation and possessives stay.** Only the words are replaced. "(door dash)" → "(DoorDash)", "door dash's" → "DoorDash's".
5. **Not in addresses.** Words next to `@ # / \ . _ -` that make them part of an address, handle, path or hashtag are skipped: "youtube.com", "@doordash", "#tiktok", "youtube-dl".
6. **Casing fixes only where safe.** With `fix_case`, the term itself in the wrong case is corrected. It's never set on a term that is an ordinary word.
7. **The user wins.** A term in the user's own vocabulary with the same letters as a pack term is written the user's way ("Doordash" if that's how they spell it). A heard form that is itself one of the user's terms, or that the user has their own correction for, is left to them.
8. **Packs can be turned off, per platform.** See [Choosing packs](#choosing-packs).
9. **Running twice is harmless.** A term is never another entry's `sounds_like`, so fixed text doesn't change on a second pass. The iPhone applies packs to what the Mac sends back, and that has to be a no-op.

On the Mac, packs run after the rule-based filter and before the sound-alike matcher and the cleanup model, and again on the model's output. They're skipped in code editors and terminals, where `youtube` may be an identifier.

### Judgment calls in the phone-apps pack

Never rewrite something a person would actually say:

- App names that are ordinary words (Signal, Slack, Target, Square, Notes, Messages, Mail, Maps, Photos, Discord, Threads, Uber, Amazon) have no `sounds_like` and no `fix_case`. "we should uber it" stays lowercase.
- Mangled forms that are real phrases are left out: "linked in", "face time", "i message", "we chat", "one drive", "drop box", "be real", "offer up", "after pay", "robin hood", "spot if i", "then mo" (Venmo; "then Mo said" is a sentence), "fortnight", "lift" (Lyft).
- Single-word `sounds_like` must not be a dictionary word; the validation test checks this against the system word list on macOS.
- "tick tock" → TikTok is in. It's the most common way speech models write it, and the clock sound rarely comes up in dictation. Worth watching.

## Choosing packs

Whether a pack is on is chosen per platform (`macos`, `ios`, `windows`), not per device, and the choices follow the user's account. Think of it as a grid: a row per pack, a column per platform. Each cell is one of:

- **not applicable**, when the pack's `platforms` leave that platform out (shown as a dash);
- **chosen**, on or off, when someone ticked or unticked it on any device;
- **default**, the pack's `default_enabled`, when nobody has.

Every device keeps the whole grid, applies only its own column, and shows the other columns so you can change what your iPhone uses from your Mac. Signed in, Vocabulary shows the grid with this device's column marked ("This Mac", "This PC"). Signed out, only this device's column can take effect, so it shows that column alone as switches, as before, with a note that signing in lets you choose for each platform.

Syncing is last writer wins per cell. A choice carries the `updated_at` (Unix ms) of the device that made it; the newer one wins, and a tie keeps the server's. A device's new choice is always at least one millisecond newer than the one it replaces, so it sticks even when that device's clock is behind. The rules are in `crates/fnspeak-core/src/vocab/pack_choices.rs`; the server side is `crates/fnspeak-server/src/word_packs.rs`:

- `GET /v1/word-pack-choices` answers `{"choices": [{"pack_id": "phone-apps", "platform": "ios", "enabled": false, "updated_at": 1794924679237}]}`, every choice on the account.
- `POST /v1/word-pack-choices` with `{"choices": [...]}` (up to 300) stores each cell that's newer than the server's, and answers `{"results": [{"pack_id", "platform", "status": "applied" | "stale" | "rejected", "error"?}], "choices": [...]}` with every choice as it now is.

A device syncs on sign-in, with the rest of sync every minute, and right after a pack is ticked or unticked on it. When a synced change flips a pack in its own column it loads the packs again; no restart. The choices made on a device before this existed (one switch per pack) are brought into its own column once, dated 1 ms after the epoch so that any choice already in the account wins over them while an empty cell still gets them. The same happens to this device's column when it signs in to an account it hasn't synced with before, and the other columns are dropped then, so one account's choices never leak into another's.

The Mac and Windows keep the grid in `word-packs.json` (in Application Support on the Mac, the data folder on Windows).

## Speech hints

Pack names also go to the speech model so it's more likely to hear them right:

- **Mac:** pack names written exactly on screen (window title, URL, text before the cursor) join the user's own vocabulary in the 40-term prompt, after the user's on-screen terms. Hint terms aren't sent otherwise; the user's vocabulary is a better use of the prompt.
- **iPhone, on device:** names on screen, then the pack's `hint` terms, as `contextualStrings` (up to 100 in total).
- **iPhone, FnSpeak server and API key:** the same list, cut to what fits the server's limit of 40 terms and 500 characters ("Vocabulary: DoorDash, Venmo."). Sent as `vocabulary` in the server's context JSON, and as `prompt` to the OpenAI-compatible endpoint.
- **iPhone, My Mac:** the Mac uses its own vocabulary and packs.

## Adding a pack

1. Copy `packs/phone-apps.json` to `packs/<id>.json`, set `id`, `title`, `description`, `version`, and replace the entries.
2. Add a few cases for it to `tests/cases.json`, including sentences that must stay unchanged.
3. Run the checks:

   ```bash
   cargo test -p fnspeak-core --test wordpacks
   cd apps/ios && xcodegen generate && xcodebuild -project FnSpeak.xcodeproj -scheme FnSpeak \
     -destination 'platform=iOS Simulator,name=iPhone 16' test
   ```

The Rust test fails on duplicate terms, a `sounds_like` that points at two terms or at another entry's term, a `sounds_like` that is just the term (use `fix_case`), a single-word `sounds_like` that is an everyday word, `fix_case` on an everyday word, and the same phrase meaning different things in two packs.

New packs are picked up automatically: `scripts/build-mac.sh` copies every file in `packs/` into the Mac app, and the iPhone project bundles the whole folder.

## Where the phone-apps list came from

The App Store's top free and top paid charts for the US, UK, Canada and Australia (Apple's public RSS feed, November 2026), Apple's list of the most downloaded iPhone apps and games of 2025, and Apple's and Google's own apps. The `sounds_like` forms are written by hand from how speech models split and respell these names.
