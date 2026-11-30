#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Package FnSpeak.app into a drag-to-Applications disk image with hdiutil.
#
#   scripts/make-dmg.sh build/FnSpeak.app build/FnSpeak-0.1.0.dmg
set -euo pipefail

APP="${1:-}"
OUT="${2:-}"
if [[ -z "$APP" || -z "$OUT" || ! -d "$APP" ]]; then
    echo "usage: $0 <FnSpeak.app> <output.dmg>" >&2
    exit 2
fi

# Only the customer build is ever packaged or notarized: the developer build
# captures dictations. Bundles from before the flavour was recorded pass.
flavor="$(/usr/libexec/PlistBuddy -c 'Print :FnSpeakBuildFlavor' "$APP/Contents/Info.plist" 2>/dev/null || true)"
if [[ -n "$flavor" && "$flavor" != customer ]]; then
    echo "refusing: $APP is a $flavor build; build the customer one with scripts/build-mac.sh" >&2
    exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

ditto "$APP" "$STAGE/FnSpeak.app"
ln -s /Applications "$STAGE/Applications"

rm -f "$OUT"
hdiutil create -volname "FnSpeak" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$OUT" >/dev/null
echo "built $OUT"
