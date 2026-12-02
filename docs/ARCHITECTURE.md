# Architecture

## Workspace

- `apps/gritui`: Git status, history, file browsing, and session-only review notes.
- `apps/ticgitui`: standalone `tiui` TicGit board with its own repository and ticket storage.
- `crates/gritui-highlight`: Helix runtime discovery and syntax highlighting as a
  Rust library and a standalone JSON-lines service.

The applications share a workspace and dependencies, not runtime state. GritUI
uses one exact, unmodified `grit-lib` Git revision from its manifest.

## State and work

Each application composes feature state in `app`, handles input and asynchronous
replies in a reducer, and renders from borrowed state. Reducer effects describe
work without performing I/O. `runtime` manages terminal input, timers, geometry,
worker queues, and external-editor handoffs. Replies carry a request, generation,
or selection identity so an old reply cannot overwrite a newer view. Queue
saturation and failures are surfaced rather than silently dropping work.

In GritUI, `app.rs` composes the state. `app/update.rs` routes messages and
collects effects, with input and completion handling in its submodules.
`app/chrome/` owns tabs, footer, and help; `app/diff/` and `app/notes/` supply
shared preview rendering. `app/history/` separates the commit list from the
commit detail and branch views. Status and Files keep their own feature state,
updates, and views. Status, Files, and commit detail share `path_tree.rs`.
It orders repository-relative byte paths, folds directory chains, and keeps
each row's payload with its node. Views format labels and supply viewport
measurements for navigation.

GritUI keeps Git config and object access off the reducer. The repository worker
serializes repository commands and replies, with separate workers for files and
highlighting and a watcher that triggers refreshes. Status mutations operate on
selected paths or reviewed diff coordinates. The app supplies selection and
confirmation policy; Grit supplies Git storage, locks, hooks, and transport.
`files.rs` handles source, blame, and file history, and `watcher.rs` discovers
watch roots and filters repository and worktree changes.

## Repository map

Under `apps/gritui/src/`, `repository.rs` exposes the repository interface.
`repository/protocol.rs` defines commands and completions, and `worker.rs` runs
and dispatches them. Operation-specific code lives alongside the worker:

| Module | Responsibility |
| --- | --- |
| `discovery`, `model` | Repository opening and shared status/diff values |
| `status` and its children | Status queries, exact staging, unstaging, and discard |
| `history`, `commit_diff` | RevWalk pagination, commit details, and stored diffs |
| `branches` | Branch inventory, checkout, rename, delete, and reset |
| `commit`, `revert`, `reword` | Commit editor preparation and approved writes |
| `remote` | Fetch, Push, and HTTP credential helper setup |

## Grit workarounds

The seven `TODO(grit)` markers track the conditions for removal:

| Where | Workaround | Upstream requirement |
| --- | --- | --- |
| `discovery` | Refuse paths whose repository identity cannot be represented safely. | Byte-preserving discovery and ownership checks. |
| `history` | Fold the first commit-message paragraph for branch and Files display. | Public pretty subject formatter with the same whitespace semantics. |
| `remote/http` | Skip the `git --exec-path` credential helper lookup probe. | Helper lookup that can opt out of the CLI probe. |
| `status` | Read rename settings separately from the app's untracked-file default. | Standalone status rename policy from config. |
| `status/bulk_stage` | Normalize collapsed raw-directory markers before decoding. | Encode the directory's trailing slash as part of the stored raw path. |
| `status/bulk_stage` | Use text for ignore lookup while preserving original bytes for index edits. | Ignore rules and lookups that distinguish non-UTF-8 paths. |
| `status/selected_path` | Use a literal pathspec built from the stored path. | Literal matching for tracked non-UTF-8 paths encoded with `storage_string`. |

## Verification

`just check` runs formatting with Rust 1.97.1, strict all-target Clippy with
Rust 1.100.1, and locked workspace tests and builds with Rust 1.97.1 in default
and all-feature modes. `CARGO_NET_OFFLINE=true` uses an already-populated cache.

The terminal walkthrough requires `hc`, `ti`, Git, and Python 3 on `PATH`. It
creates disposable Git repositories and isolates config and UI state. Capture
36 screens from each build and compare the normalized output:

```sh
scripts/walkthrough.sh /path/to/baseline/bin target/screens-before all
scripts/walkthrough.sh target/debug target/screens-after all
diff -ru target/screens-before target/screens-after
```

Git CLI behavior in an equivalent disposable fixture is the reference for Git
operations, independently of screen comparisons.
