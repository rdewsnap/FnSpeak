#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Build FnSpeak.app: Rust core → UniFFI Swift bindings → Swift app → bundle.
#
#   scripts/build-mac.sh                  # release build into build/FnSpeak.app
#   scripts/build-mac.sh --skip-bundle    # stop after `swift build` (what CI uses)
#   scripts/build-mac.sh --features ""    # no speech engines: fast, enough to type-check the app
#   LLAMA_SERVER=/path/to/llama-server scripts/build-mac.sh
#                                         # also bundle a self-contained llama-server
#   FNSPEAK_BUILD=developer scripts/build-mac.sh
#                                         # the owner's build, which captures dictations
#   FNSPEAK_BUILD=tester scripts/build-mac.sh
#                                         # a tester's build: customer app plus capture
#                                         # and Report a Problem
#   scripts/build-mac.sh --test           # build, then run `swift test` for this flavour
#
# Environment:
#   FNSPEAK_BUILD  customer (default), developer or tester; see
#              docs/build-flavors.md. The customer build has no capture code
#              compiled in at all; the developer build adds the `capture`
#              cargo feature and the FNSPEAK_CAPTURE Swift condition; the
#              tester build adds both plus FNSPEAK_TESTER.
#              The flavour is written to Info.plist as FnSpeakBuildFlavor and
#              checked against the binary after every build.
#   FEATURES   same as --features (default "mac": Whisper + Parakeet + Metal)
#   LLAMA_SERVER  llama-server to bundle, which runs local cleanup (default
#              build/llama-server if it's there). Developer and tester builds
#              stop without one; "none" builds them without it on purpose.
#   SIGN_ID    codesign identity (default "-", ad-hoc)
#   OUT_DIR    where FnSpeak.app is written (default build/, or
#              build-developer/ or build-tester/ for those builds)
#   FNSPEAK_ICON_COMPOSER  1 to also compile Support/Icon/AppIcon.icon into
#              Assets.car (needs Xcode 26; see apps/mac/Support/Icon/ICON-COMPOSER.md)
#
# A signed, notarized tester DMG (needs a Developer ID certificate and
# notary login; notarizing uploads the app to Apple):
#   LLAMA_SERVER=build/llama-server FNSPEAK_BUILD=tester scripts/build-mac.sh
#   scripts/notarize.sh build-tester/FnSpeak.app
#   scripts/make-dmg.sh build-tester/FnSpeak.app build-tester/FnSpeak-Tester.dmg
#   scripts/notarize.sh build-tester/FnSpeak-Tester.dmg
# What each flavour includes is in docs/build-flavors.md.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_SRC="$ROOT/apps/mac"
LIBS="$APP_SRC/.rust-libs"
OUT_DIR_SET="${OUT_DIR:-}"
FEATURES="${FEATURES-mac}"
FNSPEAK_BUILD="${FNSPEAK_BUILD:-customer}"
SKIP_BUNDLE=0
RUN_TESTS=0
export PATH="$HOME/.cargo/bin:$PATH"

usage() { sed -n '5,43p' "$0" | sed 's/^# \{0,1\}//'; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --skip-bundle) SKIP_BUNDLE=1 ;;
        --test) RUN_TESTS=1; SKIP_BUNDLE=1 ;;
        --features) FEATURES="${2?--features needs a value}"; shift ;;
        --features=*) FEATURES="${1#--features=}" ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

# The developer and tester builds add capture to the Rust core and the
# Swift app; the tester build also compiles in Report a Problem. Each builds
# Swift in a folder of its own so the flavours don't keep rebuilding each
# other.
SWIFT_ARGS=()
case "$FNSPEAK_BUILD" in
    customer) ;;
    developer)
        FEATURES="${FEATURES:+$FEATURES,}capture"
        SWIFT_ARGS=(--scratch-path "$APP_SRC/.build-developer" -Xswiftc -DFNSPEAK_CAPTURE)
        ;;
    tester)
        FEATURES="${FEATURES:+$FEATURES,}capture"
        SWIFT_ARGS=(--scratch-path "$APP_SRC/.build-tester" -Xswiftc -DFNSPEAK_CAPTURE -Xswiftc -DFNSPEAK_TESTER)
        ;;
    *) echo "FNSPEAK_BUILD must be customer, developer or tester, not '$FNSPEAK_BUILD'" >&2; exit 2 ;;
