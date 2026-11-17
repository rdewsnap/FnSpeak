#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# More clips for fnspeak-bench than the 11 that ship in bench/, with no hand work.
#
#   scripts/bench-data.sh librispeech [N]   real voices: N clips (default 500) from LibriSpeech test-clean
#   scripts/bench-data.sh tts [voice ...]   bench/tts.jsonl spoken by every voice named (default: six macOS voices)
#   scripts/bench-data.sh run <set>         score a set, table, error bars and per-clip output in bench/results/
#   scripts/bench-data.sh stats <set>       error bars again for the latest run of a set (see scripts/bench-stats.py)
#   scripts/bench-data.sh all [N]           the lot
#   scripts/bench-data.sh capture <set> <name> [options]
#                                           play a set into whichever dictation app is running and record what it
#                                           types under <name>; `run` then scores it. See scripts/bench-capture.swift
#
# Everything lands in bench/data/ (ignored). Same input gives the same clips:
# the LibriSpeech sample is every k-th utterance of the sorted list, not a random draw.
#
# LibriSpeech (CC BY 4.0, openslr.org/12) is people reading books aloud: real
# voices and accents, but no fillers or self-corrections. It tells you how the
# speech step does on real speech and whether cleanup leaves clean sentences
# alone. Its references spell out numbers and titles ("mister", "twenty"), and
# the bench doesn't fold "Mr." or "20" back, so the error rate reads a little
# higher than figures published with Whisper's own text normaliser. Compare
# rows with each other, not with other people's tables.
#
# Models are looked for in the app's folder first, then models/. Override with
# WHISPER, PARAKEET, LOCAL_MODEL, LLAMA_SERVER. Set LIBRISPEECH_DIR to an
# already unpacked test-clean folder to skip the download (346 MB). With
# ANTHROPIC_API_KEY set, `run` adds a hosted cleanup row using CLOUD_MODEL
# (default claude-haiku-5-5). For any OpenAI-compatible host instead, set
# COMPAT_URL, CLOUD_MODEL and OPENAI_COMPAT_API_KEY.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DATA="$ROOT/bench/data"
RESULTS="$ROOT/bench/results"
LIBRI_URL="https://www.openslr.org/resources/12"

librispeech() {
  local n="${1:-500}" dir="${LIBRISPEECH_DIR:-}"
  mkdir -p "$DATA/librispeech"
  if [ -z "$dir" ]; then
    dir="$DATA/librispeech/LibriSpeech/test-clean"
    if [ ! -d "$dir" ]; then
      local tar="$DATA/librispeech/test-clean.tar.gz"
      [ -f "$tar" ] || curl -L --fail --progress-bar -o "$tar" "$LIBRI_URL/test-clean.tar.gz"
      local want got
      want="$(curl -sL --fail "$LIBRI_URL/md5sum.txt" | awk '$2 == "test-clean.tar.gz" { print $1 }')"
      got="$(md5 -q "$tar")"
      if [ -z "$want" ] || [ "$want" != "$got" ]; then
        echo "test-clean.tar.gz does not match the published checksum (want '$want', got '$got'). Delete it and run again." >&2
        exit 1
      fi
      tar -xzf "$tar" -C "$DATA/librispeech"
    fi
  fi
  python3 -I - "$dir" "$DATA/librispeech" "$n" <<'PY'
import json, pathlib, subprocess, sys
src, out, n = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), int(sys.argv[3])
refs = {}
for trans in sorted(src.rglob("*.trans.txt")):
    for line in trans.read_text().splitlines():
        utt, _, text = line.partition(" ")
        if text:
            refs[utt] = (trans.parent / f"{utt}.flac", text.strip().lower())
ids = sorted(refs)
if not ids:
    sys.exit(f"no transcripts under {src}")
