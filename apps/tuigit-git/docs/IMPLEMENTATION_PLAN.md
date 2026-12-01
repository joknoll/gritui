# tuigit-git implementation plan

This is the historical plan from before the Grit migration. For the current executable and Git engine, see the [Grit evaluation](../../../experiments/grit/EVALUATION.md).

## Purpose

Build a Linux-first, minimal terminal Git client on selected GitUI backend code. The `tuigit-git` package installs `tuigit`; the older review application's Pi `live-edit` protocol is not included. The client stages, commits, fetches, pushes, browses history and files, manages branches, and adds plain review notes to source and diffs. Worktree management remains planned.

This document is the durable implementation record. A newly discovered material product or architecture decision requires approval before implementation continues.

## Provenance

- GitUI 0.28.1, commit `2fa693cb6ed431b21ebc300dd02e83c2476699ce`, MIT. Selected backend and test crates are imported as a source snapshot.
- git-igitt, commit `508d51379944f3ce612ae8b1a20d7b62cdc3a25a`, MIT. It is a visual reference only; no source is imported.
- Worktrunk is an implementation reference, not a runtime or library dependency. No source is imported yet. Selective ports of parsing, edge-case handling, or tests are permitted under its MIT option (upstream is MIT OR Apache-2.0); retain copyright/license notices and record the upstream commit for any copied or adapted source. Do not vendor its coupled worktree subsystem wholesale.

## Product decisions

### Foundation

- Use the package name `tuigit-git` and executable name `tuigit`. The executable replaces the older `tuigit` command without incorporating its Pi live-edit protocol; configuration and state remain under `tuigit-git`.
- Build a new UI shell instead of retaining GitUI's tab/component architecture.
- Reuse selected `asyncgit`, hook, repository, file-tree, and test code.
- Target Linux first with Rust 2024 and Rust 1.97.1.
- Use Ratatui 0.30 and Crossterm 0.29.
- Keep the interface keyboard-first and do not add telemetry or an update checker.

### Primary views and layout

- `1`: Status, `2`: History, `3`: Files. Hide the unfinished Worktrees destination; previously saved Worktrees selections fall back to Status.
- Use separated, labeled tabs with an underlined active tab, contextual footer shortcuts, and scrollable `?` help. Do not display the repository path in the footer.
- Tab and BackTab move focus inside a view.
- Status stacks unstaged and staged lists in a left column, 30% by default; diff uses 70%.
- The divider is adjustable from 20% to 45% and stored as UI state.
- Default navigation supports `j/k/h/l`, arrows, `gg/G`, pages, press/repeat events, and ignores releases.

### Git scope

- Support file, directory, hunk, and line stage/unstage; confirmed revert; commit and amend.
- Support fetch and push. Defer pull.
- Support commit revert and mixed/soft reset. Defer hard reset, cherry-pick, and interactive rebase.
- Support branch list, checkout, create, rename, and safe delete. Defer force-delete and advanced upstream management.
- Keep repository files, file history, and blame.
- Display tag decorations but defer tag mutation.
- Omit stash and submodule UI and unreferenced backend code.
- Planned: expose external merge/rebase state and continue/abort actions without adding a merge editor. General recovery controls are not yet implemented. Cancelling this application's revert composer requires explicit confirmation before resetting changes; active operations and stale abort requests are rejected.
- Preserve Git configuration, proxy, credential, SSH/HTTPS, helper, and configured signing behavior.

### Review notes

- Notes are plain and session-only. There are no note types or overall summary.
- Notes apply to staged and unstaged status diffs, historical commit diffs, and working-tree source, not blame. Historical note targets include commit identity; source targets remain distinct from diff targets.
- Targets are file, hunk, line, or contiguous same-side line range within one hunk.
- Deleted lines use old paths and numbers; added/context lines use new paths and numbers.
- Binary, oversized, and unavailable content accepts file notes only.
- Anchors retain path, side, range, excerpt, context, and snapshot identity.
- Reconcile notes across refresh, edit, rename, stage, and unstage. Preserve unsafe matches as visibly stale.
- Confirm before quitting, changing worktrees, or discarding a dirty draft.
- Bindings: `n` line/range, `N` hunk, `C` file, `v` visual range, `e` edit, `dd` delete, `u`/`Ctrl-r` undo/redo, `y` copy, `[c`/`]c` hunk navigation, `[n`/`]n` note navigation, `E` external editor.
- Inline editing uses Enter to save, Shift-Enter for newline, and Ctrl-S as an alternative save key. Support cursor editing and bracketed paste; retain invalid input and confirm discarding changed editor text. Overlapping notes use a scope-aware picker that distinguishes old and new lines.
- Export target-aware Markdown directly to the Wayland clipboard and mark exported only after success. Do not place notes in commit messages. File and Pi delivery adapters remain future work.

