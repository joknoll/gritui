# GritUI agent guide

GritUI is a Linux-first terminal Git client built on [Grit](https://github.com/gitbutlerapp/grit). It is a single Rust crate built with the Rust version pinned in `rust-toolchain.toml`; to update Rust, change that file, then run `just check` and `just walkthrough`. User-facing behavior is described in `README.md`.

## Grit rules

- Use unmodified upstream `grit-lib`, pinned to an exact revision in `Cargo.toml`. Don't vendor it, fork it, patch it with `[patch]`, or copy Grit internals into the app.
- The `git` CLI is the behavioral reference. Don't add guarantees stricter than Git, such as extra race guards or timestamp preservation, unless the user asks for them.
- If public Grit APIs lack something, implement it in GritUI on public APIs and mark it with `TODO(grit)`, listing it in the table below.
- A Grit issue is warranted only when stock Grit gives a different result than `git` for the same operation, shown by a minimal side-by-side reproduction. Report candidates to the user; don't file them yourself.

| Where | Workaround | Upstream requirement |
| --- | --- | --- |
| `repository/discovery` | Refuse paths whose repository identity cannot be represented safely. | Byte-preserving discovery and ownership checks. |
| `repository/log` | Fold the first commit-message paragraph for branch and Files display. | Public pretty subject formatter with the same whitespace semantics. |
| `repository/remote/http` | Skip the `git --exec-path` credential helper lookup probe. | Helper lookup that can opt out of the CLI probe. |
| `repository/worktree/scan` | Read rename settings separately from the app's untracked-file default. | Standalone status rename policy from config. |
| `repository/worktree/bulk_stage` | Normalize collapsed raw-directory markers before decoding. | Encode the directory's trailing slash as part of the stored raw path. |
| `repository/worktree/bulk_stage` | Use text for ignore lookup while preserving original bytes for index edits. | Ignore rules and lookups that distinguish non-UTF-8 paths. |
| `repository/worktree/selected_path` | Use a literal pathspec built from the stored path. | Literal matching for tracked non-UTF-8 paths encoded with `storage_string`. |

## Architecture

Layers depend one way: `main` → `runtime`, `terminal`, `watcher`, `ui_state` → `app` → `repository`, `highlight`, `config`. `repository` and `highlight` know nothing about `app` or each other; views never call the repository. Shared helpers without a UI dependency sit at the crate root: `path_tree` (the byte-path tree used by Status, Files and commit detail), `path_label` (display text for stored paths), `error_summary` (one-line report text for the UI) and, for tests, `git_fixture` (throwaway repositories driven by `git`).

- `app/` is the application. `state.rs` holds `App`, built from one sub-state per feature, plus `Settings`, `RefreshState` and the `UpdateContext` one update call works in. `update.rs` defines `Message` and `Effect` and is the only entry point that mutates state; `key_routing.rs` routes keys and `worker_replies.rs` applies worker and external replies. `keymap.rs` holds every key binding: it maps a key to what it means in the active context, and handlers act on that meaning. `view.rs` draws from borrowed state; `RenderState` holds what drawing measures (hit areas, viewports) and update never reads it, except `RenderMetrics`, which the runtime passes into `update`.
- Features under `app/` (`chrome`, `status`, `diff`, `history`, `files`, `notes`, `review`, `operations`) hold `state.rs`, `update.rs` and `view.rs` as needed; `mod.rs` only declares and exports.
- `runtime/` owns the event loop (`event_loop.rs`), the terminal input pump (`input.rs`), the syntax and clipboard workers, timers, worker queues and external-editor handoffs. `terminal.rs` enters and restores the alternate screen. `watcher/` watches the repository and worktree for refreshes.
- `repository/` is the Git layer on Grit. `command.rs` and `completion.rs` define the worker protocol and `worker.rs` runs it. Operation modules: `discovery`, `file_diff`, `worktree/` (status scan, exact staging, unstaging, discard), `log`, `commit_diff`, `branches`, `commit`, `revert`, `reword`, `remote/` (Fetch, Push, credential helpers), `tracked_file` (Files view reads).
- `highlight/` provides syntax highlighting from a Helix runtime, by default the one `just runtime` installs under `~/.local/share/gritui/helix`.
- `config.rs` reads `~/.config/gritui/config.toml`; `ui_state.rs` reads and writes `~/.local/state/gritui/ui.toml`.
- GritUI supplies selection and confirmation; Grit supplies Git storage, locks, hooks, and transport.

## Conventions

### State and effects

- The reducer receives input, worker replies, and timer events. It describes redraws and effects. It doesn't open files, read the clock, send on channels, or spawn commands.
- Repository, file, highlighting, and clipboard work run on workers. An external editor gets exclusive terminal access; drawing resumes after it exits.
- Every background reply carries the generation, selection, or request identity needed to decide whether it still applies. An obsolete reply must not replace content or complete a newer request. Bounded queues need an explicit full or disconnect path.
- Hit rectangles, wrapping indexes, and viewport measurements are render data, kept outside application state. Geometry needed by an input handler is supplied before update.
- Tests live in a `tests.rs` (or `tests/` folder) beside the code they exercise.

### Errors and Rust

- Fallible functions return a `rootcause` report of the module's own error enum, defined with `thiserror` beside the code that produces it: `Operation(&'static str)` for the step that failed, plus one variant per case a caller tells apart. Attach path, ref, or operation context where the failure occurs (`.context(…).attach_with(…)`), and keep the original cause through the worker reply. Show recoverable failures as one line via `error_summary`; print one fatal report after the terminal is restored. No boxed or string errors.
- Put entry points first, then helpers in caller order. Prefer early guards, explicit state, and narrow borrows. Share code only when callers need the same semantics.
- No production `unwrap`, `dbg!`, `panic!`, `todo!`, or `unimplemented!`. An `expect` states an invariant. Every `unsafe` block has a `SAFETY:` comment.
- Comments record constraints and reasons. Tags are limited to `TODO:`, `FIXME:`, `HACK:`, `WARNING:`, `SECURITY:`, `CONTRACT:`, `SAFETY:`, and `TODO(grit):` for the table above.
- Key bindings live only in `app/keymap.rs`; handlers match on its intent enums, never on key codes.
- Keep config keys and on-disk formats (`~/.config/gritui/config.toml`, `~/.local/state/gritui/ui.toml`) compatible.
- The lint policy is in `Cargo.toml`, including each switched-off pedantic lint and its reason; don't add lint attributes in code.

## Checks

```sh
just check          # fmt, strict all-target Clippy, tests, and build
just walkthrough    # 20 terminal screens plus a syntax-color check; needs hc, git, python3, and `just runtime`
just install        # install the release binary; not a check
just runtime        # download the highlighting runtime pinned in the justfile
```

The walkthrough runs against disposable repositories with isolated config. Compare the normalized screens of a baseline build and the changed build:

```sh
tests/walkthrough/walkthrough.sh /path/to/baseline/bin target/screens-before
just walkthrough
diff -ru target/screens-before target/screens
```

Screen differences are fine when they are intended and explained. For Git operations, `git` in an equivalent disposable fixture is the reference.