# Evenly spaced through the sorted list, so every speaker is covered and a rerun picks the same clips.
picked = ids if n >= len(ids) else [ids[i * len(ids) // n] for i in range(n)]
(out / "wav").mkdir(parents=True, exist_ok=True)
lines = []
for utt in picked:
    flac, text = refs[utt]
    wav = out / "wav" / f"{utt}.wav"
    if not wav.exists():
        subprocess.run(["afconvert", "-f", "WAVE", "-d", "LEI16@16000", "-c", "1", str(flac), str(wav)], check=True)
    lines.append(json.dumps({"id": f"ls-{utt}", "category": "read", "group": utt.split("-")[0], "audio": f"wav/{utt}.wav", "reference": text}))
(out / "manifest.jsonl").write_text("\n".join(lines) + "\n")
print(f"librispeech: {len(lines)} of {len(ids)} clips in {out / 'manifest.jsonl'}")
PY
}

tts() {
  mkdir -p "$DATA/tts"
  [ "$#" -gt 0 ] || set -- Samantha Daniel Karen Moira Rishi Tessa
  python3 -I - "$ROOT/bench/tts.jsonl" "$DATA/tts" "$@" <<'PY'
import json, pathlib, subprocess, sys
src, out, voices = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3:]
installed = {line.split("  ")[0].strip() for line in subprocess.run(["say", "-v", "?"], capture_output=True, text=True, check=True).stdout.splitlines()}
clips = [json.loads(l) for l in src.read_text().splitlines() if l.strip() and not l.startswith("//")]
lines, used = [], []
for voice in voices:
    if voice not in installed:
        print(f"tts: no voice named {voice}, skipped", file=sys.stderr)
        continue
    used.append(voice)
    (out / voice).mkdir(parents=True, exist_ok=True)
    for clip in clips:
        wav = out / voice / f"{clip['id']}.wav"
        if not wav.exists():
            subprocess.run(["say", "-v", voice, "-o", str(wav), "--file-format=WAVE", "--data-format=LEI16@16000", clip["say"]], check=True)
        row = {k: v for k, v in clip.items() if k != "say"}
        row.update(id=f"{clip['id']}-{voice.lower()}", group=clip["id"], audio=f"{voice}/{clip['id']}.wav")
        lines.append(json.dumps(row))
if not lines:
    sys.exit("tts: none of those voices are installed")
(out / "manifest.jsonl").write_text("\n".join(lines) + "\n")
print(f"tts: {len(lines)} clips ({len(clips)} sentences, voices: {', '.join(used)}) in {out / 'manifest.jsonl'}")
PY
}

# First existing path among the arguments, or nothing.
first() { for p in "$@"; do [ -e "$p" ] && { echo "$p"; return; }; done; return 0; }

run() {
  local set="${1:?which set: librispeech or tts}" manifest="$DATA/$1/manifest.jsonl"
  [ -f "$manifest" ] || { echo "no $manifest yet, run: scripts/bench-data.sh $set" >&2; exit 1; }
  local app="$HOME/Library/Application Support/FnSpeak/Models" m="$ROOT/models"
  local whisper="${WHISPER:-$(first "$app"/ggml-large-v3-turbo*.bin "$m"/ggml-large-v3-turbo*.bin)}"
  local parakeet="${PARAKEET:-$(first "$app"/parakeet-tdt-* "$m"/parakeet-tdt-*)}"
  local model="${LOCAL_MODEL:-$(first "$app"/*cleanup*1.7b*.gguf "$m"/*cleanup*1.7b*.gguf "$app"/Qwen3-4B*.gguf "$m"/Qwen3-4B*.gguf)}"
  local server="${LLAMA_SERVER:-$(first "$ROOT/build/llama-server")}"
  local args=(--manifest "$manifest") features=()
  [ -n "$whisper" ] && { args+=(--whisper "$whisper"); features+=(whisper); }
  [ -n "$parakeet" ] && { args+=(--parakeet "$parakeet"); features+=(parakeet); }
  [ -n "$model" ] && [ -n "$server" ] && args+=(--llama-server "$server" --local-model "$model")
  local cloud=""
  if [ -n "${COMPAT_URL:-}" ]; then
    cloud="${CLOUD_MODEL:?set CLOUD_MODEL to the model name at COMPAT_URL}"
    args+=(--compat-url "$COMPAT_URL" --compat-model "$cloud")
  elif [ -n "${ANTHROPIC_API_KEY:-}" ]; then
    cloud="${CLOUD_MODEL:-claude-haiku-5-5}"
    args+=(--anthropic-model "$cloud")
  fi
  [ "$set" = tts ] && args+=(--vocab "$ROOT/bench/vocab.example.txt")
  [ "${#features[@]}" -gt 0 ] || { echo "no speech model found; run scripts/fetch-models.sh or set WHISPER" >&2; exit 1; }
  mkdir -p "$RESULTS"
  local stamp out
  stamp="$(date +%Y-%m-%d)"
  out="$RESULTS/$set-$stamp"
  {
    echo "# $set, $stamp"
    echo
    echo "$(wc -l < "$manifest" | tr -d ' ') clips. Speech: ${whisper##*/} ${parakeet##*/}. Cleanup: ${model##*/} ${cloud}. Commit $(git -C "$ROOT" rev-parse --short HEAD)."
    echo
    (cd "$ROOT" && cargo run --release -q -p fnspeak-bench --features "$(IFS=,; echo "${features[*]}")" -- "${args[@]}" --details "$out.jsonl")
    echo
    echo "## How sure"
    echo
    python3 -I "$ROOT/scripts/bench-stats.py" "$out.jsonl" --manifest "$manifest"
  } | tee "$out.md"
  echo "saved $out.md and $out.jsonl" >&2
}

