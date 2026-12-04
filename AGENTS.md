# GritUI agent guide

GritUI is a Linux-first terminal Git client in one Rust crate. Update the [user guide](docs/guide.md) when behavior changes; [README.md](README.md) covers installation and first use.

## Git and Grit

- Use unmodified upstream `grit-lib` at the exact revision in `Cargo.toml`. No vendoring, forks, `[patch]`, or copied internals. Grit owns Git storage, locks, hooks, and transport; GritUI owns selection and confirmation.
- Use `git` as the behavioral reference in equivalent disposable repositories. Preserve documented UI contracts without adding stronger Git guarantees unless asked.
- Preserve exact path bytes and the scope the user selected. Keep snapshots that tie partial edits and confirmations to what was shown, and load the index to be edited after locking it. Discard removes working-tree changes; revert acts on commits.
- Keep workarounds on public APIs. Use a code-local `TODO(grit):` comment that says what upstream change would allow removal. When updating the pin, run `rg -n -F 'TODO(grit):' src` and revisit ignored Grit parity tests.
- Report upstream issue candidates only with a minimal side-by-side reproduction showing that stock Grit and `git` differ on the same operation. Include the tested revision and leave publication to the user.

## App and runtime

- `App::update` is the entry point for state changes. It handles messages and returns effects without doing I/O, reading the clock, or launching processes. Keep requests and replies with their feature; put key bindings in `src/app/keymap.rs` and match intents in handlers.
- Views borrow state and never call the repository. Keep render measurements separate; update gets only `RenderMetrics`. The repository and highlighter do not depend on the app or each other.
- Match replies to the request and target that produced them; stale replies cannot update newer state or prevent a retry. Publish generations and in-flight state only after queue admission. A full queue is not a disconnected worker. Quit must not drop accepted writes, but need not wait for read-only work.
- Runtime executes effects and owns worker queues and the terminal. Bound input waits on background work, give external editors exclusive terminal access, and restore the terminal before printing a fatal report.

## Rust and compatibility

- Use typed `rootcause` reports with `thiserror` error enums. Attach operation, path, or ref context at the failure and preserve the cause across worker replies. Use `report::error_summary` for recoverable messages.
- Keep lint policy in `Cargo.toml`, not local lint attributes. An `expect` states an invariant. Keep `tests.rs` or `tests/` beside the code they exercise.
- Preserve config keys and saved UI state formats.

## Checks

- Run `just check` for code changes. Test Git operations in disposable fixtures, not the GritUI checkout.
- For terminal changes, run `just walkthrough`, compare baseline and changed captures, and explain intended differences. See the [walkthrough procedure](tests/walkthrough/README.md).
- For a toolchain update, change `rust-toolchain.toml` and run both checks. `Cargo.toml` declares the minimum supported Rust version separately.
