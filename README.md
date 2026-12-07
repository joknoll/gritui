# GritUI

GritUI is a terminal Git client.

![GritUI showing the Status view with a file diff and an inline review comment](docs/images/status.png)

## Use

Install from a source checkout. You’ll need Cargo, a C compiler and linker, and a Rust toolchain matching the [`rust-version`](Cargo.toml).

```sh
cargo install --locked --path .
```

Open the current repository, or pass a repository path:

```sh
gritui
# or
gritui /path/to/repo
```

## Review

Use `1` for Status, `2` for History, and `3` for Files. Press `Enter` to inspect changes, `?` for shortcuts, and `q` to quit. Add a diff comment with `C`; copy comments as Markdown with `y` (`wl-copy` by default). Comments last for the session and are not posted. See the [user guide](docs/guide.md) for staging, commits, branches, and more.

## More

The [user guide](docs/guide.md) covers all shortcuts, staging, commits and branches, resets, comments, settings, and syntax highlighting.
