# gritui-highlight

Shared Helix runtime discovery, language detection, grammar loading, and syntax highlighting for GritUI. It uses installed Helix runtime data and a bundled syntax palette, with callers responsible for plain-text fallback.

The base language registry comes from `languages.toml` beside an installed runtime, resolving runtime symlinks first. `~/.config/helix/languages.toml` is merged as user overrides, never selected as the base registry. An overrides-only setup without a separate base registry reports a discovery error. Grammar and query lookup searches `~/.config/helix/runtime` before `HELIX_RUNTIME`.

The service reads one JSON request per line with `id`, `path`, and `source` and
writes a response with the same `id` and optional `lines` or `error`.