# Dictation apps that listen on a hotkey. Two at once would both type into the capture window.
LISTENERS=("FnSpeak" "Wispr Flow" "FluidVoice" "VoiceInk" "superwhisper" "Handy" "OpenWhispr")

capture() {
  local set="${1:?which set: librispeech or tts}" name="${2:?a name for the app under test}"
  shift 2
  local manifest="$DATA/$set/manifest.jsonl" bin="$DATA/bin/bench-capture" src="$ROOT/scripts/bench-capture.swift"
  [ -f "$manifest" ] || { echo "no $manifest yet, run: scripts/bench-data.sh $set" >&2; exit 1; }
  local running=()
  # Match the Mac app's own binary, so the iPhone build in the simulator doesn't count.
  for app in "${LISTENERS[@]}"; do pgrep -qf "\.app/Contents/MacOS/$app\$" && running+=("$app"); done
  if [ "${#running[@]}" -ne 1 ]; then
    echo "Exactly one dictation app should be running for a capture. Running now: ${running[*]:-none}." >&2
    exit 1
  fi
  if [ "$(osascript -e 'output muted of (get volume settings)')" = true ] || [ "$(osascript -e 'output volume of (get volume settings)')" -lt 20 ]; then
    echo "The clips play through the speakers and the sound is muted or very low. Turn it up to a normal speaking level and run again." >&2
    exit 1
  fi
  # grep -c, not -q: -q hangs up on ioreg early and pipefail reads that as a failure.
  if [ "$(ioreg -n Root -d1 | grep -c '"CGSSessionScreenIsLocked"=Yes')" != 0 ]; then
    echo "The screen is locked, so nothing can be typed into. Unlock it, keep the display awake (caffeinate -d) and run again." >&2
    exit 1
  fi
  echo "capturing ${running[0]} as \"$name\"" >&2
  mkdir -p "$DATA/bin"
  [ "$bin" -nt "$src" ] || swiftc -O "$src" -o "$bin"
  # Two captures only compare if the clips were played equally loud, so the
  # volume goes on record, before and after in case someone touched it.
  local before after status=0
  before="$(osascript -e 'output volume of (get volume settings)')"
  "$bin" --manifest "$manifest" --name "$name" "$@" || status=$?
  after="$(osascript -e 'output volume of (get volume settings)')"
  echo "$(date '+%Y-%m-%d %H:%M') $name: ${running[0]}, volume $before at start, $after at end" | tee -a "$DATA/$set/captures.log" >&2
  [ "$before" = "$after" ] || echo "The volume changed during the capture, so don't compare it with another run." >&2
  return "$status"
}

stats() {
  local set="${1:?which set}" latest
  shift
  latest="$(ls -t "$RESULTS/$set"-*.jsonl 2>/dev/null | head -1)"
  [ -n "$latest" ] || { echo "no results for $set yet, run: scripts/bench-data.sh run $set" >&2; exit 1; }
  python3 -I "$ROOT/scripts/bench-stats.py" "$latest" --manifest "$DATA/$set/manifest.jsonl" "$@"
}

case "${1:-}" in
  librispeech) shift; librispeech "$@" ;;
  tts) shift; tts "$@" ;;
  run) shift; run "$@" ;;
  stats) shift; stats "$@" ;;
  capture) shift; capture "$@" ;;
  all) shift; librispeech "$@"; tts; run tts; run librispeech ;;
  *) sed -n '5,15p' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
