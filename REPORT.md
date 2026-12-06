# Gritui architecture refactor

The compatibility baseline is `bd9c338`, the approved snapshot of the existing working tree. This refactor keeps one Rust crate and the existing Git backend, keybindings, and terminal workflow.

## What changed

- `src/repository` owns the Grit boundary, repository paths, watcher classification, and exact worktree/index evidence. Accepted lightweight writes have FIFO receipts. Read and syntax replies are checked against the data they represent before changing a view.
- `App::update` creates a reducer for one message. The reducer borrows the durable feature state and owns that update's clock, capacity budget, and effects. Runtime executes those effects in order, holds sibling reservations over immediate replies, and owns terminal, clipboard, and editor delivery.
- The foreground owns input and is also what the UI draws. Commit drafts explicitly distinguish open, hidden, and absent; deferred confirmations wait for a batch boundary. Files previews, History graph rows, and review targets own the data that makes them valid.
- `src/ui` reads the app with an explicit palette and time. A successful draw publishes only the interaction bounds it measured. Commit wrapping is cached separately from styling.

## Deliberate non-changes

There is no crate split, dependency or lint-policy change, renderer split by function length, new shortcut, or new Git behavior. `PLAN.md` and `todo` are baseline artifacts, not new feature scope. The pinned Grit version's existing limitation on raw-path staging is not changed; the byte-path fixture verifies raw-path unstaging. Narrow Help, the footer's existing budget, and scalar Unicode cutoffs are preserved rather than redesigned.

## Verification

- Locked build, 201 tests with and without all features, formatting, and `git diff --check`.
- Strict Clippy (`--all-targets -- -D warnings`) with and without `--all-features`. `Cargo.toml` and `Cargo.lock` match the baseline byte-for-byte, including lint comments.
- Terminal walkthrough against the baseline binary: 19 identical normalized captures and the seven-color syntax check. A separate TestBackend comparison checks 960 small/narrow Status, History, Files and Help frames, including cell styles. A joined-emoji filename fixture checks the original cutoff.
- Key table comparison covers 119,808 raw events across 17 decoders. Tree and graph comparisons each cover 102,400 generated operations/rows. Repository fixtures check byte-exact partial worktree/index edits, stale input, and lock refusal and retry.

## Cold reviews

Five independent reviews compared `c76e105` to the baseline: Pi, Claude Opus 5.5 and Fable 5.2, and Codex Sol and Astra. They found compatibility regressions outside the original walkthrough. The follow-up fixes retire answered History requests even when their payloads are stale, preserve clamped comment ranges and freshness, retain text in narrow Unicode cards, restore watcher diagnostic ordering, and preserve the original bounded color parsing. Optional hunk labels still tolerate a short source. Regression tests exercise the reported scenarios.

Checks for inconsistent hunk coordinates and exhausted note IDs remain defensive. Neither was reproduced from valid repository or terminal input. The tests use local Git repositories and terminal fixtures; they are not network tests of the TUI's remote operations.

## Decisions worth reading

`DECISIONS.md` D2 and D7 explain last-presented geometry, input batching and clock ownership. D3 distinguishes request admission from applicability; D4 explains why an uncertain review anchor retains a marker while its card and export are stale. D6 records the rendering behaviors that wider walkthroughs did not catch.