### Operations and hooks

- Keep libgit2 commit and push behavior.
- Replace hook output capture with a streaming runner preserving discovery, `core.hooksPath`, arguments, stdin, environment, working directory, ordering, exit status, and commit-message mutation.
- Emit typed start, output, and finish events for prepare-commit-msg, pre-commit, commit-msg, post-commit, and pre-push.
- Show spinner, operation name, elapsed time, and an expandable, scrollable output drawer.
- Open the drawer on output or failure and retain the latest 1 MiB of sanitized combined output.
- Keep read-only navigation responsive, serialize repository mutations, and coalesce refreshes.
- Defer cancellation.
- Watch worktree and Git metadata, debounce external changes, refresh asynchronously, preserve identity, and reject stale completions.

### Highlighting and rendering

- Extract the current `tuigit` Helix loader/highlighter for shared use.
- Discover `~/.config/helix/runtime` and `HELIX_RUNTIME`; use plain text when unavailable or invalid.
- Use a bundled syntax palette integrated with the application theme, not the user's Helix theme.
- Highlight asynchronously, coalesce requests, cache by content identity, and retain the 15-second parse limit.
- Keep diff, source, note, graph, and blame rendering viewport-bounded.

### History

- Build a deterministic repository-agnostic DAG lane graph from commit parents. Do not use branching models or `gleisbau`.
- Browse a subject-first commit list with bounded refs, relative age, SHA, and author when the list has enough width. At 100 columns or wider, show the list on the left (60%) and the selected commit's wrapped details and files in a right sidebar (40%); use the full-width list on narrower terminals. Size graph padding from visible rows, cap it at nine columns, and mark overflow while preserving commit markers.
- Enter or `l` opens details: scrollable wrapped metadata/message and Files in a 40% sidebar, with a 60% diff pane. Tab cycles Files, Diff, and Commit; below 100 columns show only the focused pane. Preserve selection and scrolling when returning; keep reusable fullscreen diff review.
- Reword selected non-merge commits through the experimental `git history reword` command when available, using dry-run safety checks and updating HEAD only.
- Include commits reachable from local branches, remote branches, and tags.
- Order topologically with commit time as tie-breaker.
- Load asynchronously in pages, prefetch near the end, and preserve selection by commit ID.

### Worktrees

- Implement a thin Git-backed worktree module, not a worktree engine or generic provider framework. No Worktrunk executable or new gix dependency is required.
- Use Git subprocesses for `git worktree list --porcelain -z`, `git worktree add`, and `git worktree remove`. Pass argument arrays directly without a shell, validate inputs, and use an explicit command working directory.
- Reuse existing asyncgit/libgit2 capabilities for asynchronous status and commit metadata. Show branch, path, current marker, dirty state, divergence, HEAD, age, and commit subject. Keep unavailable metadata unknown; define the divergence reference explicitly before implementation.
- Support internal open, create with an explicit destination and branch/base, and confirmed remove without force. Preserve branches on removal and rely on Git's safety checks. Do not add Worktrunk hooks, automatic branch cleanup, trash management, or background removal.
- Run mutations through existing serialization and streamed operation diagnostics; report missing Git and failed commands as actionable errors.
- Internal open is application orchestration, independent of Git command wrappers. Confirm dirty review drafts, prevent switching during active mutations, and validate the destination before replacing the current context. Reinitialize workers, watchers, and repository-specific state; advance a context generation to reject old completions. Opening changes neither the parent shell directory nor the process-wide working directory.
- Defer merge, PR checkout, arbitrary commands, hooks configuration, CI, AI summaries, context usage, and dev-server metadata.

