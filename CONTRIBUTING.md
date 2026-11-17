# Contributing

## What to send

FnSpeak has one maintainer, so review time is short.

- **Bug fixes are welcome.** Keep each pull request to one problem, and say how you tested it.
- **Features need an issue first.** Open a feature request and wait for a yes before writing code. Feature pull requests that arrive without one will be closed.
- **Keep refactors and cleanups separate** from fixes.
- **Follow [STYLE.md](STYLE.md).** CI checks formatting and licence headers.

A pull request may be closed without a detailed review.

## Branches

- `main` is always a working build. It only moves forward by fast-forwarding to `dev`.
- `dev` is where finished work lands.
- Feature branches (`feat/…`, `fix/…`, `docs/…`) branch off `dev` and are rebased onto it before merging.

History stays linear: no merge commits, no force-pushes to `main` or `dev`. Both branches are protected to enforce that.

```bash
git switch dev && git pull                # pull rebases by default
git switch -c feat/my-change
# ...commit...
git rebase dev                            # before opening a PR, and whenever dev moves
gh pr create --base dev                   # merge with "Rebase and merge"
```

Releasing `dev` to `main` is a fast-forward push, so the commits on both branches stay identical:

```bash
git switch dev && git pull
git push origin dev:main
```

If that push is rejected, `main` has something `dev` doesn't; rebase `dev` onto it first.

## Contributor License Agreement

Before your first pull request can be merged, you sign the [Contributor License Agreement](CLA.md). You keep the copyright in your work. The agreement lets the maintainer license your contribution under other terms as well as the AGPL, and promises that anything accepted is also published under the AGPL.

The reason is practical. The App Store's terms conflict with the AGPL, so the maintainer can only publish FnSpeak there, or fund the project with commercial licences, if every contribution comes with this permission.

When you open a pull request, a bot comments with the sentence to reply with. You sign once and it covers your later pull requests.
