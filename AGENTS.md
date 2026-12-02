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
| `repository/history` | Fold the first commit-message paragraph for branch and Files display. | Public pretty subject formatter with the same whitespace semantics. |
| `repository/remote/http` | Skip the `git --exec-path` credential helper lookup probe. | Helper lookup that can opt out of the CLI probe. |
| `repository/status` | Read rename settings separately from the app's untracked-file default. | Standalone status rename policy from config. |
| `repository/status/bulk_stage` | Normalize collapsed raw-directory markers before decoding. | Encode the directory's trailing slash as part of the stored raw path. |
| `repository/status/bulk_stage` | Use text for ignore lookup while preserving original bytes for index edits. | Ignore rules and lookups that distinguish non-UTF-8 paths. |
| `repository/status/selected_path` | Use a literal pathspec built from the stored path. | Literal matching for tracked non-UTF-8 paths encoded with `storage_string`. |

## Architecture

- `app.rs` composes the root state. `app/update.rs` routes input, worker replies, and timers, and collects effects; `app/update/` holds the input and completion handlers. Views render from borrowed state.
- Feature directories under `app/` (`status`, `files`, `history`, `notes`, `review`, `operations`, `chrome`, `diff`) contain `state.rs`, `update.rs`, and `view.rs` as needed, with `mod.rs` declaring the interface.
- `runtime.rs` owns terminal input, timers, geometry, worker queues, and external-editor handoffs. `terminal.rs` sets up and restores the terminal.
- `repository.rs` is the repository interface. `repository/protocol.rs` defines commands and completions, and `repository/worker.rs` runs them. Operation modules: `discovery`, `model`, `status` (queries, exact staging, unstaging, discard), `history`, `commit_diff`, `branches`, `commit`, `revert`, `reword`, `remote` (Fetch, Push, credential helpers).
- `path_tree.rs` is the byte-path tree shared by Status, Files, and commit detail. `files.rs` handles source, blame, and file history. `highlight/` provides syntax highlighting from a Helix runtime, by default the one `just runtime` installs under `~/.local/share/gritui/helix`. `watcher.rs` watches the repository and worktree for refreshes.
- GritUI supplies selection and confirmation; Grit supplies Git storage, locks, hooks, and transport.

## Conventions

### State and effects

- The reducer receives input, worker replies, and timer events. It describes redraws and effects. It doesn't open files, read the clock, send on channels, or spawn commands.
- Repository, file, highlighting, and clipboard work run on workers. An external editor gets exclusive terminal access; drawing resumes after it exits.
- Every background reply carries the generation, selection, or request identity needed to decide whether it still applies. An obsolete reply must not replace content or complete a newer request. Bounded queues need an explicit full or disconnect path.
- Hit rectangles, wrapping indexes, and viewport measurements are render data, kept outside application state. Geometry needed by an input handler is supplied before update.
- Tests live beside the code they exercise.

### Errors and Rust

- Use `Report<DomainError>` across fallible boundaries. Define categories with `thiserror`, attach path, ref, or operation context where the failure occurs, and keep the original cause through the worker reply. Show a short message for recoverable failures; print one fatal report after the terminal is restored.
- Put entry points first, then helpers in caller order. Prefer early guards, explicit state, and narrow borrows. Share code only when callers need the same semantics.
- No production `unwrap`, `dbg!`, `panic!`, `todo!`, or `unimplemented!`. An `expect` states an invariant. Every `unsafe` block has a `SAFETY:` comment.
- Comments record constraints and reasons. Use uppercase tags such as `SAFETY:`, `TODO:`, `FIXME:`, `TRADEOFF:`, and `TODO(grit):`.
- Keep config keys and on-disk formats (`~/.config/gritui/config.toml`, `~/.local/state/gritui/ui.toml`) compatible.
- The lint policy is in `Cargo.toml`; a local exception needs a reason.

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