esac
# The developer and tester builds go to folders of their own, so neither
# can be picked up in place of the customer one.
if [[ -n "$OUT_DIR_SET" ]]; then
    OUT_DIR="$OUT_DIR_SET"
elif [[ "$FNSPEAK_BUILD" == developer ]]; then
    OUT_DIR="$ROOT/build-developer"
elif [[ "$FNSPEAK_BUILD" == tester ]]; then
    OUT_DIR="$ROOT/build-tester"
else
    OUT_DIR="$ROOT/build"
fi
OUT="$OUT_DIR/FnSpeak.app"

# Without llama-server the app has no local cleanup and falls back to the
# filter. Checked before anything compiles.
LLAMA_SERVER="${LLAMA_SERVER:-}"
if [[ "$LLAMA_SERVER" == none ]]; then
    LLAMA_SERVER=""
elif [[ "$SKIP_BUNDLE" == 0 ]]; then
    if [[ -z "$LLAMA_SERVER" && -x "$ROOT/build/llama-server" ]]; then LLAMA_SERVER="$ROOT/build/llama-server"; fi
    if [[ -n "$LLAMA_SERVER" && ! -x "$LLAMA_SERVER" ]]; then
        echo "no llama-server at $LLAMA_SERVER; run scripts/build-llama-server.sh" >&2
        exit 1
    elif [[ -z "$LLAMA_SERVER" && "$FNSPEAK_BUILD" != customer ]]; then
        echo "no llama-server, so this $FNSPEAK_BUILD build would have no local cleanup; run scripts/build-llama-server.sh, or set LLAMA_SERVER=none" >&2
        exit 1
    elif [[ -z "$LLAMA_SERVER" ]]; then
        echo "warning: no llama-server, so this build has no local cleanup; run scripts/build-llama-server.sh" >&2
    fi
fi

FEATURE_ARGS=()
[[ -n "$FEATURES" ]] && FEATURE_ARGS=(--features "$FEATURES")

build_rust() {
    echo "==> Building Rust core (features: ${FEATURES:-none})"
    # The speech library's build script copies its dylibs into target/release/deps
    # and fails if that folder isn't there. Cargo used to make it first; since
    # Rust 1.100 it doesn't, so make it here.
    mkdir -p "$ROOT/target/release/deps"
    cargo build --release -p fnspeak-ffi ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --manifest-path "$ROOT/Cargo.toml"

    rm -rf "$LIBS" && mkdir -p "$LIBS"
    cp "$ROOT/target/release/libfnspeak_ffi.dylib" "$LIBS/"
    # The speech engine dylibs only exist when the parakeet feature is on.
    for lib in "$ROOT"/target/release/libsherpa-onnx-c-api.dylib "$ROOT"/target/release/libonnxruntime*.dylib; do
        if [[ -e "$lib" ]]; then cp "$lib" "$LIBS/"; fi
    done
    install_name_tool -id @rpath/libfnspeak_ffi.dylib "$LIBS/libfnspeak_ffi.dylib"
}

generate_settings() {
    # The version and other release settings, from Cargo.toml (see
    # scripts/app-settings.sh), compiled into the app so `swift test` sees
    # them too.
    echo "==> Writing build settings"
    local version site_base cloud_api_base
    version="$("$ROOT/scripts/app-settings.sh" version)"
    site_base="$("$ROOT/scripts/app-settings.sh" site-base)"
    cloud_api_base="$("$ROOT/scripts/app-settings.sh" cloud-api-base)"
    mkdir -p "$APP_SRC/Sources/FnSpeak/Generated"
    cat > "$APP_SRC/Sources/FnSpeak/Generated/BuildSettings.swift" <<SWIFT
// Written by scripts/build-mac.sh from Cargo.toml. Don't edit: change
// Cargo.toml and rebuild.
enum BuildSettings {
    static let version = "$version"
    static let siteBase = "$site_base"
    static let cloudAPIBase = "$cloud_api_base"
}
SWIFT
}

