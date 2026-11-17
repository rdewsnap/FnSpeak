#!/usr/bin/env python3
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

"""How far to trust a fnspeak-bench table: error bars, and which gaps are real.

    scripts/bench-stats.py <details.jsonl> [--manifest <manifest.jsonl>] [--against <text>]

Reads the per-clip file `fnspeak-bench --details` writes and prints, for every
system, its word error rate with a 95% interval, then each system's gap to a
baseline (the best one, or the first whose name contains --against) with the
interval of that gap. A gap whose interval doesn't cross zero is marked real.

The intervals come from a bootstrap: the test set is redrawn with replacement
10,000 times and the rate recomputed. Systems are compared on the same redraw,
clip for clip, which is what makes a small gap detectable. Clips that share a
`group` in the manifest (one speaker, or one sentence in several voices) are
redrawn together, because they aren't independent samples.

Same seed every run, so the same input prints the same numbers. Standard
library only.
"""

import argparse
import json
import random
from collections import defaultdict
from pathlib import Path

DRAWS = 10_000
STRIP = ',.!?;:"()'


def words(text: str) -> list[str]:
    """The bench's own normalisation (metrics.rs): lowercase, punctuation off."""
    for ch in STRIP:
        text = text.replace(ch, " ")
    out = []
    for w in text.split():
        w = w.lower()
        while w and not w[0].isalnum():
            w = w[1:]
        while w and not w[-1].isalnum():
            w = w[:-1]
        if w:
            out.append(w)
    return out


def errors(reference: str, hypothesis: str) -> tuple[int, int]:
    r, h = words(reference), words(hypothesis)
    prev = list(range(len(h) + 1))
    for i in range(1, len(r) + 1):
        cur = [i] * (len(h) + 1)
        for j in range(1, len(h) + 1):
            cur[j] = min(prev[j - 1] + (r[i - 1] != h[j - 1]), prev[j] + 1, cur[j - 1] + 1)
        prev = cur
    return prev[-1], len(r)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("details", type=Path)
    parser.add_argument("--manifest", type=Path, help="for each clip's group")
    parser.add_argument("--against", help="baseline: first system whose name contains this")
    args = parser.parse_args()

    group = {}
    if args.manifest:
        for line in args.manifest.read_text().splitlines():
            if line.strip() and not line.lstrip().startswith("//"):
                clip = json.loads(line)
                group[clip["id"]] = clip.get("group", clip["id"])

    # system -> clip id -> (errors, reference words)
    scores: dict[str, dict[str, tuple[int, int]]] = defaultdict(dict)
    order: list[str] = []
    for line in args.details.read_text().splitlines():
        row = json.loads(line)
        if row["system"] not in scores:
            order.append(row["system"])
        scores[row["system"]][row["id"]] = errors(row["reference"], row["output"])

    # Only clips every system has, so every rate is over the same words.
    shared = sorted(set.intersection(*(set(s) for s in scores.values())))
    if not shared:
        raise SystemExit("no clip is scored by every system")
    clusters: dict[str, list[str]] = defaultdict(list)
    for cid in shared:
        clusters[group.get(cid, cid)].append(cid)
    keys = sorted(clusters)

    def rate(system: str, ids: list[str]) -> float:
        e = sum(scores[system][i][0] for i in ids)
        n = sum(scores[system][i][1] for i in ids)
        return 100 * e / max(n, 1)

    rng = random.Random(20261116)
    draws: dict[str, list[float]] = {s: [] for s in order}
    for _ in range(DRAWS):
        ids = [i for k in rng.choices(keys, k=len(keys)) for i in clusters[k]]
        for s in order:
            draws[s].append(rate(s, ids))

    def interval(values: list[float]) -> tuple[float, float]:
        v = sorted(values)
        return v[int(0.025 * len(v))], v[int(0.975 * len(v)) - 1]

    point = {s: rate(s, shared) for s in order}
    base = min(order, key=lambda s: point[s])
    if args.against:
        named = [s for s in order if args.against.lower() in s.lower()]
        if not named:
            raise SystemExit(f"no system matches {args.against!r}: {', '.join(order)}")
        base = named[0]

    n_words = sum(scores[order[0]][i][1] for i in shared)
    print(f"{len(shared)} clips, {len(keys)} independent groups, {n_words} reference words. Intervals are 95%.")
    print()
    print(f"| System | WER | 95% interval | Gap to {base} | 95% interval of the gap | Real? |")
    print("|---|---|---|---|---|---|")
    for s in sorted(order, key=lambda s: point[s]):
        lo, hi = interval(draws[s])
        if s == base:
            print(f"| {s} | {point[s]:.1f}% | {lo:.1f} to {hi:.1f} | baseline | | |")
            continue
        gap = [a - b for a, b in zip(draws[s], draws[base])]
        glo, ghi = interval(gap)
        real = "yes" if glo > 0 or ghi < 0 else "no, could be chance"
        print(f"| {s} | {point[s]:.1f}% | {lo:.1f} to {hi:.1f} | {point[s] - point[base]:+.1f} | {glo:+.1f} to {ghi:+.1f} | {real} |")


if __name__ == "__main__":
    main()
