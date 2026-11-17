#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Turn bench/tts.jsonl into 16 kHz WAV clips with macOS `say`, and write
# bench/manifest.tts.jsonl pointing at them. Nothing is played aloud.
#
#   scripts/make-tts-clips.sh          # bench/tts.jsonl      → bench/manifest.tts.jsonl
#   scripts/make-tts-clips.sh apps     # bench/tts.apps.jsonl → bench/manifest.apps.tts.jsonl
set -euo pipefail
cd "$(dirname "$0")/../bench"
mkdir -p clips
VOICE="${VOICE:-Samantha}"
SET="${1:+$1.}"
python3 - "$VOICE" "tts.${SET}jsonl" "manifest.${1:+$1.}tts.jsonl" <<'PY'
import json, subprocess, sys
voice, source, manifest = sys.argv[1:4]
out = []
for line in open(source):
    line = line.strip()
    if not line or line.startswith("//"):
        continue
    clip = json.loads(line)
    wav = f"clips/{clip['id']}.wav"
    subprocess.run(["say", "-v", voice, "-o", wav, "--file-format=WAVE", "--data-format=LEI16@16000", clip.pop("say")], check=True)
    clip["audio"] = wav
    out.append(json.dumps(clip))
open(manifest, "w").write("\n".join(out) + "\n")
print(f"wrote {len(out)} clips with voice {voice}")
PY
