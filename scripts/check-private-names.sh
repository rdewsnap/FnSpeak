#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Fails if any name from a private list appears in tracked files (or, with
# --staged, in what is about to be committed). The list lives outside the repo
# so the names themselves are never published:
#   $FNSPEAK_PRIVATE_NAMES, or ~/.config/fnspeak/private-names.txt
# One name per line, case-insensitive; blank lines and # comments ignored.
# With no list present (CI, other people's clones) it does nothing.
set -euo pipefail

list="${FNSPEAK_PRIVATE_NAMES:-$HOME/.config/fnspeak/private-names.txt}"
[ -f "$list" ] || { echo "check-private-names: no list at $list, skipping"; exit 0; }

args=(-n -i -I -F)
[ "${1:-}" = "--staged" ] && args+=(--cached)

pats=()
while IFS= read -r line; do
    line="${line%%#*}"; line="$(printf '%s' "$line" | sed 's/[[:space:]]*$//')"
    [ -n "$line" ] && pats+=(-e "$line")
done < "$list"
[ ${#pats[@]} -gt 0 ] || exit 0

if hits=$(git grep "${args[@]}" "${pats[@]}" -- . ':!scripts/check-private-names.sh'); then
    echo "Private names found (list: $list):" >&2
    echo "$hits" >&2
    exit 1
fi
