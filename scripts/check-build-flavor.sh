#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Check that a built FnSpeak binary is the flavour it claims to be: a
# customer build must have no capture code in it at all, a developer build
# must have it, and a tester build must have it plus Report a Problem, which
# the other two must not have. Run by scripts/build-mac.sh after every build.
#
#   scripts/check-build-flavor.sh customer  <FnSpeak binary> <libfnspeak_ffi.dylib>
#   scripts/check-build-flavor.sh developer <FnSpeak binary> <libfnspeak_ffi.dylib>
#   scripts/check-build-flavor.sh tester    <FnSpeak binary> <libfnspeak_ffi.dylib>
set -euo pipefail

FLAVOR="${1:-}"
BIN="${2:-}"
LIB="${3:-}"
if [[ -z "$FLAVOR" || ! -f "$BIN" || ! -f "$LIB" ]]; then
    echo "usage: $0 <customer|developer|tester> <FnSpeak binary> <libfnspeak_ffi.dylib>" >&2
    exit 2
fi

# Swift: anything the app itself defines whose name starts with Capture or
# capture (the Capture/ folder's types and the generated captureReset and
# friends). Mangled names put the module and the name's length first:
# $s7FnSpeak12CaptureStoreC... Methods merely called capture() inside other
# types don't match, and nor do Apple's AVCapture symbols, which aren't the
# app's own.
swift_hits="$(nm -U "$BIN" | grep -cE '7FnSpeak[0-9]+[Cc]apture' || true)"
# Rust: the capture module and the functions it exports to Swift.
rust_hits="$(nm -U "$LIB" | grep -cE 'fnspeak_ffi7capture|func_capture_' || true)"
# Strings only the capture code uses, in case some of it were inlined into a
# caller and left no symbol of its own.
# (Not .metadata_never_index: the folder of dictations waiting to be tried
# again uses it too, in every build.)
MARKERS='capture\.paused|capture\.excludedApps|com\.fnspeak\.capture|index\.jsonl'
string_hits="$(strings -a "$BIN" | grep -cE "$MARKERS" || true)"
# The tester build's problem report: its types, and the heading of the
# README it writes into every report.
report_hits="$(nm -U "$BIN" | grep -cE '7FnSpeak[0-9]+ProblemReport' || true)"
report_string_hits="$(strings -a "$BIN" | grep -cE 'FnSpeak problem report' || true)"
# A developer's test run: the WAV files that stand in for the microphone
# (TestAudioInput, and DevTools' self-test) and the driver a script works
# the app through (TestDriver). Developer build only.
# Each hook marker on its own, so one hook can't stand in for another:
# the developer build needs every one, the others none. FNSPEAK_DRIVER is
# short enough that Swift keeps it inside the code, where strings(1) can't
# see it, so the driver is found by its log line instead.
bin_symbols="$(nm -U "$BIN")"
bin_strings="$(strings -a "$BIN")"
hooks_present=()
hooks_missing=()
for marker in 7FnSpeak14TestAudioInput 7FnSpeak10TestDriver; do
    if grep -qF "$marker" <<<"$bin_symbols"; then hooks_present+=("$marker"); else hooks_missing+=("$marker"); fi
done
for marker in FNSPEAK_TEST_AUDIO FNSPEAK_SELFTEST "Test driver: reading commands"; do
    if grep -qF "$marker" <<<"$bin_strings"; then hooks_present+=("$marker"); else hooks_missing+=("$marker"); fi
done

case "$FLAVOR" in
    customer)
        if [[ "$swift_hits" != 0 || "$rust_hits" != 0 || "$string_hits" != 0 ]]; then
            echo "customer build has capture code in it: $swift_hits Swift and $rust_hits Rust symbols, $string_hits capture strings" >&2
            nm -U "$BIN" | grep -E '7FnSpeak[0-9]+[Cc]apture' | head -5 >&2 || true
            nm -U "$LIB" | grep -E 'fnspeak_ffi7capture|func_capture_' | head -5 >&2 || true
            exit 1
        fi
        if [[ "$report_hits" != 0 || "$report_string_hits" != 0 ]]; then
            echo "customer build has the tester's problem report in it: $report_hits symbols, $report_string_hits strings" >&2
            exit 1
        fi
        if [[ ${#hooks_present[@]} != 0 ]]; then
            echo "customer build has the test hooks in it: ${hooks_present[*]}" >&2
            exit 1
        fi
        echo "customer build: no capture, problem report or test hook symbols or strings"
        ;;
    developer)
        if [[ "$swift_hits" == 0 || "$rust_hits" == 0 || "$string_hits" == 0 ]]; then
            echo "developer build is missing its capture code: $swift_hits Swift and $rust_hits Rust symbols" >&2
            exit 1
        fi
        if [[ "$report_hits" != 0 || "$report_string_hits" != 0 ]]; then
            echo "developer build has the tester's problem report in it: $report_hits symbols, $report_string_hits strings" >&2
            exit 1
        fi
        if [[ ${#hooks_missing[@]} != 0 ]]; then
            echo "developer build is missing test hook markers: ${hooks_missing[*]}" >&2
            exit 1
        fi
        echo "developer build: $swift_hits Swift and $rust_hits Rust capture symbols, $string_hits capture strings"
        ;;
    tester)
        if [[ "$swift_hits" == 0 || "$rust_hits" == 0 || "$string_hits" == 0 ]]; then
            echo "tester build is missing its capture code: $swift_hits Swift and $rust_hits Rust symbols" >&2
            exit 1
        fi
        if [[ "$report_hits" == 0 || "$report_string_hits" == 0 ]]; then
            echo "tester build is missing its problem report: $report_hits symbols, $report_string_hits strings" >&2
            exit 1
        fi
        if [[ ${#hooks_present[@]} != 0 ]]; then
            echo "tester build has the test hooks in it: ${hooks_present[*]}" >&2
            exit 1
        fi
        echo "tester build: $swift_hits Swift and $rust_hits Rust capture symbols, $string_hits capture strings, $report_hits problem report symbols"
        ;;
    *)
        echo "flavour must be customer, developer or tester, not '$FLAVOR'" >&2
        exit 2
        ;;
esac