generate_bindings() {
    echo "==> Generating Swift bindings"
    local gen
    gen="$(mktemp -d)"
    cargo run --quiet --release -p fnspeak-ffi ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --bin uniffi-bindgen --manifest-path "$ROOT/Cargo.toml" -- \
        generate --library "$LIBS/libfnspeak_ffi.dylib" --language swift --out-dir "$gen"
    mkdir -p "$APP_SRC/Sources/FnSpeak/Generated" "$APP_SRC/Sources/fnspeak_ffiFFI"
    mv "$gen/fnspeak_ffi.swift" "$APP_SRC/Sources/FnSpeak/Generated/"
    mv "$gen/fnspeak_ffiFFI.h" "$APP_SRC/Sources/fnspeak_ffiFFI/"
    mv "$gen/fnspeak_ffiFFI.modulemap" "$APP_SRC/Sources/fnspeak_ffiFFI/module.modulemap"
    rm -rf "$gen"
}

build_swift() {
    echo "==> Building Swift app ($FNSPEAK_BUILD build)"
    swift build -c release --package-path "$APP_SRC" ${SWIFT_ARGS[@]+"${SWIFT_ARGS[@]}"}
}

swift_bin() {
    echo "$(swift build -c release --package-path "$APP_SRC" ${SWIFT_ARGS[@]+"${SWIFT_ARGS[@]}"} --show-bin-path)/FnSpeak"
}

check_flavor() {
    echo "==> Checking the binary is a $FNSPEAK_BUILD build"
    "$ROOT/scripts/check-build-flavor.sh" "$FNSPEAK_BUILD" "$(swift_bin)" "$LIBS/libfnspeak_ffi.dylib"
}

run_tests() {
    echo "==> Running Swift tests ($FNSPEAK_BUILD build)"
    swift test --package-path "$APP_SRC" ${SWIFT_ARGS[@]+"${SWIFT_ARGS[@]}"}
}

