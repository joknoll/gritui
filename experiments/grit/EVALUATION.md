# Grit evaluation

**Current state:** Grit is the only production Git engine for `gritui` and its `tuigit` compatibility command. The `grit-read` gate and the app's legacy dependencies are gone. The checkpoints below describe the earlier opt-in migration. The existing `tuigit-git/config.toml` and `tuigit-git/ui.toml` paths are unchanged.

This worktree branches from `quality-pass` at `2ad650a`. The probes under `experiments/grit/` compare the engines in standalone binaries. The application originally used `grit-lib` 0.5.33. It now uses the vendored MIT-licensed `grit-lib` 0.6.0 sources from exact upstream revision [`b209180`](https://github.com/gitbutlerapp/grit/commit/b20918055c4cb45b35f1c5d9e00ffea9b9cb6ba3), not a moving `main`. The standalone historical probes retain their own pins. The [library guide](https://grit-scm.com/docs/grit-lib.md) is a moving target; use the pinned source for API details. The public API is organized by domain, but 0.x minor upgrades may still require adapter changes.

The rebase to `b209180` takes upstream fixes for [invalid UTF-8 diff contents](https://github.com/gitbutlerapp/grit/issues/2596), [linked reftable branch listing](https://github.com/gitbutlerapp/grit/issues/2597), and [explicit push URL rewriting](https://github.com/gitbutlerapp/grit/issues/2598). The app now builds its single-path staged diff via public index and object APIs and uses public worktree diff rendering. Hunk labels may fall back to the app's default when a diff driver finds no match; the selected coordinates and source bytes still come from the same diff.

This is not a switch to an unmodified dependency. Keep the remaining patches where the public API cannot carry an approved target through a locked write, preserve the split index's shared bases, or distinguish a confirmed transfer from an incomplete or unknown outcome.

## First slice

Commit `6547082` adds `grit-read` to `tuigit-git`. The feature uses Grit for startup discovery and the worker's passive status refresh. It preserves the existing reply shape and generation checks and leaves the watcher, diff and history readers, and all writes on the old backend. No Grit failure triggers a fallback. Repository-target environment overrides are rejected in this hybrid build so a read and a later write cannot be redirected to different repositories, indexes, or ref namespaces.

A paired run of `docs/quality-pass/walkthrough.sh` matched all 36 screens. Six additional normalized screens matched for staged rename, nested discovery, ignored and untracked-file modes, linked worktree, conflicts, and unborn HEAD. Both binaries rejected a bare repository; the Grit build rejected a `GIT_DIR` override before entering the terminal. A stale index stat fixture verified unchanged index bytes and mtime during Grit refresh. Formatting, all-target Clippy with and without the feature, build, 275 unit tests and one doctest passed on Rust 1.100.0. The all-feature workspace built and passed all-target `cargo check` on Rust 1.97.1. The local SSH signing patch was not included in either worktree build.

One config difference remains: with `status.renames=false`, the legacy build still shows one modified destination row for a staged rename, while the Grit build honors the option and shows a deletion and an addition. The `gix` version in the legacy backend looks up `merge.renames` for this part of status. Keep Grit's config-respecting behavior at cutover. Broader parity for submodules, sparse/split indexes, unusual paths, and rename similarity is not established.

## Watcher on dev

With `grit-read`, the watcher discovers the repository with Grit, still watching the worktree root, per-worktree Git directory, common Git directory, and refs separately. Its rebuild loads the index and walks all visible untracked paths with the untracked cache skipped. It does not run full status, inspect HEAD diffs, pair renames, or write the index. The old libgit2 path remains for the comparison build. Neither build changes the debounce or the bounded delivery to the UI.

On Unix, both raw index paths and reversible Grit untracked paths retain their bytes. Worktree watch paths still pass the existing component and symlink checks. An embedded repository is a single directory entry, so its parents are watched, not its contents. Config reloads on rebuild; worktree `.gitignore`, repository `config`, linked `config.worktree`, and `info/exclude` changes request a rebuild. Global config and external exclude files are picked up on a subsequent rebuild, not independently watched. Parent-directory deduplication was not added.

Both feature builds passed the three existing watcher tests; the worktree fixture now opens the production discovery path for the selected build. The 20 Git-client walkthrough screens matched the legacy binary on dev. On a separate disposable PTY fixture, an external creation in `scratch/deep` appeared, the selected file diff updated after a subsequent edit, and deletion removed the row. Staging and resetting the index externally updated status; a directory with untracked rows hidden was still installed. Linux inotify coverage confirmed exclusion of ignored trees, symlink targets, and embedded repository contents, and inclusion of a non-UTF-8 directory. In-place ignore-file edits and a new configured excludes file rebuilt coverage. A linked-worktree fixture updated its own staged/unstaged counts and refreshed history on a new ref in the common directory without watching the primary worktree directory.

Separate cold-start status fixtures matched tracked dirty submodule rows and suppression with `submodule.<name>.ignore=dirty`. Grit reported the visible tracked edit on cone sparse (`sdir`) and split (`link`) indexes where legacy's watcher reported an unsupported mandatory extension and the status pane stayed empty. Index bytes stayed identical across the checks. The watcher is byte-safe, but status and action parity for non-UTF-8 paths is **not** established: Grit reports a reversible stored path for an untracked name, but its staged diff turned the same name into a replacement character (`grit-lib/src/diff/core.rs`, index-to-tree path construction). Neither the status UI nor legacy actions can treat those representations interchangeably. Keep this open for cutover.

### External write to first correct TUI status frame

On dev: Intel i7-10700T, Linux/ext4, C Git for fixture setup only, Rust 1.100.1 for all three release builds. Legacy and Grit status-only are `a77e2e4`; Grit status+watcher is this slice. The PTY program in `bench-tui.py` starts the same 120×34 terminal with isolated config/state and pins the observer and app to CPUs 2–5. Each app stays open for a round: three warmups and 20 measured edits plus 20 measured creations, then the variants rotate for the second round. Each sample waits for the terminal emulator to show both the correct item count and the file's `M` or `A` marker in the Unstaged pane. Resets wait for a clean frame between samples. No refresh key is sent. p50 / p95 in ms (40 samples per operation and variant):

| Fixture | Operation | Legacy | Grit status only | Grit status + watcher |
| --- | --- | ---: | ---: | ---: |
| Lexington, 5,665 files | Edit tracked | 575.38 / 585.48 | 426.60 / 433.43 | 424.49 / 432.93 |
| Lexington, 5,665 files | Create file | 625.26 / 672.08 | 473.75 / 526.50 | 472.40 / 483.39 |
| Synthetic, 100,000 files | Edit tracked | 607.05 / 656.90 | 308.64 / 315.63 | 308.25 / 318.07 |
| Synthetic, 100,000 files | Create file | 955.17 / 1006.65 | 660.52 / 672.28 | 512.20 / 566.84 |

Status accounts for nearly all of the tracked-edit improvement. On creation, the new watcher removed another 148 ms from the synthetic median relative to status-only (22%); it had little effect on the Lexington median. Relative to legacy, the synthetic median improved about 2.0× for edits and 1.9× for creations. This measures the whole path to a correct status pane, not the duration of the watch rebuild in isolation.

The Lexington clone is `2102c12f225c2ce669afd0d4181848e49a8ba490` (235 MiB worktree, one 361 MiB pack, four refs). The large synthetic fixture has 100,000 tracked small text files in 1,100 directories (395 MiB worktree disk usage). Only one file changes per sample. The edit normally needs no watch rebuild; a creation in the same watched directory does. This includes filesystem notification, the 150 ms debounce, the 50 ms runtime polling interval, any watch rebuild, the refresh, and PTY scheduling and parsing. It does not time startup, interactive input, physical display, or completion of syntax/diff rendering. The observer is scheduled with the program; the shared dev host is not a latency-isolated environment. These timings do not imply the status microbenchmark's 10× improvement on screen.

Reproduce on dev from the watcher milestone, using a new disposable directory for `D`:

```sh
D=$(mktemp -d /var/tmp/tuigit-pty.XXXXXXXX)
export CARGO_TARGET_DIR="$D/target"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

git worktree add --detach "$D/base" a77e2e4
(
  cd "$D/base"
  cargo +1.100.1 build --locked --release -p tuigit-git
  cp "$CARGO_TARGET_DIR/release/tuigit" "$D/tuigit-legacy"
  cargo +1.100.1 build --locked --release -p tuigit-git --features grit-read
  cp "$CARGO_TARGET_DIR/release/tuigit" "$D/tuigit-status"
)
# Invalidate the workspace package fingerprint when switching worktrees with a shared target.
cargo +1.100.1 clean --release -p tuigit-git
cargo +1.100.1 build --locked --release -p tuigit-git --features grit-read
cp "$CARGO_TARGET_DIR/release/tuigit" "$D/tuigit-watcher"
sha256sum "$D"/tuigit-*

git clone --no-local /home/dev/repos/lexington "$D/lexington"
test "$(git -C "$D/lexington" rev-parse HEAD)" = 2102c12f225c2ce669afd0d4181848e49a8ba490
git init -qb main "$D/synthetic"
python3 - "$D/synthetic" <<'PY'
from pathlib import Path
import sys
root = Path(sys.argv[1])
for d in range(1000):
    directory = root / f"d{d // 10:03}" / f"s{d % 10:02}"
    directory.mkdir(parents=True)
    for f in range(100):
        (directory / f"f{f:03}.txt").write_text("latency fixture\n")
PY
git -C "$D/synthetic" add .
git -C "$D/synthetic" -c user.name=Fixture -c user.email=fixture@example.invalid \
  -c commit.gpgsign=false commit -qm Initial
uv venv "$D/pty-env"
uv pip install --python "$D/pty-env/bin/python" pyte==0.8.2 wcwidth==0.9.5
for spec in "lexington lexington-aelen/README.md" "synthetic d000/s00/f000.txt"; do
  read -r repo tracked <<< "$spec"
  taskset -c 2-5 "$D/pty-env/bin/python" experiments/grit/bench-tui.py \
    "$D/$repo" "$tracked" "$D/tuigit-legacy" "$D/tuigit-status" "$D/tuigit-watcher" \
    > "$D/latency-$repo.csv"
done
git worktree remove "$D/base"
```

**Dev checkpoint:** Watcher and paired PTY latency measurements complete. Raw samples, build and fixture logs, and screen captures are in `/var/tmp/tuigit-grit-dev` (`latency-*.csv`, `watcher-check.log`, `watcher-verify.log`, `status-parity.log`, `walk-{legacy,watcher}`). Next: history/graph and diff readers. No write path has been ported.

## Branch inventory on dev

The opt-in branch picker reads refs, tip commits, HEAD, and resolved upstreams through Grit. It retains local-before-remote ordering and displays a symbolic remote HEAD as a row; a missing upstream is not shown as available. The primary and linked-worktree fixtures matched their paired branch and history screens, including packed branches, remote HEAD, a custom tracked branch, and a gone upstream. Captures are in `/var/tmp/tuigit-grit-dev/refs-{before,after}`. Branch writes and history traversal are still legacy at this checkpoint.

## File readers and history ordering on dev

The opt-in Files worker now uses the Grit index for membership, retaining the existing source size, symlink, and text checks. File history walks from a single tip and compares the literal file's object id with each commit's first parent, including when the commit being displayed is a merge. It does not use path-limited log simplification, and mode-only changes still do not make a history row. Blame uses Grit's committed attribution and maps the exact displayed worktree bytes onto it without running clean filters. Both builds passed the three existing Files tests. A paired PTY fixture matched the file-history screen for a literal `a[1]:name.txt` through a merge and matched the dirty blame line text and commit ids for mixed LF/CRLF and a missing final newline. Grit also retained the original author of an unchanged final line where legacy left the author blank. The worktree and index bytes were unchanged (`files-verify.log`). All 36 walkthrough screens matched using isolated `ti` 0.3.1 and a scratch copy of the harness that waited for diff content rather than its title on the two asynchronous diff screens (`strict-{legacy,files}`).

Do not swap the main graph walk or history search to the available default stream. In Grit 0.5.33, `revwalk/queries.rs::rev_walk_list_supports_stream` rejects graph ordering. `rev_list.rs::date_order_walk` seeds even explicit ancestor tips into the heap before waiting for descendants. A four-commit fixture with a tag on a clock-skewed ancestor emitted that ancestor before its child with both `Default` and `DateOrderWalk`. `Topo` is parent-safe but groups a branch before returning to an independent newer tip, differing from libgit2's newest-eligible-first order. Both ordered modes happened to match the 348-commit Lexington clone, so that clone alone would miss the regression. `RevWalk::independent` is not a cheap preprocessing step for many refs: `merge_base.rs::independent_commits` caches each tip's ancestor closure and compares tip pairs. The narrow gap is a commit-graph-aware, strictly child-before-parent, date-priority walk that can retain traversal state for paging. Graph/search stay on legacy, not skip/limit replay or an app-owned Git graph reimplementation. The probe, fixtures and output are `graph-compare.rs`, `graph-order/` and `graph-compare.log` in the dev scratch directory.

## Committed diff reader on dev

The opt-in History and Files diff panes now load a literal path against the first parent through Grit, including the untracked third parent of a listed stash. The worker still returns the existing display and review-anchor shapes. A disposable comparator matched the full legacy result, including hunk hashes, line sides and coordinates, and sizes for a root addition, a deletion, binary content, `a[1]:name.txt`, CRLF mixed with LF, invalid UTF-8 in blob content, missing final newlines, and tracked and untracked stash paths (`commit-diff-compare.log`). All 36 normalized walkthrough screens matched the Rust 1.97.1 candidate (`strict-commit-diff-msrv`). The locked workspace build and tests passed on 1.97.1 with only the pre-existing X.509 end-to-end test skipped because `gpgsm` was absent. Workspace all-target, all-feature Clippy passed with 1.100.1; on 1.97.1 the same invocation stops on an unrelated `duration_suboptimal_units` lint in `apps/tuigit-git/src/app.rs`. This slice does not change the status diff, graph/file-list walk, review serialization, or writes.

The History pane now uses Grit for first-parent changed-file rows, while keeping libgit2's graph cursor and commit metadata. The tree diff does not pair renames. File type changes keep their legacy delete/add rows, and the UI keeps its existing lossy display for non-UTF-8 paths. A paired PTY matched the primary, linked and unborn worktree frames, including root additions, merge changes, a rename, a symlink type change, a literal path diff and a non-UTF-8 filename. The terminal restored canonical input and echo, refs/config/index and worktree contents were unchanged, and neither binary invoked the failing `git` stub (`history-rows-verify.log`). A separate tree probe matched gitlink rows and both regular-file/symlink transitions after the delete/add adaptation (`history-type-pairs.log`). All 36 normalized walkthrough screens, locked Rust 1.97.1 workspace builds and tests in both feature configurations, formatting and 1.100.1 all-target Clippy passed. This does not add raw-path selection to History or change graph ordering.

The committed diff reader now escapes a literal filename such as `grit+pathhex:ff` before passing it to Grit. The paired PTY showed the actual file's content, rather than a blank diff or the contents of the raw byte path, in primary and linked worktrees (`commit-literal-verify.log`). A pinned API probe still returned no rows for the scoped literal `grit+pathhex:abcd/child` inside a directory with that prefix, even though a whole-tree diff contains its correctly encoded path (`grit-file-path-probe.log`). That pathspec traversal gap is separate from the loss of raw path identity in the UI.

## Reword preview on dev

The opt-in path prepares a real `History::reword` plan scoped to `HEAD`, preserves empty descendants, and keeps the plan in the repository worker. The modal shows the selected old commit, affected count, and expected tip and ref, not unsigned replacement IDs. Cancel leaves refs unchanged; confirmation consumes a matching preview token. The worker checks live HEAD, expected refs and linked-worktree occupancy, then `History::apply` enforces the ref compare-and-swap. Grit 0.5.33 signs during planning, so signed confirmation replans only after checking the old targets and rejects any change in the approved scope and commit list before applying. Reword does not add new hooks: the legacy `git history reword` did not run `post-rewrite` in the paired fixture.

The first real SSH fixture failed with `user.signingkey=~/.ssh/fixture_ed25519`. In 0.5.33, `signing.rs::home_dir()` reads `HOME` from `Environment::empty()`, so the documented `~/` expansion does not happen. A signing-only Grit handle injects the resolved path to the same configured key in its in-memory environment. It does not write either Git config or process environment. Preserve this behavior when moving ordinary commit/amend; the original checkout's separate signing fix was not touched.

Disposable PTY runs covered cancel, dirty-tree success, a linked worktree, externally moved HEAD, signer refusal, SSH with `~/`, OpenPGP and X.509. Successful signed runs verified all three replacement signatures with C Git outside the app. The fixtures kept backup refs, tags, an empty descendant, and exact config, index and worktree bytes. Reword issued no `git` subprocess under a failing stub, and the terminal returned to canonical input with echo on after success, cancellation and failure. All 36 walkthrough screens matched (`strict-reword`). A signed Fedora `gnupg2-smime` RPM was downloaded, verified and extracted under the dev scratch directory, not installed. With its `gpgsm` on PATH, locked Rust 1.97.1 workspace tests passed in both feature configurations (275 unit tests and one doctest each); 1.100.1 all-target Clippy passed. Evidence: `reword-verify.py`, `reword-final.log`, `reword-clippy.log`, and `gpgsm-download.log`.

## Branch writes and cutover gaps on dev

The opt-in branch picker now uses Grit for create-without-checkout and safe local delete. Plain creation does not set upstream or touch HEAD. Safe delete uses the resolved upstream, falls back to HEAD when the upstream is gone, refuses branches checked out in another worktree, and verifies the ref value it deletes. A disposable PTY with packed refs proved these cases, including refusal when a branch was merged into HEAD but not into its existing upstream, and deletion of only the selected branch's config section. Exact index and worktree bytes stayed unchanged. Neither action invoked a failing `git` stub. The existing plain-create test now goes through the production mutation dispatch. Both locked Rust 1.97.1 workspace test runs, the all-feature build, 1.100.1 all-target Clippy, and the 36-screen walkthrough passed (`branch-edit-{final,verify,clippy}.log`).

Remaining cutover gaps at the 0.5.33 pin:

| Slice | Evidence and requirement |
| --- | --- |
| History graph and search | The clock-skewed explicit ancestor fixture above changes visible order. Graph-enabled `commits_stream` is unavailable. Need a stateful, date-priority, child-before-parent walk across refs, not skip/limit replay. |
| Branch checkout | `Checkout::switch` trusts the OID in `SwitchMode::Existing` and attaches HEAD by name after updating checkout state. Passing an older resolved OID after the branch moved succeeded, leaving `HEAD:file=two` but `:file=one`. The expected branch tip needs to be checked within the checkout transaction; a mismatch should leave HEAD, the index and worktree unchanged. Existing fixture: `branch-write-probe.rs` (`switch` case) and `branch-write-probe.log`. |
| Branch rename | `porcelain/branch.rs::rename_branch` treats distinct case-folded refs with equal OIDs as the same branch. Renaming `topic` to existing `Topic` with `force: false` succeeded and removed `topic` on this case-sensitive filesystem. Need no-force collision detection that distinguishes separate refs. |
| Create with tracking | With fetch refspec `+refs/heads/actual:refs/remotes/origin/renamed`, `Branches::set_upstream` wrote `refs/heads/renamed` as `branch.<name>.merge`; C Git wrote `refs/heads/actual`. `branch_tracking.rs::upstream_config_for_branch_ref` splits the destination name rather than reverse-mapping the configured fetch refspec. The three branch probes made no network calls (`branch-write-probe.log`). |
| Status diffs and file actions | The local patch below fixes staged path identity and moves the staged diff read to Grit. Worktree diffs and file actions still use `asyncgit`. Grit's scoped working-tree diff can miss exact raw paths, and `porcelain/restore.rs::restore_paths_with_lock` refuses index-only restore with conflict stages and leaves untracked paths untouched, unlike the legacy reset-index and discard contracts. |
| Stage all | With both engines, staged blobs, modes and deletion rows matched for ordinary files, raw names and tracked-only conflict resolution. For stage-all including untracked paths, Grit wrote a new mode-160000 entry for an unregistered nested repository that libgit2 skipped. `StageOptions` has no policy to skip those gitlinks while still staging normal untracked files (`stage-all-{probe,edges}.log`). |
| Individual lines | `HunkSelection::ranges` addresses only new-side line numbers, with no way to identify an individual deleted row. `porcelain/hunk_select.rs` rejects ranges on the staged side. The legacy UI also unstages selected lines and discards line changes. Need exact, stale-checked line identities for both sides rather than widening a selection to a hunk. |
| Commit and amend | `CommitScope::Staged` fits the index requirement. But `CommitRequest::hooks` can skip verifying hooks only; `prepare-commit-msg` still runs inside commit, after pre-commit. Tuigit streams it before the editor opens, then streams pre-commit, commit-msg and post-commit on submit. Grit's hook output mode is capture or inherit, and the request lacks an expected amend OID from the editor. The migration needs a split hook phase with streamed output, and an expected-tip check inside commit, not a second prepare hook or a preflight-only compare. |
| Reset | `Checkout::reset` can do soft/mixed, but `ResetOptions` does not bind the operation to an approved branch/tip or check that the target is its ancestor. It also clears replay/merge state and writes `ORIG_HEAD`. The TUI only resets an attached branch with no operation in progress to an earlier commit. A dirty paired fixture matched soft index bytes, mixed staged entries and worktree bytes. Grit created `ORIG_HEAD` in both modes; libgit2 left it absent (`reset-side-effects.log`). |
| Revert | `Merge::revert_commit` commits immediately on clean apply. In a paired clean-tip fixture, libgit2 staged the inverse and left `REVERT_HEAD` and `MERGE_MSG`; Grit `start_sequence` with `no_commit` staged the same inverse but cleared replay state and rejected `abort_sequence` with `NoReplayInProgress`. Tuigit opens an editor after staging and must also support abort without committing (`revert-state-probe.log`). On a conflict the Grit sequence did preserve matching conflict stages and abort restored the contents, but its state included `sequencer` and `ORIG_HEAD` in addition to the legacy `REVERT_HEAD` and `MERGE_MSG` (`revert-conflict.log`). |

A standalone local transfer probe fetched and pruned branches and tags with explicit two-pass refspecs, and pushed only to a disposable bare endpoint. It verified the pre-push payload, no remote ref/object writes on hook refusal, three transferred objects on success, and the updated tracking ref, under a failing `git` stub (`local-transfer-probe.log`). This is not an app transport port. `RepositoryRemotes::fetch_all` skips configured `skipFetchAll` remotes and continues after per-remote failures, unlike the current loop, so an adapter cannot just substitute that call. A paired local fetch with a moved tag found that Grit kept the old tag by default; forcing only the explicit tag pass matched all legacy tracking and tag refs. Even with matching refs, `Remote::fetch` for the named local remote left `FETCH_HEAD` absent while legacy wrote it (`fetch-side-effects.log`). This still needs a way to preserve the on-disk fetch result.

The current pin has no HTTP client enabled in Tuigit. Its default ureq factory uses a helper provider that can run `store`/`erase`, whereas the existing libgit2 credential lookup uses `CredentialHelper::execute()` (`get`). Enabling the feature alone does not preserve credential side effects. For push, `Remote::push` can gate the ref updates on `pre-push`, but the default hook route only captures or inherits output, and success output is not returned in `PushOutcome`. Tuigit streams both channels into its operation pane. A push port needs a streaming hook boundary plus verified remote selection, progress, tracking writes and SSH/HTTP auth and proxy behavior. No authenticated network endpoint or shared remote branch was used for these probes.

The dependency tree still includes `asyncgit`, git2/libgit2, and gix (`dependency-tree.txt`); this is not a cutover. The failing-stub checks are scoped to the migrated operations and isolated probes, not the entire client.

### Branch rename and tracking on the 0.6.0 revision

Grit now creates Tuigit branches, including ones with upstreams, and renames local branches in the opt-in build. Checkout is still a separate legacy operation and leaves a newly created branch in place if checkout fails. No-force rename distinguishes separately stored `topic` and `Topic` even when they have the same tip. It preserves branch config and reflogs and retargets attached HEADs. Those effects are not jointly atomic. The tracking patch reverses the fetch refspec rather than assuming a remote name and source branch from the destination spelling.

A branch-picker PTY renamed the checked-out branch without changing index or worktree contents, then created and checked out a tracking branch whose local remote-tracking ref was `refs/remotes/origin/renamed` and whose remote source was `refs/heads/actual`. A disposable probe also covered loose, packed and reftable collisions, destination lock refusal, linked worktree HEAD, exact and wildcard fetch mappings, and unmapped, excluded and ambiguous refspecs. No PATH `git` calls were recorded. True case-insensitive ref storage was not tested. Locked Rust 1.97.1 build/tests, Rust 1.100.1 all-target Clippy and 36 normalized walkthrough screens passed. Evidence: `/var/tmp/tuigit-grit-dev/engine-drafts.jXoluM/branch-verify.YdaiuF/{verify,pty}.log` and `branch-{build,test,default,clippy,walk}.log` in its parent.

### Status-to-diff path identity checkpoint

On Unix, commit two regular files named `b"same-\xfe"` and `b"same-\xff"` with identical contents. Change both to the same new contents and stage them. With Grit 0.5.33, `repo.status().run` with `write_index: false` reports two staged `Modified` entries with identical `old_path`, `new_path` (`"same-�"`), `old_oid`, and `new_oid`. The raw bytes in `git diff --cached --raw -z` are distinct. The staged diff in `diff/core.rs::diff_index_to_tree_flatten` keys paths by `String::from_utf8_lossy`; the cache-tree path also emits lossy paths. Neither blob IDs nor row order provide a supported path identity.

In the same fixture, also track a literal file named `grit+pathhex:73616d652dfe`, the storage spelling of `b"same-\xfe"`, then give each file a distinct unstaged change. `StatusModel::unstaged` correctly distinguishes the raw paths and the literal via storage encoding, and status preserves the source and destination of a normal staged rename. But `Diff::files` with `DiffTarget::IndexVsHead` and `:(top,literal)grit+pathhex:73616d652dfe` returned the literal file's staged hunk, not the raw file's. Scoped `WorktreeVsIndex` found the first raw file, but returned no rows for the second raw file or the escaped literal. Two colliding untracked display names also retained distinct bytes in status but had no `WorktreeVsIndex` hunks. A read-only PTY check of the unchanged `grit-read` build separately confirmed that selecting the encoded raw row opens the literal file's unstaged diff via the legacy reader. The probes made no repository writes or `git` subprocess calls, and the PTY restored the terminal. Reproduction source and logs: `/var/tmp/tuigit-grit-dev/raw-status-repro.KoFpFI/{status-paths.rs,reproduce.py,result.log,check-app.py,app.log}`.

Reported the staged path collision upstream as [#2595](https://github.com/gitbutlerapp/grit/issues/2595).

#### Tuigit-local fix at the same pin

The first vendor import was the published MIT-licensed 0.5.33 crate (`be0b4abcd4083781de92a43667b5ee97b5ddc5a1`). Its local diff changes preserved stored path identities in both index-to-tree walks and exposed an exact byte-path lookup for staged diffs. The opt-in Status diff pane uses that lookup instead of interpreting the selected filename as a pathspec. It uses the rename destination's single-path diff as before, while Status keeps both names for note reconciliation. Worktree diffs still use libgit2 but now receive the exact decoded bytes in literal mode. The worktree editor receives the decoded filesystem path, not its label.

Verified the published two-file repro against the patch: two separate staged entries with distinct stored paths, even though the blob pairs are identical. A seven-staged/seven-unstaged PTY fixture selected both raw names, their literal storage lookalike, a literal reserved-prefix directory child, a staged rename, two non-UTF-8 untracked names and a glob-like name alongside its lookalike. It showed the expected contents, passed the exact raw path to `hx`, restored the terminal, and preserved the repo byte-for-byte under a failing `git` stub. Legacy Status writes refuse paths they cannot represent. Staged line and hunk writes also check that the legacy patch agrees with Grit's body and coordinates before handing it to the existing writer. A separate PTY verified that both feature configurations unstage only the requested line or hunk, with identical index content and the worktree unchanged. Evidence: `/var/tmp/tuigit-grit-dev/patched-path-probe.log`, `exact-pty.xyo8Q5/{result,partial}.log`, and `exact-grit-{final,clippy}.log`. No staging operation has moved to Grit yet.

#### File contents that look identical

The worktree audit found a different loss of identity: structured diff decoded file contents before comparing them, so changing `b"\xfe\n"` to `b"\xff\n"` produced no hunks. The local structured diff patch distinguishes invalid bytes during line alignment and renders the original line text afterward. The staged reader also preserves the legacy separate removal and addition for a file-type change. A paired PTY compared legacy, the previous Grit build, and the patched build for the one-byte edit, literal replacement characters with mixed line endings and a missing final newline, and a regular-file-to-symlink change. All three patched staged diff panes matched legacy, with unchanged repository bytes and mtimes, terminal restoration, and no `git` subprocess (`/var/tmp/tuigit-grit-dev/invalid-grit.w137KZ/result.log`).

The full working-tree diff is still legacy. Grit's exact metadata rows can load live contents, but its pathspec frontend can miss raw paths. Worktree entries cannot be passed to the stored-object diff loader because the new blob need not exist in the object database. Untracked views also need raw bytes rather than clean-converted content, and ordinary conflict rows have no legacy hunks. The isolated audit is in `/var/tmp/tuigit-status-diff-audit.Cz8aZdlr/`.

#### Exact whole-file unstage and stage deletion

The opt-in build now uses Grit to unstage a selected file and to stage a selected worktree deletion. The worker remembers the exact Status selection, checks it against the index held under `index.lock`, and publishes the edit through the same lock without running `post-index-change`, matching the legacy writer. Unstage compares HEAD with the Status snapshot, then restores the selected path's mode and blob from that snapshot or removes a staged addition. A rename action still acts on the destination only. Stage deletion rechecks that Grit reports the selected path as deleted instead of interpreting a filename as a pathspec. The HEAD and worktree checks are snapshots; the index lock does not prevent another process from changing HEAD or recreating a file after the check.

Nineteen PTY cases checked exact index entries, unchanged worktree, refs and config, terminal restoration, and no `post-index-change` or PATH `git` calls. They covered raw names and a literal storage lookalike, a glob-like name, staged additions/deletions and a rename destination, linked worktrees, unborn HEAD, sparse and split layout, and a held index lock. An API probe also refused changed HEAD, a changed selected entry, stale generation, a recreated file, a conflict, and a file/directory collision. It preserved a competing update to an unrelated index entry and staged exact deletions for a reserved-prefix directory child, a gitlink, and a path whose leading directory was replaced by a symlink. Evidence: `/var/tmp/tuigit-grit-dev/index-edit-pty.log` and `index-edit-race.0HF4ma/run.vo40Fu/result.log` in the same directory. Locked Rust 1.97.1 builds/tests, Rust 1.100.1 Clippy, formatting and 36 normalized walkthrough screens passed.

Independent staged-read checks matched Git for sparse, split, linked, and unborn cases, and matched legacy on all 20 Git walkthrough screens. Split-index reads previously preserved the bytes but refreshed the shared backing index's mtime and ctime (`/var/tmp/tuigit-grit-dev/exact-verify.rQAKx7lN/edges.log`). The local patch now opts passive Status, staged Diff, tracked Files inventory, and watcher index loads out of this timestamp write. A paired PTY verified the previous touch and the corrected timestamps/bytes through Status, staged Diff, and an external-file watcher refresh, and both split-index mutations still preserved the split layout (`/var/tmp/tuigit-grit-dev/passive-split-probe.lguhiQ/result.log` and `passive-split-write.log`). Default load and writer expiry policies are unchanged. Staging new or modified content, resolving conflicts, directory/all operations, discard, and partial staging still need their own migration. No migrated file operation retries through the legacy writer.

#### Upstream #2595 fix and remaining vendor patches

`vendor/grit-lib` is built from the package produced at upstream [`6c0ca7d`](https://github.com/gitbutlerapp/grit/commit/6c0ca7d8ce5b3bef81f26d8992ca5f326480a3a9), which fixes the raw filename collision in both index-to-tree walks. Tuigit no longer carries those overlapping changes. The separate sparse-directory fallback still needs to strip the directory marker after decoding and look up tree components by their exact bytes.

Other local changes still provide literal byte-path comparisons for staged selection and rechecking a deletion, preserve invalid UTF-8 distinctions during structured line comparison, publish locked file edits without introducing an index hook, and suppress split-index timestamp changes during passive reads. Two 0.6.0 compatibility re-exports preserve the existing commit-subject formatting and rename configuration policy. The SSH `~/` signing workaround is in Tuigit, not the vendor patch. The older checkout, reset, and cursor probes describe the tested 0.5.33 behavior, not a 0.6.0 retest.

The revision change passed locked Rust 1.97.1 workspace builds and tests with and without Grit, Rust 1.100.1 all-target Clippy, and all 36 normalized walkthrough screens. The original raw/literal staged-selection fixture, invalid-byte and type-change diffs, passive split-index timestamps, and 19 exact index-write checks passed under the PATH Git stub. Reword also passed cancel, stale-target and signer-failure checks and real SSH (`~/`), OpenPGP and X.509 signing. Evidence: `/var/tmp/tuigit-grit-dev/upstream-6c0ca7d.acilYD/{build,clippy,walk,exact,invalid,split,writes,reword,x509}.log`.

#### Worktree diff pane

The opt-in build uses Grit for both Status diffs. The Unstaged pane reads the selected byte path from the live worktree, with no rename pairing or pathspec matching. It keeps a single visible child preview for a collapsed untracked directory, but that preview is not a file write target. The existing display and review-anchor models are unchanged.

Partial stage, unstage, and discard still use the legacy writer. The worker requires a current file selection and rechecks the displayed patch before invoking that writer. It compares hunk hashes, body positions, line kinds and rendered content with libgit2's exact-file diff. The legacy writer also refuses patches addressed to descendants. These checks reject visibly stale or mismatched selections; they do not lock the worktree across a legacy write.

Disposable PTY checks passed for all six hunk and line actions, a changed patch during discard confirmation, a collapsed directory, a raw name, and a literal storage lookalike. They checked the selected index/worktree effect, terminal restoration, and no PATH Git calls. The 36 normalized walkthrough screens matched the previous milestone. Locked Rust 1.97.1 builds/tests and Rust 1.100.1 all-target Clippy passed. Evidence: `/var/tmp/tuigit-grit-dev/worktree-pane.GHzHcwjS/`.

#### Reset audit

A 0.5.33 files-ref probe prepared a dereferencing HEAD update while holding `HEAD.lock` but not the branch lock. A separate Grit ref writer acquired the branch lock. With an OID expectation, a different tip was rejected at commit, but an alias resolving to the same OID was accepted; with a symref expectation, a different branch tip was accepted. A safe reset needs both the expected symbolic HEAD and the expected direct branch tip protected and rechecked together. Mixed reset also needs a coordinated ref/index write: in the probe, index-first left a changed index on ref rejection, and ref-first left a moved ref on index replacement failure. Do not treat a preflight read as a transaction guard. Evidence: `/var/tmp/tuigit-grit-dev/reset-audit.L9Zeti/{probe.rs,races.log,evidence.log}`.

### Minimal history cursor reproduction

Two four-commit fixtures seed a local branch, a remote-tracking ref, and a tag on an ancestor whose committer date is newer than its child's. With and without an on-disk commit-graph, libgit2 `TOPOLOGICAL | TIME` and C Git `--date-order` both yield `Tip, Other, Child, Ancestor`. Grit `Default`, `DateOrderWalk`, and the default stream all put `Ancestor` before `Child`. On the shared-parent fixture, `independent()` removes the explicit ancestor tip, but the default stream still puts the ancestor first. `Topo` keeps children before parents but visits `Child` ahead of the newer eligible `Other`. `commits_stream` with `graph: true` returns `Ok(None)`.

The missing API is a resumable iterator over explicit commit tips that emits each commit once, after its reachable children, picking the newest eligible commit by committer time with a documented tie-break. It should use the commit-graph when available and resume without traversing previous pages again. This probe checks ordering across two pages, not performance or equal-time parity. Re-run with `bash /var/tmp/tuigit-grit-dev/history-walk-probe.o3miED1H/run.sh`; `probe.rs` is alongside it and the verified output is in `run.UBFSTsVX/results.log`.

### History traversal-only page measurements

Warm dev probe, 10 alternating process pairs after two warmups, CPUs 2–5, Rust 1.97.1 debug libraries. The probe asks for 200 ordered OIDs per page from HEAD and verifies identical OIDs on these two fixtures. Legacy keeps the cursor and measures a deep page **after** consuming the intervening commits; Grit `DateOrderWalk` makes a fresh `rev_list` call with skip and max_count. Times exclude repo open, display, commit details and changed-file counts. Peak RSS is the highest process `VmHWM` in the samples for each variant, not TUI memory.

| Fixture | Offset | Legacy first / deep median ms | Grit first / deep median ms | Legacy / Grit peak RSS KiB |
| --- | ---: | ---: | ---: | ---: |
| Lexington (348 commits reachable from HEAD) | 200 | 9.337 / 0.033 | 44.724 / 41.485 | 14,128 / 18,288 |
| 50,000 linear packed commits with commit-graph | 20,000 | 644.201 / 0.036 | 517.216 / 508.893 | 45,300 / 49,644 |

The Grit mode can win the first page on a large graph while still redoing the expensive walk on each page. These measurements do not repair the ordering mismatch. Probe and raw data: `graph-page.rs`, `graph-page.py`, `graph-page-{lexington,50k}.{csv,log}` in `/var/tmp/tuigit-grit-dev`.

### Worker-owned History and search

With `grit-read`, the app uses the Grit traversal for History pages, details and search. It scans reachable commits once up front, then retains a child-before-parent, newest-eligible frontier between pages. Refresh drops the traversal, and generation, session, and offset checks reject expired cursors. The History view includes a detached HEAD; search still scans named refs only.

The release comparator matched legacy row order across all 250 pages and 11 ordered searches on a 50,000-commit packed fixture in three graph configurations. Warm first-page medians (seven interleaved runs) were **255.9 to 173.2 ms** without a commit-graph, **18.7 to 22.6 ms** on a graph both engines can read, and **256.5 to 23.3 ms** with a modern `GDA2` graph that libgit2 1.9.7 did not use. Without a graph, second-page median was **0.31 to 0.96 ms**. These measurements include first-page hydration, not TUI rendering; they do not model cold caches or large loose histories. No commit-graph must be generated or written. Evidence: `/var/tmp/tuigit-grit-dev/history-release.F8wQ63NF/`.

The 36 normalized walkthroughs matched. Paired terminal checks matched the main, linked and unborn History panes; a search reached a result on page three, then the app refreshed on an external ref update. The PTYs restored canonical input and echo and invoked no PATH Git. Rust 1.97.1 locked builds/tests and Rust 1.100.1 all-target Clippy passed with and without the feature. Worker evidence: `/var/tmp/tuigit-grit-dev/history-worker.6KOipVMc/`.

### Staged commit and amend

With `grit-read`, Grit records Normal and Amend from the index. The editor keeps the amend target approved when it opened; submit passes that exact ID to guarded publication. `prepare-commit-msg` runs before editing. `pre-commit`, `commit-msg`, and `post-commit` run on submit, streaming raw output and preserving hook edits to the message. Publication uses the existing ref backend and checks, without introducing `reference-transaction` or `post-index-change` hooks.

A real terminal run verified an SSH-signed staged-only commit and amend using a `~/` key, live hook output, hook order and message edits, no PATH Git, exact index bytes, preserved dirty and untracked files, and terminal restoration. C Git verified both signatures outside the app. Locked default/all-feature builds and tests, formatting, all-target Clippy and 36 normalized walkthroughs passed. The isolated adapter probes also verified OpenPGP and X.509, stale amend during signing, files and reftable refs, linked worktrees and sparse/split index preservation. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/commit/` and `/var/tmp/tuigit-grit-dev/commit-060.fWSWh4/parity-*.log`.

### Single-commit revert

The opt-in app stages a single guarded inverse before opening the commit editor. On conflict, resolve and stage the affected files, then use `c` to open the editor. Submit verifies the exact staged tree that the editor approved, even after commit hooks. `A` previews an abort limited to the revert's paths; it does not discard other staged or working changes. If ref publication cannot be confirmed or marker cleanup fails after a write, the app reports that boundary instead of retrying.

Only the GritUI session that prepared the revert can continue or abort it. A restarted session or a revert prepared elsewhere is labeled unmanaged. The operation refuses a dirty starting tree, merge commits without a mainline, and affected paths it cannot safely replace, including links, file/directory conflicts, and tracked files whose on-disk bytes differ from their indexed blob. Sparse and case-insensitive worktrees are refused. Split input is replaced by a self-contained index without expiring existing shared bases. Worktree changes, index publication, and marker cleanup are not one atomic write.

Locked default/all-feature builds and tests, formatting, all-target Clippy and 36 normalized screens passed. Fifteen real-app PTYs checked editor/hook behavior, conflict resolution (including deletion), scoped abort, external and restarted sessions, stale markers, ignored obstructions, raw path aliases, detached HEAD, split index resolve-undo preservation, and a real late reflog permission error. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/revert-verified.cXceUqpN/`.

### Guarded checkout, reset, and exact Status edits

The opt-in app switches only to the exact local ref and tip selected in the picker. It refuses paused operations or branches occupied elsewhere, and leaves a new branch in place if its follow-up checkout fails. It runs neither `post-checkout` nor `post-index-change`; native Grit switch still runs both. HEAD is published after the index and worktree, so a late ref error may leave the checkout partially applied. The app reports that boundary rather than retrying.

Soft reset and Undo now bind the approved branch and tip, require a strict ancestor, and hold the HEAD, branch, and index locks through publication. They update only the branch and its reflog when enabled, leaving both `ORIG_HEAD` and the HEAD reflog alone. The index and working files are preserved. An active operation, stale selection, detached HEAD, or unmerged or locked index is refused. Mixed reset and Uncommit use the same branch and operation guards and refuse an index that differs from HEAD. The app serializes the target index before moving the branch, then replaces the index under renewed ref guards. The working files and existing shared index bases are untouched, including when a split index is replaced with a self-contained one. The writes are not atomic together. A disposable PTY with an injected final index rename failure verified that the branch moved, the old index remained (a soft reset), and the UI explicitly reported the partial result. A real reflog permission error verified the separate warning for an unconfirmed branch publication. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/mixed-reset/`.

Single-line and whole-hunk unstage use the exact raw path and selected staged diff. Both recheck the HEAD tree, selected index entry, and diff before publishing under the index lock. They leave the worktree and neighboring hunks untouched. A whole addition can disappear from the index and a whole deletion can restore its index entry. Split type changes and gitlink hunks require whole-file unstage. Exact hunk and line staging also revalidates the displayed diff, raw path, both byte sides and the selected index entry under the index lock. It changes only that entry's blob, preserving its mode, other staged entries and worktree contents. Unsupported, ambiguous or stale selections are refused without falling back to the legacy writer.

Bulk unstage visits staged paths captured by the current Status generation. Directory selection uses literal byte prefixes and strict descendants, not pathspec syntax. Rename endpoints within the scope are checked individually. The worker revalidates the selected index rows and HEAD tree under the index lock, leaving newer unselected entries, conflicts, and all working files alone. It refuses to modify a staged sparse placeholder or write a sparse layout whose configuration no longer supports it. Split input is published as a self-contained index without rewriting or expiring shared bases, retaining resolve-undo records. The full gates, 36 unchanged normalized screens, seven bulk PTYs and three write regressions passed. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/bulk-unstage.sJWOGfxU/`.

Directory stage and Stage all now use Grit in the opt-in app. Scope is the literal Status selection, including the captured children of a collapsed untracked directory, not a pathspec or a new recursive scan at write time. The worker rechecks selected index entries, leaf kinds and ignores while holding the index lock and stages current contents at those selected paths. The index lock does not freeze concurrent worktree writers. The operation refuses nested repositories, gitlinks, and unsafe sparse paths rather than staging a broader scope. Built-in clean conversion and resolve-undo records are preserved; the writer runs no external clean or index hook and leaves existing split bases alone when publishing a self-contained index. Locked builds/tests, formatting, strict Clippy, 36 matching normalized screens, 11 bulk-stage PTYs and ten exact-write regressions passed. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/bulk-stage.LPY11vyv/`.

Whole-file discard restores a tracked file or symlink from the locked index, or removes one untracked leaf. It binds confirmation to the Status generation and rechecks the selected leaf and parent directories before publication. It never rewrites the index or recurses and refuses conflicts, gitlinks, ignored and hidden paths, and collapsed directory rows. For an existing leaf, the final metadata check and rename or unlink are not one atomic operation. Restoring a deleted leaf will not clobber a competing file, but may leave newly created empty parents on failure. Exact disk-effect PTYs covered raw paths, executable files, symlinks, CRLF conversion, cancellation, and stale or newly ignored leaves. With `eol=crlf` and an old LF-sized index stat, the restore wrote correct bytes but Status retained a metadata-only modification; C Git reported it too. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/{unstage-hunk,whole-file-discard}/`.

Partial discard now reverses only the approved hunk or line in the selected tracked regular file. It binds the confirmation to the Status generation, raw path, displayed coordinates, both diff sides and the physical leaf. Under the index lock it rechecks the entry, leaf, and conversion before publishing a replacement, preserving surrounding raw bytes, file mode and the index. It accepts built-in EOL conversion only when the raw and repository-form rows still map exactly. It refuses filters, ident, working-tree encoding and ambiguous EOF edits rather than falling back to the legacy writer. The final leaf check and rename are not an atomic compare-and-swap. Five partial discard PTYs and 20 whole-discard/partial-stage regressions verified exact disk effects or refusals. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/partial-discard-final.91Urifuu/`.

These slices passed locked default and all-feature build/test, format, strict all-target Clippy and 36 normalized screens. Disposable PTYs and exact disk checks covered raw path collisions, files and linked reftable refs, split index, dirty worktrees, cancellation, and stale or locked selection. Direct soft reset probes exercised a competing HEAD move, sequencer creation during a ref lock wait, and a late reflog permission error. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/{checkout-index-hook,soft-reset,unstage-line}/`.

The UI now owns its diff and Status value types. The worker takes a standard repository path and constructs a legacy path only at call sites that still need it. The legacy boundary moves diff fields without rerendering text or recomputing hunk IDs; field order and discriminants preserve snapshot hashes. This is a dependency-removal prerequisite, not a change to engine selection or on-disk state. The locked builds and tests, formatting, strict Clippy, 36 unchanged screens, 21 exact-write PTYs, CLI alias/state checks, and a real-diff hash comparison passed. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/value-models.PKvOKqGP/`.

### Guarded Push

Push in the opt-in app now previews one named remote, one non-force branch destination, and the approved local tip. The worker rechecks that approval around the actual receive-pack pre-push hook before sending. It supports local repositories, file URLs, SSH, and HTTPS, and refuses ambiguous or expanding configuration instead of falling back. Tracking and upstream setup run only after a confirmed result. The app distinguishes remote rejection, remote success with incomplete local tracking or config, and an unconfirmed outcome after sending. It does not show raw transport, hook, or credential output.

Locked default and all-feature builds and tests, formatting, strict Clippy, 36 unchanged normalized screens, and 26 real-terminal checks passed with disposable endpoints. The HTTPS checks covered both buffered and streamed requests. In the lost-receipt case the branch advanced, local tracking stayed unchanged, and the app told the user to check the remote before retrying. Fetch and the default engine are unchanged. Evidence: `/var/tmp/tuigit-grit-dev/shims-worker.iU1nfCHh/push-integration.iCww2lp0/`.

### Guarded Fetch

Fetch in the opt-in app plans all enabled named remotes before transfer. It supports a single canonical tracking mapping per remote over local paths, file URLs, SSH, or HTTPS. It refuses overlapping tracking scopes, including scopes owned by skipped remotes, and requires complete v2 responses and clean SSH service exit. HTTPS refuses redirects and uses read-only credential helpers. The native Grit entry points and the default app engine are unchanged.

The app updates direct tracking refs against their raw expected values and prunes only stale direct refs in each exclusive tracking scope. It leaves remote `HEAD` aliases alone, keeps local-only tags, and refuses to replace an existing tag. It locks and replaces the requesting worktree's `FETCH_HEAD` only after all enabled remotes succeed. The file records exact selected branch and tag IDs with opaque configured-remote labels. A confirmed empty advertisement can authorize pruning and an empty file; an interrupted response cannot. Fetch stops on the first failure. Earlier object or ref updates are not rolled back, and files-backend ref writes are not a single atomic transaction.

Locked builds and tests, formatting, strict Clippy and 36 unchanged normalized screens passed. The 36 Fetch PTYs used disposable local, loopback SSH, and TLS endpoints, including a mixed three-transport run, SSH exit failures, competing refs and config, interrupted HTTP responses, two ref backends, linked and unborn worktrees, and authenticated CONNECT proxies. Eight separate Push PTYs checked the existing route and completion guards. Evidence: `/var/tmp/tuigit-grit-dev/fetch-integration.9JTZ5lvN/`.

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

See the dev history traversal measurements above for first/deep page costs and peak RSS. Reject any fast result that changes visible rows, selection, or index side effects without a deliberate compatibility decision. First-slice build and replay evidence was saved under `/var/tmp/tuigit-grit.Ba7C1d`, including `paired-run.log`, `app-verify.log`, `app-msrv.log`, `app-msrv-build.log`, and the paired captures.

## Run

Grit is the only engine in current `gritui` builds. The `grit-read` flag mentioned in earlier checkpoints was removed at cutover. To try the app on a disposable checkout:

```sh
cargo run --locked -p tuigit-git -- /path/to/disposable-repo
```

To reproduce the isolated refresh comparison, build the legacy probe from the pinned baseline. This checkout no longer carries the legacy probe or its path dependency. The baseline can be extracted without adding a linked worktree:

```sh
legacy=$(mktemp -d)
git archive a77e2e4a9f4be6a64d0e45b9882b8153b1efb512 | tar -xf - -C "$legacy"
export CARGO_TARGET_DIR=/var/tmp/tuigit-grit-target
cp "$legacy/Cargo.lock" "$legacy/experiments/grit/current/Cargo.lock"
cargo build --release --manifest-path "$legacy/experiments/grit/current/Cargo.toml"
cargo build --release --manifest-path experiments/grit/candidate/Cargo.toml
experiments/grit/bench-status.sh "$CARGO_TARGET_DIR/release/probe-current" \
  "$CARGO_TARGET_DIR/release/probe-grit"
```

Use `-` as the second argument for baseline-only. `SIZES="100 10000" RUNS=15` gives a short initial run. The harness verifies the fixture's staged, deleted, modified and untracked rows before collecting timings; it does not validate rename parity. It creates and cleans up disposable repos. Neither app is launched. Both probes built and passed Clippy. The sources passed formatting, and the shell script passed `bash -n`.
