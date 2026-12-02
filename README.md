# GritUI

My git terminal UI.


---
## The slop line

- [`gritui`](apps/gritui): Git staging, history, source browsing, and session-only review notes.

The older review application's Pi live-edit protocol is not included.

## Build and run

The workspace requires Rust 1.97.1 or newer and a native C build toolchain.  GritUI uses a Helix runtime for optional syntax highlighting and `wl-copy` for clipboard export by default.

From the workspace root:

```sh
cargo build --locked
cargo run --locked -p gritui -- /path/to/repository
```

To install or update the `gritui` release binary, run from the workspace root:

```sh
just install
gritui /path/to/repository
```

This installs to Cargo's bin directory (normally `~/.cargo/bin`, which must be on `PATH`). Run `just install` again after pulling changes to update it.

Without `just`:

```sh
cargo install --locked --path apps/gritui --bin gritui --force
```

Neither building nor running through Cargo changes installed binaries.

## Development

See [architecture and verification](docs/ARCHITECTURE.md) and [conventions](docs/CONVENTIONS.md).