assemble_bundle() {
    local bin
    bin="$(swift_bin)"

    echo "==> Assembling $OUT"
    rm -rf "$OUT"
    mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Frameworks" "$OUT/Contents/Resources"
    cp "$bin" "$OUT/Contents/MacOS/FnSpeak"
    cargo build --release -p fnspeak-mcp --manifest-path "$ROOT/Cargo.toml"
    cp "$ROOT/target/release/fnspeak-mcp" "$OUT/Contents/MacOS/fnspeak-mcp"
    cp "$APP_SRC/Support/Info.plist" "$OUT/Contents/Info.plist"
    # The version, from Cargo.toml. macOS wants plain numbers in both keys,
    # so a pre-release such as 1.0.0-beta.1 goes in as 1.0.0; the app shows
    # the full version from BuildSettings.swift.
    local bundle_version
    bundle_version="$("$ROOT/scripts/app-settings.sh" bundle-version)"
    /usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $bundle_version" "$OUT/Contents/Info.plist"
    /usr/libexec/PlistBuddy -c "Add :CFBundleVersion string $bundle_version" "$OUT/Contents/Info.plist"
    # Which flavour this is, and the commit, for About and the captures.
    /usr/libexec/PlistBuddy -c "Add :FnSpeakBuildFlavor string $FNSPEAK_BUILD" "$OUT/Contents/Info.plist"
    /usr/libexec/PlistBuddy -c "Add :FnSpeakCommit string $(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)" "$OUT/Contents/Info.plist"
    # Developer and tester builds keep each dictation's audio, so their
    # microphone prompt has to say so.
    if [[ "$FNSPEAK_BUILD" != "customer" ]]; then
        plutil -replace NSMicrophoneUsageDescription -string "FnSpeak uses the microphone while you hold the Fn key to turn your speech into text, and to transcribe meetings you choose to record. This $FNSPEAK_BUILD build also saves each dictation's audio on your Mac. If you choose FnSpeak Cloud, dictation audio is sent to FnSpeak's servers too." "$OUT/Contents/Info.plist"
    fi
    cp "$APP_SRC/Support/AppIcon.icns" "$OUT/Contents/Resources/AppIcon.icns"
    # Opt-in Liquid Glass icon for macOS 26: compile the Icon Composer file
    # into Assets.car and point CFBundleIconName at it. Needs Xcode 26's actool;
    # older Xcode skips it and the icns above is the only icon. Once set,
    # Assets.car wins on every macOS version, so look at it on 15 as well.
    if [[ "${FNSPEAK_ICON_COMPOSER:-0}" == 1 ]]; then
        local actool_major
        actool_major="$(xcrun actool --version --output-format human-readable-text 2>/dev/null \
            | awk '/short-bundle-version/ {split($2, v, "."); print v[1]}')"
        if [[ "${actool_major:-0}" -ge 26 ]]; then
            local icon_work
            icon_work="$(mktemp -d)"
            cp -R "$APP_SRC/Support/Icon/AppIcon.icon" "$icon_work/"
            xcrun actool "$icon_work/AppIcon.icon" --compile "$icon_work" \
                --app-icon AppIcon --include-all-app-icons \
                --platform macosx --target-device mac --minimum-deployment-target 14.0 \
                --enable-on-demand-resources NO --development-region en \
                --output-partial-info-plist "$icon_work/partial.plist" \
                --output-format human-readable-text --warnings --errors
            cp "$icon_work/Assets.car" "$OUT/Contents/Resources/Assets.car"
            /usr/libexec/PlistBuddy -c "Add :CFBundleIconName string AppIcon" "$OUT/Contents/Info.plist"
            rm -rf "$icon_work"
        else
            echo "warning: FNSPEAK_ICON_COMPOSER=1 needs Xcode 26 (actool ${actool_major:-missing}); shipping the icns only" >&2
        fi
    fi
    # Other companies' logos; a fork may drop the folder (see its README).
    if compgen -G "$APP_SRC/Support/Logos/*.png" >/dev/null; then cp "$APP_SRC"/Support/Logos/*.png "$OUT/Contents/Resources/"; fi
    cp "$LIBS"/*.dylib "$OUT/Contents/Frameworks/"
    # Shared with the iPhone app; see wordpacks/README.md.
    mkdir -p "$OUT/Contents/Resources/wordpacks"
    cp "$ROOT"/wordpacks/packs/*.json "$OUT/Contents/Resources/wordpacks/"
    if [[ -n "$LLAMA_SERVER" ]]; then
        cp "$LLAMA_SERVER" "$OUT/Contents/Resources/llama-server"
    fi
    # The licences of everything compiled in; the About tab opens this file.
    python3 "$ROOT/scripts/third-party-notices.py" --out "$OUT/Contents/Resources/THIRD-PARTY-NOTICES.txt"
}

sign_bundle() {
    # Ad-hoc signature for local use. scripts/notarize.sh re-signs with a
    # Developer ID for releases.
    local sign_id="${SIGN_ID:--}"
    for lib in "$OUT"/Contents/Frameworks/*.dylib; do
        codesign --force --sign "$sign_id" "$lib"
    done
    if [[ -f "$OUT/Contents/Resources/llama-server" ]]; then
        codesign --force --sign "$sign_id" "$OUT/Contents/Resources/llama-server"
    fi
    codesign --force --sign "$sign_id" "$OUT/Contents/MacOS/fnspeak-mcp"
    codesign --force --sign "$sign_id" --entitlements "$APP_SRC/Support/FnSpeak.entitlements" "$OUT"
}

generate_settings
build_rust
generate_bindings
build_swift
check_flavor

if [[ "$RUN_TESTS" == 1 ]]; then
    run_tests
fi

if [[ "$SKIP_BUNDLE" == 1 ]]; then
    echo "==> Done (bundle skipped)"
    exit 0
fi

assemble_bundle
sign_bundle
echo "==> Done: $OUT"
