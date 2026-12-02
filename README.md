# GritUI

My git terminal UI.


---
## The slop line

- [`gritui`](apps/gritui): Git staging, history, source browsing, and session-only review notes.
- [`tiui`](apps/ticgitui): the standalone TicGit kanban board.
- [`gritui-highlight`](crates/gritui-highlight): a highlighting library and JSON-lines service.

The older review application's Pi live-edit protocol is not included.

## Build and run

The workspace requires Rust 1.97.1 or newer and a native C build toolchain. TicGit initialization uses `ti`; GritUI uses a Helix runtime for optional syntax highlighting and `wl-copy` for clipboard export by default.

From the workspace root:

```sh
cargo build --locked
cargo run --locked -p gritui -- /path/to/repository
cargo run --locked -p tiui -- /path/to/repository
```

`tiui` requires TicGit metadata initialized with `ti init` in the target repository. Its controls and ticket behavior are documented in the [board README](apps/ticgitui/README.md).

To install or update the `gritui` release binary, run from the workspace root:

```sh
just install
gritui /path/to/repository
```

This installs to Cargo's bin directory (normally `~/.cargo/bin`, which must be on `PATH`). Run `just install` again after pulling changes to update it.

The default build includes all three applications. Without `just`, or to install the other applications individually:

```sh
cargo install --locked --path apps/gritui --bin gritui --force
cargo install --locked --path apps/ticgitui
cargo install --locked --path crates/gritui-highlight
```

Neither building nor running through Cargo changes installed binaries.

## Development

See [architecture and verification](docs/ARCHITECTURE.md) and [conventions](docs/CONVENTIONS.md). The GitUI-derived file tree retains its attribution in the [GritUI README](apps/gritui/README.md#provenance) and its notice in [`LICENSE-GITUI`](apps/gritui/src/file_tree/LICENSE-GITUI).
