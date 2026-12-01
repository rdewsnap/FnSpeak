#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Package FnSpeak.app into a drag-to-Applications disk image with hdiutil.
#
#   scripts/make-dmg.sh build/FnSpeak.app build/FnSpeak-0.1.0.dmg
#   scripts/make-dmg.sh build-tester/FnSpeak.app build-tester/FnSpeak-Tester-0.1.0.dmg
#
# A tester build's image must have "Tester" in its file name, and its volume
# is called "FnSpeak Tester", so it can't be mistaken for a release.
set -euo pipefail

APP="${1:-}"
OUT="${2:-}"
if [[ -z "$APP" || -z "$OUT" || ! -d "$APP" ]]; then
    echo "usage: $0 <FnSpeak.app> <output.dmg>" >&2
    exit 2
fi

# Only the customer and tester builds are ever packaged: the developer build
# captures the owner's dictations. Bundles from before the flavour was
# recorded pass as customer builds.
flavor="$(/usr/libexec/PlistBuddy -c 'Print :FnSpeakBuildFlavor' "$APP/Contents/Info.plist" 2>/dev/null || true)"
VOLUME="FnSpeak"
case "${flavor:-customer}" in
    customer)
        if [[ "$(basename "$OUT")" == *[Tt]ester* ]]; then
            echo "refusing: $APP is the customer build, but $(basename "$OUT") says tester; build the tester one with FNSPEAK_BUILD=tester" >&2
            exit 1
        fi
        ;;
    tester)
        if [[ "$(basename "$OUT")" != *Tester* ]]; then
            echo "refusing: $APP is a tester build; name the image so it says so, e.g. FnSpeak-Tester-<version>.dmg" >&2
            exit 1
        fi
        VOLUME="FnSpeak Tester"
        ;;
    *)
        echo "refusing: $APP is a $flavor build; build the customer one with scripts/build-mac.sh" >&2
        exit 1
        ;;
esac

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

ditto "$APP" "$STAGE/FnSpeak.app"
ln -s /Applications "$STAGE/Applications"

rm -f "$OUT"
hdiutil create -volname "$VOLUME" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$OUT" >/dev/null
echo "built $OUT"
