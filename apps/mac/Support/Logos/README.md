# Third-party logos

Everything in this folder except this README is someone else's trademark.
These files are **not** covered by the AGPL that covers the rest of FnSpeak,
and the AGPL grants no rights to them. They are here only so the Mac app can
show which service a calendar or a call belongs to. See
[THIRD-PARTY-MARKS.md](../../../../THIRD-PARTY-MARKS.md).

`scripts/build-mac.sh` copies the PNGs here into `FnSpeak.app/Contents/Resources`.
Nothing else uses this folder: not the iPhone app, not the Windows app, not
the website.

## Forks

Delete this folder if you don't have the owners' permission to ship their
logos. The app still builds and works without it: calendar cards fall back to
a calendar symbol, and calls fall back to the call app's own icon from the
Mac it runs on, or a plain camera symbol.

## What's here

| File | Mark of | Where it came from |
| --- | --- | --- |
| `google-calendar.png` | Google LLC | Added 2026-11-12 (commit 3e1a887). Source and terms not recorded. |
| `outlook.png` | Microsoft Corporation | Added 2026-11-12 (commit 3e1a887). Source and terms not recorded. |

## Call service logos

The meeting UI looks for these files and uses one when it is present
(`ServiceLogo.swift`):

| Service | File |
| --- | --- |
| Zoom | `service-zoom.png` |
| Google Meet | `service-google-meet.png` |
| Microsoft Teams | `service-teams.png` |
| Webex | `service-webex.png` |
| FaceTime | `service-facetime.png` |

None of them ships yet. On 2026-11-29 each company's own brand pages were
checked, and each one asks for a written licence, a formal partnership or
explicit permission before its logo is used in another product. Add a file
only once that permission is in writing, record it in the table above (source
URL, date, SHA-256, and the permission), and use the file unmodified apart
from scaling. 128 × 128 px or larger covers every place the app draws one at
Retina resolution.
