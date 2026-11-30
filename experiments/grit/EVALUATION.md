# Grit evaluation

**Recommendation:** Continue toward one Git engine for `tuigit`. Use the opt-in discovery and status slice to establish parity before making it the default. Reword preview remains the most promising new feature. Do not keep a third engine permanently just to replace a few lines in one operation.

This worktree branches from `quality-pass` at `2ad650a`. The probes under `experiments/grit/` compare the engines in standalone binaries. The application feature and candidate probe pin `grit-lib` 0.5.33 (MIT; declared Rust 1.95). The [library guide](https://grit-scm.com/docs/grit-lib.md) is a moving target; use [versioned rustdoc](https://docs.rs/grit-lib/0.5.33/grit_lib/) when coding against this pin. The public API is organized by domain, but 0.x minor upgrades may still require adapter changes.

## First slice

Commit `6547082` adds `grit-read` to `tuigit-git`. The feature uses Grit for startup discovery and the worker's passive status refresh. It preserves the existing reply shape and generation checks and leaves the watcher, diff and history readers, and all writes on the old backend. No Grit failure triggers a fallback. Repository-target environment overrides are rejected in this hybrid build so a read and a later write cannot be redirected to different repositories, indexes, or ref namespaces.

A paired run of `docs/quality-pass/walkthrough.sh` matched all 36 screens. Six additional normalized screens matched for staged rename, nested discovery, ignored and untracked-file modes, linked worktree, conflicts, and unborn HEAD. Both binaries rejected a bare repository; the Grit build rejected a `GIT_DIR` override before entering the terminal. A stale index stat fixture verified unchanged index bytes and mtime during Grit refresh. Formatting, all-target Clippy with and without the feature, build, 275 unit tests and one doctest passed on Rust 1.100.0. The all-feature workspace built and passed all-target `cargo check` on Rust 1.97.1. The local SSH signing patch was not included in either worktree build.

One config difference remains: with `status.renames=false`, the legacy build still shows one modified destination row for a staged rename, while the Grit build honors the option and shows a deletion and an addition. The `gix` version in the legacy backend looks up `merge.renames` for this part of status. Treat this as a compatibility decision before making the feature the default. Broader parity for submodules, sparse/split indexes, unusual paths, and rename similarity is not established.

## Implementation

| Area | Legacy path | Grit opportunity and limits |
| --- | --- | --- |
| Status | `repository::refresh` calls `asyncgit`'s gix status separately for working tree and index, then reopens with libgit2 for two rename diffs. | A single `repo.status().run(...)` returns staged, unstaged and untracked changes, rename pairs, index and operation/conflict details. It removes the adapter's duplicate scans and rename reconciliation if output matches. Use read-only options for passive refresh; default status can write index stat data and recover interrupted rewrites. |
| History and Files | `HistoryTraversal` owns an incremental libgit2 walk, ref labels, per-commit first-parent file counts, and a cursor. `files::file_history` checks every visited commit and its first parent for the selected path. | Grit has revision ranges, path and identity filters, commit-graph support and cancellation. That could replace the file-history scan and add better search. A `skip`/`max_count` API is not necessarily an incremental cursor; preserve graph ordering, first-parent semantics and pagination costs before swapping. |
| Reword and stacking | `repository::reword` spawns `git history reword` with a temporary message, executable editor script and stderr parsing. | `History::reword` yields an inspectable plan with old/new refs and replacement IDs, followed by an explicit apply. This can replace the subprocess and editor shim. Planning may write unreachable objects, and apply has worktree/branch scope checks and journal semantics. Compare signing, dirty worktrees and what happens if a ref changes between preview and apply. |
| Diff and selective staging | libgit2 diffs plus inherited hunk and per-line selection/reconstruction in `asyncgit`. | Grit has structured diff and hunk-selection APIs, useful for a new staging adapter. Hunk support alone is not parity for arbitrary line selection, binary files, raw paths, CRLF and no-final-newline. Keep the current path until byte-for-byte fixtures verify those operations. |
| Worktrees and conflicts | The Worktrees view is reserved. The app has a revert flow, not a general sequencer UI. | Typed worktree information and operation state can feed the existing reducer. Grit adds progress, cancellation and workspace snapshots, but file watching, scheduling and UX remain app responsibilities. Linked worktree listing does not require Grit. |
| Commits and transport | libgit2, streaming hooks, custom signing, Git credentials, and asyncgit fetch/push. | Keep these in the first experiment. A structured API is not proof of parity for GPG/SSH/X.509, SSH agent and proxy behavior, Git credential helpers, hook order, linked worktrees and post-write failures. Check Grit's transport features and runner policy separately. |

Keep repository handles and operation plans inside the worker. Reuse Grit value types where they fit; translate into app types for selection, review anchors, and preview state. A Grit adapter should receive explicit repository options, progress callbacks and cancellation rather than touch the terminal. Watcher rebuilding still performs a separate index/status scan, so a microbenchmark of the refresh function alone does not predict end-to-end improvement. The ticket app's `ticgit-lib`/gix contract and highlighter remain out of scope. A status-only swap would retain both libgit2 and gix elsewhere in the workspace; graph and binary-size savings require retiring actual callers.

## Ideas, in order

1. **Preview reword, reorder and split.** Show which commits and refs are replaced, whether any paths conflict, and whether the branch is checked out elsewhere. Scope to the current local branch by default and invalidate the preview if HEAD or refs change. Start with reword. Then add reorder and split using the same confirmation UI. Never force-push from this view.
2. **Absorb staged changes into earlier commits.** Show each hunk's suggested destination, why others were left unassigned, and the resulting ref movements. Confirm only the chosen assignments and leave the rest staged. [Grit history](https://grit-scm.com/docs/library/history/index.md) describes the plan/apply model and its merge restrictions.
3. **Make Worktrees useful.** List path, branch or detached HEAD, dirty state and paused operation. Jump to another checkout, open a new task worktree, or prune a missing one. Separate clean removal from destructive force removal. This is useful independently of the backend decision.
4. **Conflict workspace and guarded undo.** Show the base/ours/theirs versions and the available continue or abort actions. Start with undo for one recorded rewrite when refs and affected paths still match. Broader [workspace snapshots](https://grit-scm.com/docs/library/workspace-snapshot/index.md) can preserve index stages and sequencer state, but require an explicit object retention policy; do not silently store untracked files or overwrite later edits.
5. **Range review and cancellable file history.** Browse `main..topic` and `main...topic`, filter by file/author, and jump from a diff line to its introducing commit. Keep the existing generation checks and coalesce superseded requests; cancellation is an additional way to free the worker, not a replacement for reply identity. Keep change-id headers opt-in to avoid changing commits by default.

## Performance

Paired release probes on a Ryzen 5 5500U, Linux/btrfs, Rust 1.100.0. The legacy probe used the workspace's locked dependency versions; the standalone Grit probe pinned the same Grit release as the app with its own dependency resolution. Each scenario checks expected rows, warms three times, and times 30 in-process refreshes including repo discovery and rename detection. Values are p50 / p95 in ms. The mixed case has a staged and subsequently edited file, a deletion, and an untracked file.

| Tracked files | Legacy clean | Grit clean | Legacy mixed | Grit mixed |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 4.11 / 4.85 | 1.66 / 3.09 | 4.93 / 6.14 | 1.58 / 2.03 |
| 10,000 | 51.73 / 58.92 | 13.39 / 15.55 | 51.36 / 56.33 | 14.30 / 17.00 |
| 100,000 | 500.47 / 525.24 | 47.35 / 53.82 | 490.59 / 502.21 | 49.94 / 56.19 |

The mixed probes show about 3.6× lower median latency at 10k files and 9.8× at 100k. This is **synthetic backend time**, not TUI latency. The probe does not include the watcher scan, per-file diff, rendering, or interesting rename workloads. Grit's own [benchmarks](https://grit-scm.com/docs/benchmarks/index.md) compare its CLI to C Git on different fixtures and hardware; those results are not directly comparable.

Next, measure peak RSS, first and subsequent refreshes, first and deep history pages, and time from a watcher event to the first correct frame. Include a real repository clone, packed and loose objects, many refs, and deep directories. Reject any fast result that changes visible rows, selection, or index side effects without a deliberate compatibility decision. Build and replay evidence was saved under `/var/tmp/tuigit-grit.Ba7C1d`, including `paired-run.log`, `app-verify.log`, `app-msrv.log`, `app-msrv-build.log`, and the paired captures.

## Run

To try the app on a disposable checkout from the experiment worktree root:

```sh
cargo run --locked -p tuigit-git --features grit-read -- /path/to/disposable-repo
```

To compare the isolated refresh paths:

```sh
export CARGO_TARGET_DIR=/var/tmp/tuigit-grit-target
cp Cargo.lock experiments/grit/current/Cargo.lock
cargo build --release --manifest-path experiments/grit/current/Cargo.toml
cargo build --release --manifest-path experiments/grit/candidate/Cargo.toml
experiments/grit/bench-status.sh "$CARGO_TARGET_DIR/release/probe-current" \
  "$CARGO_TARGET_DIR/release/probe-grit"
```

Use `-` as the second argument for baseline-only. `SIZES="100 10000" RUNS=15` gives a short initial run. The harness verifies the fixture's staged, deleted, modified and untracked rows before collecting timings; it does not validate rename parity. It creates and cleans up disposable repos. Neither app is launched. Both probes built and passed Clippy. The sources passed formatting, and the shell script passed `bash -n`.