### Configuration and state

- Do not migrate GitUI configuration.
- Current TOML settings are default status ratio, editor, and clipboard override. Legacy theme/syntax-palette and Worktrunk fields remain accepted but unused. Theme customization and key overrides are not implemented.
- Keep operation limits, refresh behavior, graph paging, and confirmations as invariants.
- Store pane ratio, last primary view, and non-sensitive display choices under XDG state.
- Do not persist repository selection, review notes, dialogs, or operation output.
- Use `$VISUAL`, then `$EDITOR`, by default.
- Missing optional executables produce local actionable errors, not startup failures.

## Milestones

### 1. Fork foundation

- [x] Import selected GitUI backend/test crates and preserve attribution.
- [x] Establish package/workspace metadata and this decision record.
- [x] Add the event-driven terminal shell and bounded input pump.
- [x] Add repository discovery and clean terminal shutdown.
- [x] Add minimal configuration and XDG UI-state loading.
- [x] Add foundation tests for state parsing and event decisions.

Acceptance:

- The shell opens in a repository, draws once, responds to press/repeat input, switches available primary views, and restores the terminal on quit or error.
- Invalid repositories fail before entering the alternate screen.

### 2. Status workflow

- [x] Implement cached status state and the resizable 30/70 layout.
- [x] Implement viewport-bounded diff projection and rendering.
- [x] Add asynchronous Helix highlighting and plain fallback.
- [x] Add file/hunk/line stage, unstage, and confirmed revert.
- [x] Add commit and amend using existing hook behavior temporarily.

Acceptance:

- Held navigation remains responsive on large changes.
- Stage operations preserve file, hunk, and line identity across refresh.
- Rendering materializes work proportional to the viewport.

Historical validation at this milestone (not a current workspace report):

- `cargo check --workspace` passes for `tuigit-git` and imported crates.
- The existing `tuigit` check and its 8 tests pass against the extracted highlighter.
- `tuigit-highlight` passes 6 tests; `tuigit-git` and non-asyncgit workspace crates pass 66 tests.
- Asyncgit passes 176 tests with the X.509 end-to-end test filtered. The unfiltered suite's only failure is the upstream test's required but unavailable `gpgsm` executable.
- Formatting passes for the new `tuigit-git` sources and `tuigit-highlight`. A workspace-wide format check is not applicable to the vendored GitUI crates, which retain upstream hard-tab formatting.

### 3. Operations and hooks

- [x] Add fetch and push operations.
- [x] Add typed operation state and mutation serialization.
- [x] Stream hook stdout/stderr and retain bounded output.
- [x] Add spinner, elapsed time, and output drawer.
- [x] Coalesce post-operation refreshes.
- [x] Watch worktree recursively and Git metadata with debounced refreshes and fallback reconciliation.

Acceptance:

- Slow hooks do not block input or redraw.
- Tests cover output chunks, mixed streams, stdin, message mutation, success, rejection, non-UTF-8 output, and missing hooks.

Historical validation at this milestone:

- `git2-hooks` passes 32 tests, including streamed stdout and non-UTF-8 stderr while retaining existing stdin and message-mutation coverage.
- `tuigit-git` passes 12 tests, including local bare-remote fetch/push, serialized stage mutations, streamed commit lifecycle output, stale generations, and the 1 MiB sanitized output bound.

### 4. Review notes

- [x] Add review draft, target, anchor, undo, and redo domain state.
- [x] Add line/range, hunk, and file editor placement.
- [x] Complete stale-anchor reconciliation across rename and unavailable-content transitions.
- [x] Add Wayland Markdown export; the original preview was subsequently replaced with direct copying.

Acceptance:

- Notes survive staging transitions when uniquely resolvable.
- Ambiguous, edited, deleted, or missing targets remain stale and retain original excerpts.
- Projection tests cover all targets, editor placements, notes, and viewport boundaries.

### 5. History and branches

