#!/usr/bin/env python3
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Write the licence notices for everything compiled into FnSpeak.app.

MIT, Apache 2.0 and the BSD licences all ask that their text and copyright
notice travel with copies of the software. This collects them for the Rust
crates linked into the app and the MCP helper, plus the native libraries the
build downloads or vendors, into one text file that build-mac.sh puts in the
bundle and the About tab opens.

    scripts/third-party-notices.py --out build/THIRD-PARTY-NOTICES.txt

Crate licence files are read from the local Cargo registry, so run it after a
build (or `cargo fetch`). It fails if a crate has no licence file and no
declared licence, so a new dependency can't slip in without a notice.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXTRAS = ROOT / "apps/mac/Support/Licenses"
# The packages whose code ends up inside FnSpeak.app.
ROOTS = ["fnspeak-ffi", "fnspeak-mcp"]
TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin"]
LICENCE_FILE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense")
RULE = "=" * 78


def metadata(target: str) -> dict:
    out = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--all-features",
            "--filter-platform",
            target,
            "--manifest-path",
            str(ROOT / "Cargo.toml"),
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    return json.loads(out.stdout)


def linked_packages(meta: dict) -> dict[str, dict]:
    """Packages reachable from ROOTS through normal dependencies, by id.

    Build scripts and proc macros run on the build machine and aren't shipped,
    so build- and dev-dependency edges are not followed.
    """
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo = [p["id"] for p in meta["packages"] if p["name"] in ROOTS and p["source"] is None]
    if len(todo) != len(ROOTS):
        sys.exit(f"expected workspace packages {ROOTS}, found {len(todo)} of them")
    seen: set[str] = set()
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    # Our own crates are covered by the repository's LICENSE.
    return {pid: packages[pid] for pid in seen if packages[pid]["source"] is not None}


def licence_files(package: dict) -> list[Path]:
    folder = Path(package["manifest_path"]).parent
    return sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(LICENCE_FILE_PREFIXES))


def section(title: str, lines: list[str], texts: list[tuple[str, str]]) -> str:
    parts = [RULE, title, *lines, RULE, ""]
    for name, text in texts:
        if len(texts) > 1:
            parts += [f"--- {name} ---", ""]
        parts += [text.strip("\n"), ""]
    return "\n".join(parts)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()

    packages: dict[str, dict] = {}
    for target in TARGETS:
        packages.update(linked_packages(metadata(target)))

    sections = []
    for extra in sorted(EXTRAS.glob("*.txt")):
        heading, _, body = extra.read_text(encoding="utf-8").partition("\n\n")
        title, *lines = heading.splitlines()
        sections.append(section(title, lines, [(extra.name, body)]))

    missing = []
    for package in sorted(packages.values(), key=lambda p: (p["name"].lower(), p["version"])):
        declared = package.get("license") or ""
        files = licence_files(package)
        if not files and not declared:
            missing.append(f"{package['name']} {package['version']}")
            continue
        lines = [f"License: {declared}" if declared else "License: see below"]
        if package.get("repository"):
            lines.append(package["repository"])
        texts = [(f.name, f.read_text(encoding="utf-8", errors="replace")) for f in files]
        if not texts:
            texts = [("", f"This crate ships no licence file. Its manifest declares: {declared}")]
        sections.append(section(f"{package['name']} {package['version']}", lines, texts))
    if missing:
        sys.exit("no licence file or declared licence for: " + ", ".join(missing))

    intro = (
        "FnSpeak includes the third-party software listed below. Each entry gives\n"
        "the licence its authors published it under.\n\n"
        "FnSpeak itself is free software under the GNU Affero General Public\n"
        "License, version 3 or later. Its source is at\n"
        "https://github.com/rdewsnap/FnSpeak\n"
    )
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(intro + "\n" + "\n".join(sections), encoding="utf-8")
    print(f"wrote {args.out}: {len(sections)} components")


if __name__ == "__main__":
    main()
