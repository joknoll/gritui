# Quality pass

Baseline: `0ba4530`. Changes are on the local `quality-pass` branch. The pre-existing SSH `~` signing-key fix and its test remain uncommitted in `crates/asyncgit/src/sync/sign.rs`. Formatting changed the patch's line context; its code and test are intact. No branches were pushed.

## Layout and behavior

| Area | Before | After |
| --- | --- | --- |
| Ticket board | `app.rs` handled keys, drew screens, and called a synchronous ticket store | `board/{state,update,view}` and `ticket/{state,update,view}` share one reducer, one input mapper, and a serial store worker. Terminal mode and the board hit map belong to the runtime. |
| Git client | A large `App` owned state, Git/file/watch channels, modal keys, shell calls, and rendering | `app/update.rs` dispatches messages and returns effects. `app/{status,history,files,notes,review,operations}` own feature behavior. The runtime owns workers, input, clocks, editor sessions, and render caches. History and file generations still guard replies. |
| Git backend | GitUI code plus standalone hook, file tree, timer, test fixture, and invalid-string crates | `asyncgit` holds the git2/gix implementation and the private hook module. The file tree lives in its only UI caller. Other standalone inherited crates are gone; license and attribution files remain. |
| Highlighting | Helix runtime/tree-sitter library and a JSON-lines executable | Same boundary, grammar discovery, theme and protocol. Typed reports preserve causes from parsing and loading, and output failures are fatal at the CLI boundary. |

Both reducers leave I/O to their runtimes. The ticket worker serializes writes; keys received during a write are applied to post-reply state. An editor takes the terminal rather than getting queued input meant for the app. In the Git client, the runtime supplies the available repository queue budget before an update, so queue-full feedback does not require channel I/O inside the reducer. Clipboard export uses a worker and retains the exact exported draft. The runtime applies the export reply, then replays queued keys before a background refresh can change their target. Views do not mutate application state, and ignored stale replies no longer trigger Git redraws.

Existing config keys, view names, ticket metadata, Git metadata and the highlighter protocol were kept. The Git client still normalizes the reserved Worktrees view to Status and accepts the existing config keys for worktrunk and palettes.

## Cuts and counts

- Removed GitUI code with no remaining workspace caller, including unused asynchronous wrappers and unrelated repository-management, stash, tag and submodule paths. Kept staging, repository/status/diff history, branch operations, hooks, fetch/push and signing paths used by the Git client.
- Folded `filetreelist` into the Git client's `file_tree` module. Folded `git2-hooks` into `asyncgit` and shared its test config sandbox. `git2-testing` was only used by hook tests; its fixture helpers and attribution were retained there.
- Replaced the invalid-string fixture with a raw Git object, still exercising malformed commit bytes. Removed the timing/tracing path since neither executable installed its tracing subscriber. Removed the unused ref type from the branch push API, without dropping force/delete coverage.
- Removed `anyhow` and `color-eyre` from application manifests. The only new lockfile entries are `rootcause` 0.13.0 and its helper packages `rootcause-internals`, `rustc-hash` and `triomphe`.

| Workspace member | Baseline Rust lines | Final Rust lines |
| --- | ---: | ---: |
| `tiui` | 923 | 1,785 |
| Git client | 13,537 | 16,185 |
| Highlighter | 1,080 | 1,149 |
| `asyncgit` | 17,282 | 8,628 |
| Other five inherited crates | 3,964 | 0 |
| **Total** | **36,786** | **27,747** |

Counts include tests and use committed sources on both sides, excluding the SSH patch. Workspace members fell from 9 to 4. Direct normal dependency declarations fell from 58 to 42 and dev declarations from 11 to 3. The normal Cargo graph fell from 335 to 303 distinct package/version pairs including workspace members; lockfile entries fell from 477 to 386. The bigger application totals account for relocated file-tree code and for explicit effects, runtime adapters, and test fixtures.

## Errors and lints

`rootcause` 0.13.0 declares Rust 1.89, below the workspace minimum of 1.97.1. The installed toolchain used for the pass was Rust 1.100.0; 1.97.1 was not run separately.

The Git watcher, for example, reports a failed watch install as a typed rebuild error with the original `notify` cause and the path where registration failed:

```rust
return Err(error)
    .context(WatchError::Rebuild)
    .attach_with(|| watch.path.display().to_string());
```

Worker replies retain typed reports. The UI formats a compact banner. The command boundary displays fatal reports once, with the user-facing context rather than Rust `Debug` output. Git saves UI state even after a runtime error and preserves both failures if the save also fails.

`clippy::pedantic`, `unwrap_used`, `dbg_macro`, `todo`, explicit `panic!` and `unimplemented!`, and undocumented unsafe are enforced across the workspace. `clippy.toml` permits panic and unwrap in tests. The six workspace exceptions in `Cargo.toml` cover error/panic docs, long ordered render/update routines, module-name repetitions, explicit crate visibility, and `must_use` candidates. Two local expectations document independent selector/modal flags on Git app state and independently serialized syntax modifiers. There is no workspace-wide allowance for those flags.

