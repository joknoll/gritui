# Refactor decisions

## D1. The working tree is the compatibility baseline

The refactor starts at `bd9c338`, an exact snapshot of the owner's dirty checkout, including the already-existing `PLAN.md` and `todo`. It does not update the owner's checkout, change the executable's name, or implement the ideas in those files. Key events and effects, terminal cells and navigation, Git results, configuration and saved state, and the complete Cargo lint policy are frozen. Malformed input that would otherwise panic uses the closest existing rejection or unavailable-content path.

## D2. Preserve timing, not just individual screenshots

Keys received before the next successful draw use the last presented interaction measurements. A frame that does not measure a pane does not clear its last measured value. Help can cover an asynchronously prepared commit draft. Deferred confirmations become eligible after the input batch. Clipboard replay, terminal suspension for editors, and Git write accounting are runtime/reducer contracts, not paint effects.

## D3. Request identity and applicability are different decisions

A full repository queue does not publish an accepted generation. Some selections independently retire older previews, while Status can keep an earlier same-target request or displayed diff. History search intentionally accepts a matching generation and query after `A → B → A`; a syntax job, by contrast, belongs to one diff snapshot. Existing Git snapshot, approval, observed ref and index lock checks remain authoritative.

## D4. Comment freshness has more than two observable states

An ambiguous status diff relocation can display a stale card/export while retaining the last line marker. An invalid target is different. Preserve those distinctions, location, and draft/export equality rather than applying a new relocation policy from the older plan. A uniquely relocated range keeps its legacy clamped display bounds, including a zero start when the excerpt moves above its original offset. New selections still require one-based bounds.

## D5. Migrate the foreground with the feature state

The note editor now carries its validated target and cursor in the foreground owner. Moving that owner separately would leave two writable places for the same editor between commits. The feature-state commit therefore also moves foreground ownership; key decoding remains a separate input-boundary commit. Rendering consumers migrate as needed to read the new state, before moving the renderer itself. An open commit draft may sit under Help; explicitly hiding it is a separate state. The operation phase alone decides whether an open draft can be edited.

## D6. Keep defined narrow-terminal and Unicode rendering

Keep the original byte budget for the footer's Help hint and the hanging indent in the pager, even when the label column is too narrow. Keep the original scalar-width cutoff after a full string fails to fit, including for joined emoji. The ordinary walkthrough missed both differences. Bounds checks and checked arithmetic should fix geometry at the cause without replacing its display policy. When that cutoff produces a wide grapheme in a comment card, retain the text and let Ratatui clip it rather than blanking the row.

## D7. Move update time out with the reducer

The reducer borrows durable state for one message and owns its queue budget and effects. Runtime retains the last update's monotonic clock reading for operation animation, which used to read that timestamp from App, and separately samples wall time for History when drawing. Each frame reports only the bounds it measured; a successful presentation merges them into the previous bounds. No input reads partially measured bounds.

## D8. A worktree path is not a repository identity

The path used to discover a repository can differ from its worktree. The session keeps the discovery anchor and the resolved Git directory, common Git directory, and worktree. Reopening from the anchor reloads configuration and rechecks ownership, but a different resolved target fails rather than falling back to another repository. The worktree remains the base for editor paths and source file reads.

## D9. Queue pressure delays invalidation; it does not erase it

A watcher event or completed write retains refresh intent when no command slot is available. The reducer retries after input and background batches, before issuing dependent reads against the new generation. This does not change D3: only admission publishes a generation. History results belong to the current query, while replies remain eligible by generation and query, including `A → B → A`.

## D10. Resolve exact file edits before opening the index

A worker resolves the requested action and its expected index state from the same Status snapshot. Only after locking and loading the current index does it compare that evidence and execute the edit. The latest index supplies unrelated entries. Tracked-file restore takes its own lock; partial discard and untracked removal retain the caller's lock. An unstage hook error after index replacement is reported as an applied edit with a failed hook, not as a failed index write.
