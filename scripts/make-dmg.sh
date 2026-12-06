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
#
# The image opens as a fixed-size Finder window: FnSpeak on the left, the
# Applications folder on the right, and a light radial-gradient FnSpeak-style
# background with an arrow and "Drag FnSpeak to Applications"
# (assets/dmg-background.tiff, made by scripts/dmg-background.swift). Laying the window out drives Finder
# with AppleScript, so it needs a logged-in desktop session and, the first
# time, Automation permission for the terminal. Without those the script
# still writes a working plain image (app plus Applications link) and warns.
# FNSPEAK_DMG_PLAIN=1 skips the window step on purpose.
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

HERE="$(cd "$(dirname "$0")" && pwd)"
BACKGROUND="$HERE/../assets/dmg-background.tiff"
ICON="$HERE/../apps/mac/Support/AppIcon.icns"

# Window geometry, in points. The background image is 660x400 and the icon
# positions match the arrow in scripts/dmg-background.swift. The window is a
# little taller than the picture to make room for the title bar.
WIN_LEFT=200
WIN_TOP=120
WIN_W=660
WIN_H=400
TITLEBAR=28
APP_X=170
APP_Y=175
APPS_X=490
APPS_Y=175
# Far enough down that a 128-point icon starts below the window.
HIDDEN_Y=$((WIN_H + 100))