Remaining production `expect`s cover a child configured with piped stdin and the highlighter's bounded language/capture indices and embedded theme. The highlighter's native grammar load is the sole production `unsafe` block and assumes a trusted Helix runtime. The backend test config sandbox still uses libgit2's process-global search path setter under a shared `Once`; it is kept in the separate backend test executable.

## Verification

The baseline built. It failed formatting and Clippy (including 68 test `unwrap_used` errors in the old file-tree crate), and its X.509 test could not run without `gpgsm`. The final four Cargo checks passed. The final test run covered 276 unit tests and one doctest, including the pre-existing local SSH test. `gpgsm` and `openssl` were supplied from extracted Fedora packages, not installed system-wide. One intermediate run hit a `/tmp` quota error; retries used a disposable `TMPDIR` under `/var/tmp`.

```sh
bash docs/quality-pass/walkthrough.sh path/to/baseline-bin /tmp/baseline-screens all
bash docs/quality-pass/walkthrough.sh target/debug /tmp/current-screens all
diff -ru /tmp/baseline-screens /tmp/current-screens
```

The replay matched all 36 normalized screens, with only fixture paths and ticket IDs normalized. It checks ticket navigation, comments, the configured editor, filtering, backlog, creation, movement, archive, validation, and help. The Git fixture covers staged/unstaged status, diff, history, branch and commit action menus, files, source, blame, file history, help, inline and external note editing, clipboard contents, commit cancel/reopen, and a real commit verified with `git log`. The replay's PTY shim translates `hc`'s synthetic shifted-character sequences into legacy character bytes for both Git binaries; production bindings were not changed. It waits for stable frames rather than saving partially drawn screens.

Both clients restored `stty` flags after a normal quit in `hc`. Malformed Git config produced one fatal report, included the path and parser error, and exited unsuccessfully without entering a TUI. Panic restoration is wired through the panic hooks and checked by source review, not by injecting a panic into a running shipped app. The highlight CLI matched the baseline for actual Rust spans, an unsupported path, malformed JSON, and a missing-grammar parse error in isolated fixtures using the Helix 25.07.1 registry and grammar. The missing-runtime response retained the request ID.

The baseline audits found three backend defects that were fixed separately. In fresh repositories, `hc` confirmed that discarding `[a].txt` left `a.txt` untouched, that a default pre-commit hook ran from a linked worktree and rejected the commit, and that a failed signed amend left HEAD and the staged change intact. A successful SSH amend with a disposable key replaced HEAD, preserved the author and parent, and wrote an SSH-signature header. The release-event test now exercises the input mapper directly without opening any repository. A ticket-board replay confirmed that refresh keeps the same selected UUID when priorities reorder and that a successfully created ticket hidden by the current filter cannot be opened or changed from the board.

An independent reviewer checked `0ba4530..1822455` without the local SSH patch. A fresh build passed the workspace checks, matched all 36 baseline screens, and restored the terminal flags on normal quit in both clients. The review reproduced two regressions outside the standard walkthrough. Both were fixed and verified against the baseline, the reviewed snapshot, and the final binaries:

- With a blocked clipboard and `src/main.rs` restored externally after Enter was queued, the reviewed snapshot also staged `untracked.txt`. The baseline and final binaries left exactly `tracked.txt` staged and `untracked.txt` untracked.
- After a ticket editor wrote CRLF, `ti show --json` showed CRLF in the description on the reviewed snapshot. The baseline and final binaries stored LF, and the ticket priority was unchanged.

The workspace checks and a fresh 36-screen comparison passed again after both fixes.

## Decisions and follow-ups

- Keep the Git backend separate for now. Merging it into the Rust 2024 application would move a large inherited git2/gix surface and process-global signing/test setup into the TUI executable. The report boundary is typed; the backend still has its inherited `thiserror` types and `From` conversions. Converting those internals and signing subprocess setup is a separate pass.
- Keep the ticket board's single worker rather than adding a scheduler. It preserves write order and distinguishes a failed mutation from a reload that failed after the write committed. Use the same distinction when extending Git operations.
- Keep Git modal key interpretation near feature state rather than duplicating every key in a new intent type. The event classifier and reducer are centralized, with nested input, repository, files and external replies. The common reducer still coordinates some cross-feature transitions.
- Avoid merging the two gix dependency families in this pass. TicGit's gix type comes from `ticgit-lib`'s version, while the inherited Git status adapter uses a newer release. Do not change that dependency contract just to reduce the lock count.
- Baseline behavior issues outside these fixes include partial ticket creation with an invalid configured assignee, Git key bindings that accept unrelated modifiers, and stale note anchors. These need separate behavior changes, not incidental cleanup.
- The walkthrough is not exhaustive. The suite covers fetch/push against a local bare remote, hooks, history traversal, conflict-sensitive operations and signing. Real remote credentials, real clipboard services, hardware signing, and manual panic injection were not exercised.

Local evidence, originally in `/tmp/tuigit-quality.cRWPMcE9`, includes the baseline executables, baseline and final screens, check logs, dependency lists, and the original SSH patch backup. The independent review and the three-way reproductions were recorded under `/var/tmp/tuigit-independent.RcWLUrCJ` and `/var/tmp/tuigit-review-fixes.ETBXrL`, respectively.
