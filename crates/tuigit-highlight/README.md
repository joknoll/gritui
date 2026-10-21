# tuigit-highlight

Shared Helix runtime discovery, language detection, grammar loading, and syntax highlighting for the `tuigit` applications. It uses installed Helix runtime data and a bundled syntax palette, with callers responsible for plain-text fallback.

The base language registry comes from `languages.toml` beside an installed runtime, resolving runtime symlinks first. `~/.config/helix/languages.toml` is merged as user overrides, never selected as the base registry. An overrides-only setup without a separate base registry reports a discovery error. Grammar and query lookup still searches `~/.config/helix/runtime` before `HELIX_RUNTIME`.
