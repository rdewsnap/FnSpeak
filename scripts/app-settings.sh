#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Prints one of the app's release settings. They are all set in Cargo.toml,
# so each is a one-line change there:
#
#   scripts/app-settings.sh version         # [workspace.package] version, e.g. 1.0.0-beta.1
#   scripts/app-settings.sh bundle-version  # its numeric part, e.g. 1.0.0, for
#                                           # CFBundleShortVersionString and CFBundleVersion
#   scripts/app-settings.sh site-base       # [workspace.metadata.fnspeak] site_base
#   scripts/app-settings.sh cloud-api-base  # [workspace.metadata.fnspeak] cloud_api_base
#
# scripts/build-mac.sh writes them into the app (Info.plist and
# Generated/BuildSettings.swift); the release scripts read them from here.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CARGO_TOML="$ROOT/Cargo.toml"

# The value of `key = "..."` inside one [section] of Cargo.toml.
read_toml() {
    local section="$1" key="$2"
    sed -n "/^\[$section\]/,/^\[/{s/^$key = \"\(.*\)\"/\1/p;}" "$CARGO_TOML" | head -1
}

version() {
    local v
    v="$(read_toml workspace.package version)"
    if [[ ! "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
        echo "app-settings: Cargo.toml's workspace version '$v' isn't X.Y.Z or X.Y.Z-pre" >&2
        exit 1
    fi
    echo "$v"
}

# A URL setting: https, no trailing slash.
url() {
    local v
    v="$(read_toml workspace.metadata.fnspeak "$1")"
    if [[ ! "$v" =~ ^https://[A-Za-z0-9.-]+(:[0-9]+)?(/[^\"[:space:]]*[^/\"[:space:]])?$ ]]; then
        echo "app-settings: Cargo.toml's $1 '$v' isn't an https URL without a trailing slash" >&2
        exit 1
    fi
    echo "$v"
}

case "${1:-}" in
    version) version ;;
    bundle-version) v="$(version)"; echo "${v%%-*}" ;;
    site-base) url site_base ;;
    cloud-api-base) url cloud_api_base ;;
    *) sed -n '5,15p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2 ;;
esac
