# Style guide

The formatters decide layout, so reviews don't have to. CI fails a pull request that doesn't match.

## Before you push

```bash
cargo fmt --all                          # Rust
ruff format scripts                      # Python
ruff check scripts                       # Python lint
scripts/check-headers.sh                 # licence headers
```

## Every source file

Rust, Swift, Python, shell and Objective-C files start with these two lines, after any shebang (and after the `swift-tools-version` line in `Package.swift`):

```
// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later
```

Use `#` in Python and shell. SQL migrations don't get a header: editing one changes its checksum on databases that have already run it.

`.editorconfig` covers the basics for every file: UTF-8, Unix line endings, four spaces, a final newline, no trailing whitespace.

## Rust

- `rustfmt` with the settings in `rustfmt.toml`: lines up to 140 columns, and short expressions stay on one line.
- `cargo clippy --workspace --all-targets -- -D warnings` must pass. Fix the warning; don't silence it without a comment saying why.

## Python

- `ruff format` with the settings in `ruff.toml`: lines up to 140 columns.
- `ruff check` for real mistakes only: unused imports, undefined names, syntax errors.

## Swift

- Four spaces, lines up to 140 columns. `.swift-format` holds the settings for Apple's `swift format`.
- Not checked by CI yet. The Swift sources haven't been run through the formatter; once they have, a lint step can be added.

```bash
swift format --in-place --recursive apps/mac/Sources apps/mac/Package.swift
```

## Shell

- Start with `set -euo pipefail`.
- Quote variables. Four spaces.
- If a script prints its own leading comment as help text, keep the line range in step with the comment.

## Comments and commit messages

- A comment says why, not what. If the code needs a comment to say what it does, rename things first.
- Commit subjects are a short sentence in the imperative, no prefix and no trailing full stop. The body says why the change was needed.