- [x] Add asynchronous incremental history loading with near-end prefetch.
- [x] Replace increasing-limit reloads with true page/cursor loading.
- [x] Add deterministic DAG lane assignment and inline graph rendering for linear, branch, merge, and disconnected histories.
- [x] Add commit list, metadata, committed diff, decorations, and rewording.
- [x] Add history search.
- [x] Add branch operations, revert, and mixed/soft reset.

Acceptance:

- Graph fixtures cover linear, branch, merge, and disconnected ref histories.
- Selection survives refresh by commit ID.
- Large histories load and render incrementally.

Pagination implementation:

- The repository worker retains a revision walk per history session and returns 200-commit pages with opaque session/offset cursors and explicit exhaustion. It hydrates only the new page, with one commit ID of lookahead; libgit2 may inspect more ancestry when initializing topological order.
- The UI appends entries and graph rows, retaining lane state across pages. Refresh invalidates the traversal and stale completions; selection restoration and search navigation request subsequent pages only until resolved or exhausted.
- Added deterministic tests for ref reachability, topological ordering, page limits, exhaustion, cursor rejection, graph continuity, stale completions, selection restoration, and search paging. They passed in the 43-test application baseline before the daily-use refinement.

### 6. Files and blame

- [x] Add repository tree and asynchronous source loading.
- [x] Add file history and blame.
- [x] Apply shared Helix highlighting and viewport projections.
- [x] Add session-only source file, line, and contiguous range notes.

Implementation:

- Files membership comes from the index, including unchanged tracked files and excluding untracked files. Source is read from the working tree without requiring cleanliness or modifying files.
- Read requests are coalesced on an independent worker. Source appears before optional Helix highlighting; request revision, path, and content identity reject obsolete completions.
- `Tab` changes pane focus; `s` shows source and `b` blame. `H` replaces the tree with the selected file's commit history and shows the selected commit's diff in the right pane. `j/k`, pages, and `gg/G` browse commits; Tab or Enter focuses the diff. Esc returns from diff to history, then to the preserved file-tree selection; `H` or `s` returns directly to source. Diff requests reject obsolete revisions, commits, and paths. File history currently follows the selected path from HEAD, without rename following or incremental paging. Blame includes working-tree edits and does not accept notes.
- Source notes use `C`, `n`, `v`, `e`, `E`, `dd`, `u`, `Ctrl-r`, and `y`. They remain distinct from diff notes. Range reconciliation requires the entire excerpt and boundary context to match uniquely.
- Binary, non-UTF-8, oversized (over 2 MiB), missing, and symlink content is unavailable for line notes; tracked files still accept file notes.
- Source and blame rendering projects visible rows only. Regression tests cover collapsed-tree navigation, multiline annotations, stale results, and file-history note placement.
- The tracked tree starts with every folder collapsed; `gg` and `G` jump to its first and last visible entries. Refresh preserves expansion state.
- `N` annotates the current whole hunk from any row in Status, History, and Files history diffs. Files history also supports file, line, and contiguous range notes using the same commit-qualified targets as History, with `e`, `dd`, and undo support.
- Comments now render wrapped, multiline bodies with explicit file/hunk/line-range scope. The source editor is inline rather than centered over code; annotated source ranges have a continuous yellow gutter marker. Comment cards use the terminal's background, retaining distinct borders and inline placement without new dependencies.
- `y` copies review Markdown directly, with success or failure in the footer. Only successful clipboard exports mark notes exported; the preview popup has been removed.

Acceptance:

- Large source and blame views format only visible rows.
- Stale source/highlight results never replace a newer selection.

### 7. Worktrees

- [ ] Add the thin Git subprocess module and NUL-delimited porcelain parser.
- [ ] Add asynchronous metadata collection, compact list projection, and Worktrees view.
- [ ] Add internal open, create, and confirmed non-force remove with branch preservation.
- [ ] Reinitialize watched repository state safely on context changes and reject stale completions.
- [ ] Remove obsolete Worktrunk-path configuration and adapter references from code and user documentation.

Acceptance:

- Tests cover absent Git, malformed output, unusual paths (including whitespace, newlines, and non-UTF-8 bytes), detached/unborn HEAD, bare repositories, locked/prunable worktrees, and failed commands.
- Creation and removal tests verify Git safety failures, branch preservation, and serialized mutation completion.
- Context-switch tests cover successful switching, invalid destinations retaining the current context, active-mutation guards, watcher replacement, and rejection of old worker results.
- Dirty review confirmation prevents accidental draft loss.

