# Refactor decisions

## D1. The working tree is the compatibility baseline

The refactor starts at `bd9c338`, an exact snapshot of the owner's dirty checkout, including the already-existing `PLAN.md` and `todo`. It does not update the owner's checkout, change the executable's name, or implement the ideas in those files. Key events and effects, terminal cells and navigation, Git results, configuration and saved state, and the complete Cargo lint policy are frozen. Malformed input that would otherwise panic uses the closest existing rejection or unavailable-content path.

## D2. Preserve timing, not just individual screenshots

Keys received before the next successful draw use the last presented interaction measurements. A frame that does not measure a pane does not clear its last measured value. Help can cover an asynchronously prepared commit draft. Deferred confirmations become eligible after the input batch. Clipboard replay, terminal suspension for editors, and Git write accounting are runtime/reducer contracts, not paint effects.

## D3. Request identity and applicability are different decisions

A full repository queue does not publish an accepted generation. Some selections independently retire older previews, while Status can keep an earlier same-target request or displayed diff. History search intentionally accepts a matching generation and query after `A → B → A`; a syntax job, by contrast, belongs to one diff snapshot. Existing Git snapshot, approval, observed ref and index lock checks remain authoritative.

## D4. Comment freshness has more than two observable states

An ambiguous status diff relocation can display a stale card/export while retaining the last line marker. An invalid target is different. Preserve those distinctions, location, and draft/export equality rather than applying a new relocation policy from the older plan.

## D5. Migrate the foreground with the feature state

The note editor now carries its validated target and cursor in the foreground owner. Moving that owner separately would leave two writable places for the same editor between commits. The feature-state commit therefore also moves foreground ownership; key decoding remains a separate input-boundary commit. Rendering consumers migrate as needed to read the new state, before moving the renderer itself.
