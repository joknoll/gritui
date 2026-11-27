# Conventions

## State and effects

- Each TUI has one root state composed from feature state. Input, worker replies, and timer events enter through the reducer. Its outputs describe redraws and effects; it does not open files, read the clock, send on channels, or spawn commands.
- The runtime owns event polling, clocks, workers, queues, and terminal modes. Repository, file and clipboard work run on workers. An external editor gets exclusive terminal access, and normal drawing resumes only after the editor releases it.
- A background reply includes the generation, selection, or request identity needed to decide whether it still applies. An obsolete reply must not replace content or complete a newer request. Bounded queues need an explicit full or disconnect path.
- Views borrow state. Hit rectangles, wrapping indexes, and viewport measurements are render data, kept outside application state. Geometry needed by an input handler is supplied before update.
- Feature directories contain `state.rs`, `update.rs`, and `view.rs` as needed. `mod.rs` declares and exposes the interface. Shared runtime and I/O adapters stay outside UI features. Tests live beside the code they exercise.

## Errors and Rust

- Use `Report<DomainError>` across fallible application boundaries. Define response categories with `thiserror`; attach path, ref, or operation where the failure occurs. Keep the original cause through the worker reply. Render a short message for recoverable failures and print one fatal report after the terminal is restored.
- Put entry points first, then helpers in caller order. Prefer early guards, explicit state and narrow borrows. Share behavior when callers need the same semantics, not just fewer lines.
- No production `unwrap`, `dbg!`, `panic!`, `todo!`, or `unimplemented!`. An `expect` states an invariant rather than describing a normal input failure. Every unavoidable `unsafe` block has a `SAFETY:` explanation of its preconditions.
- Comments record constraints and reasons. When a tag is useful, keep it uppercase, such as `SAFETY:`, `TODO:`, `FIXME:`, or `TRADEOFF:`.
- Keep config keys, serialized formats, and inherited attribution when moving code or removing a crate. Removal of an inherited public symbol requires checking actual workspace callers, not just documentation mentions.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --workspace
```

The workspace inherits its lint policy from `Cargo.toml`. A local exception needs a reason. The signing suite needs `gpg`, `gpgsm`, `openssl`, and `ssh-keygen` on `PATH`. Terminal walkthroughs use `docs/quality-pass/walkthrough.sh` and create disposable repos and isolated config. The `justfile` has no verification recipe; `just install` installs release binaries and is not a check.