### 8. Reduction and release hardening

- [ ] Remove dead imported code, dependencies, and compatibility paths.
- [x] Add contextual footer hints and scrollable help from shared shortcut descriptions; document current configuration support and review behavior.
- [x] Refine tabs, readable History with a right details sidebar, responsive commit details, and inline comment editing/navigation.
- [x] Give comments distinct inline cards and linked code highlights; add Helix-style paragraph/line selection across source and diff previews.
- [x] Set upstream when tracking a remote branch and confirm destructive revert cancellation.
- [x] Allow browsing during commit hooks while retaining the composer for failures and guarding active repository mutations.
- [ ] Exercise large repositories, slow hooks, missing optional runtimes, stale worker results, and interrupted terminal sessions.

Acceptance:

- No stash or submodule UI/backend remains reachable.
- Deterministic tests assert bounded work rather than wall-clock latency.
- All destructive operations have explicit confirmation.

Daily-use refinement validation:

- All 89 `tuigit-git` tests pass, including bounded card rendering, paragraph selection and safe key prefixes across asynchronous refresh, note editing and navigation, stale completions, remote tracking, revert cancellation, and browsing during active commit hooks and preparation failures.
- `cargo check --workspace --all-targets --locked --offline`, the application build and format check, and `git diff --check` pass.
- A 120-column terminal walkthrough covers History list/details, multiline paste, Shift-Enter, comment save/edit/discard, delete/undo/redo, help, and clean terminal restoration.
- Disposable-repository terminal checks cover slow and rejected commit hooks, streamed output, retained failed commit messages, missing clipboard/editor commands, and external-editor input and terminal restoration.
- With no Helix runtime discoverable, Rust diffs and Files/source still render as plain text and the application exits cleanly.
- Follow-up terminal checks at 80×24 and 120×32 verify paragraph selections, complete comment cards, line/range/file targets, save/edit/discard, and Markdown export across Status and Files/source.
- Large-repository soak tests and interrupted-session recovery remain open; the broader hardening milestone is not complete.

## Deferred work

- Octopus-merge lane rendering, after the full product is built.
- Incorporating `tuigit live-edit` and its Pi protocol.
- Pull policy and conflict workflow initiated by this application.
- Hard reset, force branch delete, cherry-pick, and interactive rebase.
- Tag mutation and submodule actions.
- Notes on blame.
- Configurable themes/key bindings and general merge/rebase recovery controls.
- Persisted review drafts, review summaries, and typed notes.
- File export and Pi review delivery.
- Operation cancellation.
- Cross-platform support and mouse input.

## Decision log

- Initial plan approved before implementation.
- Worktrees initially changed from native-first support to an optional Worktrunk adapter. Superseded before Milestone 7: implement thin Git CLI list/create/remove integration and reuse existing library metadata support; the external adapter and native TODO are no longer required.
- Worktrunk itself wraps Git subprocesses. Its Rust library API is explicitly unstable, and some caches assume a short-lived CLI process without invalidation. Embedding it would not remove subprocesses and would introduce unnecessary coupling for this scope. Its JSON migration, hooks, automatic branch deletion, and background removal add policies this application does not need. Prefer selective attributed ports of useful edge cases/tests over vendoring the subsystem.
- History search covers all commits reachable from local branches, remote branches, and tags, with incremental case-insensitive matching across commit identity, subject, author, and decorations.
- Branch management lives in History and supports local/remote listing, checkout, creation at the selected commit, rename, and Git-compatible safe local deletion.
- Commit recovery exposes soft “undo last commit”, mixed “uncommit and unstage”, selected-ancestor soft/mixed reset, and additive revert. Revert requires a clean index and worktree.
- Daily-use refinement approved: retain focus-based Status sizing, keep Files on `3`, hide unfinished Worktrees, and keep comments inline/session-only with Enter save and Shift-Enter newline. Follow-up feedback restores the right commit-details/files sidebar while browsing History and removes comment-card background fills. Prioritize this polish and targeted hardening before worktree integration or broad backend pruning.
