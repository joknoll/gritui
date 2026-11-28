# Grit evaluation

**Recommendation:** Keep the shipped backend for now. Grit's most valuable addition is a structured history preview, not a presumed speedup. Try native reword preview on disposable repositories first; swap the status path only if parity and latency justify it. Do not add a third permanent engine just to replace a few lines in one feature.

This worktree branches from `quality-pass` at `2ad650a`. The two standalone probes under `experiments/grit/` leave the application manifests and workspace lockfile unchanged. The candidate pins `grit-lib` 0.5.33 (MIT; declared Rust 1.95). The [library guide](https://grit-scm.com/docs/grit-lib.md) is a moving target; use [versioned rustdoc](https://docs.rs/grit-lib/0.5.33/grit_lib/) when coding against this pin. The public API is organized by domain, but 0.x minor upgrades may still require adapter changes.

## Implementation

| Area | Current path | Grit opportunity and limits |
| --- | --- | --- |
| Status | `repository::refresh` calls `asyncgit`'s gix status separately for working tree and index, then reopens with libgit2 for two rename diffs. | A single `repo.status().run(...)` returns staged, unstaged and untracked changes, rename pairs, index and operation/conflict details. It removes the adapter's duplicate scans and rename reconciliation if output matches. Use read-only options for passive refresh; default status can write index stat data and recover interrupted rewrites. |
| History and Files | `HistoryTraversal` owns an incremental libgit2 walk, ref labels, per-commit first-parent file counts, and a cursor. `files::file_history` checks every visited commit and its first parent for the selected path. | Grit has revision ranges, path and identity filters, commit-graph support and cancellation. That could replace the file-history scan and add better search. A `skip`/`max_count` API is not necessarily an incremental cursor; preserve graph ordering, first-parent semantics and pagination costs before swapping. |
| Reword and stacking | `repository::reword` spawns `git history reword` with a temporary message, executable editor script and stderr parsing. | `History::reword` yields an inspectable plan with old/new refs and replacement IDs, followed by an explicit apply. This can replace the subprocess and editor shim. Planning may write unreachable objects, and apply has worktree/branch scope checks and journal semantics. Compare signing, dirty worktrees and what happens if a ref changes between preview and apply. |
| Diff and selective staging | libgit2 diffs plus inherited hunk and per-line selection/reconstruction in `asyncgit`. | Grit has structured diff and hunk-selection APIs, useful for a new staging adapter. Hunk support alone is not parity for arbitrary line selection, binary files, raw paths, CRLF and no-final-newline. Keep the current path until byte-for-byte fixtures verify those operations. |
| Worktrees and conflicts | The Worktrees view is reserved. The app has a revert flow, not a general sequencer UI. | Typed worktree information and operation state can feed the existing reducer. Grit adds progress, cancellation and workspace snapshots, but file watching, scheduling and UX remain app responsibilities. Linked worktree listing does not require Grit. |
| Commits and transport | libgit2, streaming hooks, custom signing, Git credentials, and asyncgit fetch/push. | Keep these in the first experiment. A structured API is not proof of parity for GPG/SSH/X.509, SSH agent and proxy behavior, Git credential helpers, hook order, linked worktrees and post-write failures. Check Grit's transport features and runner policy separately. |

Keep Grit types inside the repository worker and translate to existing app messages and effects. A Grit adapter should receive explicit repository options, progress callbacks and cancellation rather than touch the terminal. Watcher rebuilding still performs a separate index/status scan, so a microbenchmark of the refresh function alone does not predict end-to-end improvement. The ticket app's `ticgit-lib`/gix contract and highlighter remain out of scope. A status-only swap would retain both libgit2 and gix elsewhere in the workspace; graph and binary-size savings require retiring actual callers.

## Ideas, in order

1. **Preview reword, reorder and split.** Show which commits and refs are replaced, whether any paths conflict, and whether the branch is checked out elsewhere. Scope to the current local branch by default and invalidate the preview if HEAD or refs change. Start with reword. Then add reorder and split using the same confirmation UI. Never force-push from this view.
2. **Absorb staged changes into earlier commits.** Show each hunk's suggested destination, why others were left unassigned, and the resulting ref movements. Confirm only the chosen assignments and leave the rest staged. [Grit history](https://grit-scm.com/docs/library/history/index.md) describes the plan/apply model and its merge restrictions.
3. **Make Worktrees useful.** List path, branch or detached HEAD, dirty state and paused operation. Jump to another checkout, open a new task worktree, or prune a missing one. Separate clean removal from destructive force removal. This is useful independently of the backend decision.
4. **Conflict workspace and guarded undo.** Show the base/ours/theirs versions and the available continue or abort actions. Start with undo for one recorded rewrite when refs and affected paths still match. Broader [workspace snapshots](https://grit-scm.com/docs/library/workspace-snapshot/index.md) can preserve index stages and sequencer state, but require an explicit object retention policy; do not silently store untracked files or overwrite later edits.
5. **Range review and cancellable file history.** Browse `main..topic` and `main...topic`, filter by file/author, and jump from a diff line to its introducing commit. Keep the existing generation checks and coalesce superseded requests; cancellation is an additional way to free the worker, not a replacement for reply identity. Keep change-id headers opt-in to avoid changing commits by default.

## Performance

Local current-backend timings, release probe using the workspace lock versions, Ryzen 5 5500U, Linux/btrfs, Rust 1.100.0. Each scenario checks the expected rows, warms three times and times 30 in-process refreshes including repo discovery and rename detection. Values are p50 / p95 in ms. The mixed case has a staged and subsequently edited file, a deletion, and an untracked file.

| Tracked files | Clean | Mixed |
| ---: | ---: | ---: |
| 100 | 4.38 / 5.75 | 4.21 / 5.26 |
| 10,000 | 50.48 / 53.82 | 49.52 / 51.46 |
| 100,000 | 490.77 / 517.82 | 483.83 / 492.41 |

**No local Grit timing or parity claim.** The candidate build is blocked here: registry TLS requests reset or time out, the crate archive downloads did not complete, and an offline resolution is missing `merge3`. The current sample establishes the cost to beat, not the size of a possible gain. Grit's own [benchmarks](https://grit-scm.com/docs/benchmarks/index.md) compare its CLI to C Git on different fixtures and hardware. One published table puts it at 48.37 ms vs Git's 95.48 ms for dirty 100k-file status, but 2.56 ms vs 1.93 ms on small clean status. Neither figure is directly comparable to the library timings above, and they do not establish a win for diff, history or this TUI.

After a side-by-side run, measure peak RSS, the first and subsequent status refreshes, first and deep history pages, and time from a watcher event to the first correct frame. Include a real repository clone, packed and loose objects, many refs, and deep directories. Reject any fast result that changes visible rows, selection, or index side effects. Before enabling a status adapter, add parity fixtures for renames, ignore modes, conflicted and unborn indexes, linked worktrees, submodules, sparse/split indexes and non-UTF-8 paths. A one-pass status model justifies an adapter only if it reduces measured work without losing these behaviors.

## Run

From the experiment worktree root:

```sh
export CARGO_TARGET_DIR=/var/tmp/tuigit-grit-target
cp Cargo.lock experiments/grit/current/Cargo.lock
cargo build --release --manifest-path experiments/grit/current/Cargo.toml
cargo build --release --manifest-path experiments/grit/candidate/Cargo.toml
experiments/grit/bench-status.sh "$CARGO_TARGET_DIR/release/probe-current" \
  "$CARGO_TARGET_DIR/release/probe-grit"
```

Use `-` as the second argument for baseline-only. `SIZES="100 10000" RUNS=15` gives a short initial run. The harness verifies the fixture's staged, deleted, modified and untracked rows before collecting timings; it does not validate rename parity. It creates and cleans up disposable repos. Neither app is launched. The current probe built and passed Clippy; both sources passed formatting, and the shell script passed `bash -n`.
