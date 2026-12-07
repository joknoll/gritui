# GritUI

GritUI is a Linux-first terminal Git TUI.

## Install

Build from a GritUI source checkout on Linux. Installation needs Cargo, a C compiler and linker, and a Rust toolchain that meets the `rust-version` in [`Cargo.toml`](Cargo.toml).

```sh
cargo install --locked --path .
```

If `gritui` is not found after installing, add Cargo’s bin directory (usually `~/.cargo/bin`) to `PATH`.

Syntax highlighting is built in for [43 languages](docs/guide.md#highlighting). To add nine larger grammars, such as C#, Kotlin, SQL, and Swift, install with `--features extra-languages`.

## Usage

Open an existing Git working tree:

```sh
gritui
```

Run it from inside the repository or pass a path with `gritui /path/to/repo`. GritUI needs a working tree at a UTF-8 path and refuses [Git repository-location overrides](docs/guide.md#repositories). Use `j` / `k` or the up/down arrows to move, `?` for help, and `q` to quit.

- **Stage a change:** Press `1` for Status, select a modified file in **Unstaged**, and press `Enter`. To commit, wait for it to appear in **Staged**, then press `w` → `c`, type a message, and press `Ctrl-s`.
- **Inspect a commit:** Press `2` for History, select a commit, and press `Enter`. Select a changed file and press `Enter` again to open its diff.
- **See how a file changed:** Press `3` for Files, select a tracked file, and press `H` to list the commits that changed it.
- **Copy a comment:** From a diff, press `C`, type a file comment, and press `Enter` to save it. Press `y` to copy all comments as Markdown. This uses `wl-copy` by default. GritUI doesn't keep a persistent draft or post it to a hosting service.

GritUI can fetch and push. Use Git for pull, merge, or rebase. If the pinned [Grit](https://github.com/gitbutlerapp/grit) library rejects a nested untracked file, stage it with `git add`.

## Guide

The [user guide](docs/guide.md) covers shortcuts, staging hunks and lines, commits and branches, resets, comments, and settings.

The [architecture guide](docs/architecture.html) explains what changed in the refactor and traces how a keypress becomes a terminal frame. The HTML page opens directly in a browser.
