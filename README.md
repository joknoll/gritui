# tuigit

My git terminal UI.


---
## The slop line

- [`tuigit`](apps/tuigit-git): Git staging, history, source browsing, and session-only review notes. The Cargo package is named `tuigit-git`.
- [`tiui`](apps/ticgitui): the standalone TicGit kanban board.
- [`tuigit-highlight`](crates/tuigit-highlight): a highlighting library and JSON-lines service.

The `tuigit` command replaces the older application of that name. The older application's Pi live-edit protocol is not included.

## Build and run

The workspace requires Rust 1.97.1 or newer, Git, and a native C build toolchain. The Git backend also requires OpenSSL development libraries and `pkg-config` on Linux. Optional tools are needed only for the workflows that use them: `ti` for TicGit initialization, a Helix runtime for syntax highlighting, and `wl-copy` for the Git client's default clipboard export.

From the workspace root:

```sh
cargo build --locked
cargo run --locked -p tuigit-git -- /path/to/repository
cargo run --locked -p tiui -- /path/to/repository
```

`tiui` requires TicGit metadata initialized with `ti init` in the target repository. Its controls and ticket behavior are documented in the [board README](apps/ticgitui/README.md).

To install or update the `tuigit` release binary, run from the workspace root:

```sh
just install
tuigit /path/to/repository
```

This installs to Cargo's bin directory (normally `~/.cargo/bin`, which must be on `PATH`) and replaces any existing `tuigit` binary, including one installed by the older `tuigit` package. Run `just install` again after pulling changes to update it.

The default build includes all three applications. Without `just`, or to install the other applications individually:

```sh
cargo install --locked --path apps/tuigit-git --bin tuigit --force
cargo install --locked --path apps/ticgitui
cargo install --locked --path crates/tuigit-highlight
```

The `tuigit-git` package installs the `tuigit` executable. Neither building nor running through Cargo changes installed binaries.

## Workspace boundaries

`apps/` contains the terminal applications. `crates/tuigit-highlight` owns runtime discovery, language detection, grammar loading, and highlighting. The remaining crates contain the imported GitUI backend, file-tree support, hooks, and test helpers. Application internals and imported crate APIs are retained rather than redesigned as part of the extraction.

The root `Cargo.toml` owns the workspace, shared application dependencies, and release profiles. Imported crates retain their upstream metadata and dependency declarations. There is one root `Cargo.lock` and one build output directory. Release builds use LTO and stripped binaries; `tiui` retains size-oriented optimization.

Existing configuration and state locations remain unchanged: `tuigit-git/config.toml` under the XDG configuration directory and `tuigit-git/ui.toml` under the XDG state directory. The new repository name does not move them. Review notes remain session-only.

Highlighting discovers `~/.config/helix/runtime` and `HELIX_RUNTIME`; the Git client falls back to plain text when highlighting is unavailable. The standalone service reads one JSON request per line with `id`, `path`, and `source`, and writes a response carrying the same `id` with optional `lines` or `error` fields.

## Verification

```sh
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
```

The imported X.509 end-to-end signing test requires `gpgsm` and OpenSSL. On systems without `gpgsm`, the rest of the suite can run with the explicit filter:

```sh
cargo test --workspace --locked -- --skip test_x509_sign_and_verify_e2e
```

Imported GitUI sources retain upstream formatting. A workspace-wide formatter rewrite is not part of this extraction.

## Provenance

The Git backend/support crates were imported from [GitUI](https://github.com/gitui-org/gitui) 0.28.1 at commit `2fa693cb6ed431b21ebc300dd02e83c2476699ce` and subsequently adapted. The upstream MIT license and copyright notice are preserved in [`crates/LICENSE.md`](crates/LICENSE.md), with each imported crate's license link pointing to that notice.

The Git client's existing product decisions and deferred features are recorded in [`apps/tuigit-git/docs/IMPLEMENTATION_PLAN.md`](apps/tuigit-git/docs/IMPLEMENTATION_PLAN.md). That document contains historical implementation milestones, not a current verification report.