WORK="$(mktemp -d)"
RW="$WORK/rw.dmg"
MOUNT=""
cleanup() {
    if [[ -n "$MOUNT" && -d "$MOUNT" ]]; then
        hdiutil detach "$MOUNT" -force >/dev/null 2>&1 || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

# A leftover mount of the same volume name would make hdiutil and Finder use
# "FnSpeak 1" instead, so detach it first.
if [[ -d "/Volumes/$VOLUME" ]]; then
    echo "detaching stale /Volumes/$VOLUME"
    hdiutil detach "/Volumes/$VOLUME" -force >/dev/null 2>&1 || true
    sleep 1
    if [[ -d "/Volumes/$VOLUME" ]]; then
        echo "cannot detach /Volumes/$VOLUME; eject it and run again" >&2
        exit 1
    fi
fi

# Read-write image with room to spare for Finder's .DS_Store and the icon.
app_kb="$(du -sk "$APP" | cut -f1)"
size_mb=$(( app_kb / 1024 + 40 ))
hdiutil create -size "${size_mb}m" -fs HFS+ -volname "$VOLUME" -ov "$RW" >/dev/null
MOUNT="$(hdiutil attach "$RW" -noverify -noautoopen | awk -F'\t' '/\/Volumes\//{print $NF}' | tail -1)"
if [[ -z "$MOUNT" || ! -d "$MOUNT" ]]; then
    MOUNT=""
    echo "could not mount the working image" >&2
    exit 1
fi

# Keep the volume's event log off; the folder itself is removed before detach.
mkdir -p "$MOUNT/.fseventsd"
touch "$MOUNT/.fseventsd/no_log"

ditto "$APP" "$MOUNT/FnSpeak.app"
ln -s /Applications "$MOUNT/Applications"

# Window furniture. Each piece is optional: a plain image is still a good one.
have_background=0
if [[ -f "$BACKGROUND" ]]; then
    mkdir "$MOUNT/.background"
    cp "$BACKGROUND" "$MOUNT/.background/background.tiff"
    have_background=1
else
    echo "warning: $BACKGROUND is missing, so the window has no background (regenerate it with scripts/dmg-background.swift)" >&2
fi

set_volume_icon() {
    [[ -f "$ICON" ]] || return 0
    cp "$ICON" "$MOUNT/.VolumeIcon.icns"
    if command -v SetFile >/dev/null 2>&1; then
        SetFile -a C "$MOUNT" || echo "warning: could not flag the volume icon" >&2
    else
        echo "note: SetFile not found (install the Xcode command line tools); the volume has no custom icon" >&2
    fi
}
set_volume_icon

# Writes the AppleScript to a file, so osascript can be started directly and
# its own pid watched (a function in the background would make a subshell
# whose child is osascript, and killing the subshell leaves osascript behind).
write_layout_script() {
    local name="${MOUNT##*/}"
    cat >"$WORK/layout.applescript" <<OSA
tell application "Finder"
    tell disk "$name"
        open
        delay 1
        set current view of container window to icon view
        set toolbar visible of container window to false
        set statusbar visible of container window to false
        set the bounds of container window to {$WIN_LEFT, $WIN_TOP, $((WIN_LEFT + WIN_W)), $((WIN_TOP + WIN_H + TITLEBAR))}
        set viewOptions to the icon view options of container window
        set arrangement of viewOptions to not arranged
        set icon size of viewOptions to 128
        set text size of viewOptions to 13
        set background picture of viewOptions to file ".background:background.tiff"
        set position of item "FnSpeak.app" of container window to {$APP_X, $APP_Y}
        set position of item "Applications" of container window to {$APPS_X, $APPS_Y}
        -- For anyone with hidden files showing (Cmd+Shift+.): in a row below
        -- the picture, where they cover nothing and take a scroll to reach.
        set hiddenX to $APP_X
        repeat with hiddenName in {".background", ".VolumeIcon.icns", ".fseventsd"}
            try
                set position of item hiddenName of container window to {hiddenX, $HIDDEN_Y}
                set hiddenX to hiddenX + 160
            end try
        end repeat
        update without registering applications
        delay 3
        close
    end tell
end tell
OSA
}

layout_ok=0
if [[ "${FNSPEAK_DMG_PLAIN:-}" == "1" ]]; then
    echo "note: FNSPEAK_DMG_PLAIN=1, skipping the window layout"
elif [[ $have_background -eq 0 ]]; then
    echo "warning: skipping the window layout without a background" >&2
else
    # osascript can sit forever behind an Automation permission prompt or with
    # no desktop session, so give it a deadline.
    write_layout_script
    "${FNSPEAK_OSASCRIPT:-/usr/bin/osascript}" "$WORK/layout.applescript" >"$WORK/osa.log" 2>&1 &
    osa_pid=$!
    # Kills osascript itself: TERM, then KILL if it lingers behind a prompt.
    ( sleep 90; kill "$osa_pid" 2>/dev/null; sleep 2; kill -9 "$osa_pid" 2>/dev/null ) >/dev/null 2>&1 &
    watchdog=$!
    if wait "$osa_pid" 2>/dev/null; then
        layout_ok=1
    fi
    kill "$watchdog" 2>/dev/null || true
    wait "$watchdog" 2>/dev/null || true
    if [[ $layout_ok -eq 1 ]]; then
        # Finder writes .DS_Store a moment after the script returns.
        for _ in $(seq 1 30); do
            [[ -s "$MOUNT/.DS_Store" ]] && break
            sleep 0.5
        done
        if [[ ! -s "$MOUNT/.DS_Store" ]]; then
            layout_ok=0
        fi
    fi
    if [[ $layout_ok -eq 0 ]]; then
        echo "warning: could not lay out the disk image window (Finder needs a logged-in desktop session and Automation permission for this terminal). Making a plain image: it works, but opens as a bare folder." >&2
        sed 's/^/    osascript: /' "$WORK/osa.log" >&2 || true
    fi
fi

# Finder takes the icon file away while it lays the window out, so put it
# back. Where it sits in the window is already saved.
[[ -f "$MOUNT/.VolumeIcon.icns" ]] || set_volume_icon

# Drop the event log folder macOS made while the volume was open; it is
# visible to anyone showing hidden files and the layout does not need it.
rm -rf "$MOUNT/.fseventsd"
sync
detached=0
for _ in 1 2 3 4 5; do
    if hdiutil detach "$MOUNT" >/dev/null 2>&1; then detached=1; break; fi
    sleep 2
done
if [[ $detached -eq 0 ]]; then
    hdiutil detach "$MOUNT" -force >/dev/null
fi
MOUNT=""

rm -f "$OUT"
hdiutil convert "$RW" -format UDZO -imagekey zlib-level=9 -ov -o "$OUT" >/dev/null
if [[ $layout_ok -eq 1 ]]; then
    echo "built $OUT (designed window)"
else
    echo "built $OUT (plain window)"
fi
