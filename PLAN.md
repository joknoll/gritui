# GritUI correctness and architecture pass

## Baseline

The lint setup is complete. [Cargo.toml](Cargo.toml) sets the enforced lint levels and the seven advisory rules. Run `cargo clippy --locked` for production diagnostics or add `--all-targets` to include tests. `just check` enforces the required lints and treats Rust compiler warnings as errors in the test and build steps. All 134 tests passed after the lint setup changed.

The production audit reported 394 findings.

| Category | Count | Priority |
|---|---:|---|
| Arithmetic | 198 | Validate external offsets and restored ranges. Keep ordinary arithmetic where bounds follow from the surrounding code. |
| Enum wildcards | 57 | Make state transitions and Git edit decisions exhaustive. Keep intentional fallbacks for unbound keys and external values. |
| Collection indexing | 53 | Use iterators or slice patterns where they clarify bounds. Validate ranges used to construct Git edits. |
| String slicing | 37 | Validate highlighter offsets and give the comment editor ownership of its UTF-8 cursor invariant. |
| Ignored results | 27 | Distinguish reliable completions and fatal input errors from replaceable previews and best-effort progress. |
| Casts | 20 | Use `From` for widening and checked conversions where narrowing can fail. |
| Discarded error values | 2 | Keep the typed lock-poison error and report invalid signing paths as encoding failures. |

## Implementation order

### 1. Validate inputs at their boundaries

- Validate highlighter offsets for order, bounds, and UTF-8 boundaries before flattening spans. Drop malformed captures and retain valid ones. Parse theme hex colours as ASCII bytes so malformed text returns `None`.
- Share a borrowed, boundary-safe commit ID abbreviation helper across display and search. Replace widening casts with `From` and handle failures from narrowing conversions. Promote `as_conversions` to `deny` once it passes across all targets.
- Reject invalid partial-edit ranges through the existing selection-changed error before applying a splice. Preserve exact path bytes, edit snapshots, and index lock ordering.

### 2. Give comments one location and one freshness flag

- Represent file and line targets explicitly for source and diffs. A line target owns its validated one-based range and the anchor evidence used to relocate it. Remove duplicate coordinates and stale state from the anchor.
- A unique match moves the comment and clears its stale flag. A missing, ambiguous, or out-of-range match keeps the last location and marks it stale. Cards and Markdown show that status. Stale comments stay editable and stop marking live lines.
- Make the comment editor's text and cursor private. Expose a read-only split at the cursor for rendering and a method that replaces text returned by the external editor.

### 3. Tie asynchronous replies to accepted requests

- Give Files source and history explicit empty, loading, unavailable, and ready preview states. Store source highlighting with its source snapshot and file-history highlighting with its loaded diff. Keep file-level comments available for selected files whose source cannot be previewed.
- Carry one commit-diff request identity through the repository command, completion, and highlight job in both History and Files history. Publish request revisions only after queue admission.
- Give History search a per-request revision and clear results when the query changes. Coalesce queue-full retries to the latest query. Retry on a tick when History is visible and a slot is free. Reissue an interrupted search after a refresh and preserve pagination to the matching commit.

### 4. Make worker delivery guarantees explicit

- Send fatal input errors through the existing stop-aware bounded delivery path so a full queue cannot erase the original error.
- Share the one-slot replacement policy between tracked-file loads and syntax jobs. Report worker disconnection to the runtime.
- Route final remote results through the reliable repository completion path. Keep streamed progress and terminal recovery during teardown best-effort. Normal quit continues to wait for accepted writes.

## Verification

- Cover malformed UTF-8 offsets and hex colours, non-ASCII cursor edits, and comments transitioning from current to stale and back. Check the line marker, card, and export together.
- Exercise `A → B → A` searches and previews with out-of-order replies, full queues, worker disconnection, and a refresh during a pending search. Use disposable Git fixtures to verify exact path bytes and partial-edit behaviour.
- Run `just check` after each phase. Record remaining production warnings by rule from `cargo clippy --locked`, with examples of intentional findings. Capture the [terminal walkthrough](tests/walkthrough/README.md) before and after rendering changes and explain any differences.

Keep the single crate, pinned Grit revision, saved state format, and existing workflow. Add no dependencies or standalone configuration files.
