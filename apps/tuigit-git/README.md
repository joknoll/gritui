# tuigit-git

The `tuigit-git` Cargo package installs the `tuigit` executable, replacing the older command of that name. `tuigit` is a Linux-first terminal Git client focused on staging, history, source browsing, responsive repository operations, and inline review notes. Worktree management remains planned.

The application is a hard fork of selected GitUI 0.28.1 backend code under a new minimal interface. It shares this workspace with the standalone `tiui` TicGit board and `tuigit-highlight` library/service. The older `tuigit` review and Pi live-edit application is not included.

Implementation status and accepted product decisions are tracked in [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md).

## Installation

From the workspace root, with [the build prerequisites](../../README.md#build-and-run) and `just` installed:

```sh
just install
tuigit /path/to/repository
```

This builds a release binary and installs it to Cargo's bin directory (normally `~/.cargo/bin`; ensure it is on `PATH`). It replaces an existing `tuigit` installation. Run `just install` again after pulling changes to update it.

Without `just`, use `cargo install --locked --path apps/tuigit-git --bin tuigit --force` from the workspace root.

## Navigation

`1`, `2`, and `3` open Status, History, and Files. The footer shows shortcuts for the focused pane; `?` opens scrollable help and Esc closes it. `Tab` and `Shift-Tab` move pane focus. The unfinished Worktrees destination is hidden; an old saved Worktrees selection opens Status.

Status retains the adjustable 30/70 file/diff split (`<` and `>`) and gives the focused staged or unstaged list more height. Enter stages or unstages the selected file, directory, diff line, or hunk. `c` in Staged opens the commit editor; Ctrl-S submits a commit and Ctrl-A prepares an amend. `f` fetches, `p` pushes, and `O` toggles operation output.

While commit hooks run, Esc or `1`/`2`/`3` lets you browse without cancelling the operation. Failed commits restore the composer with its message intact. Repository changes and quitting wait until the active operation finishes.

History shows a subject-first commit list on the left and the selected commit's details and files in a right sidebar. Enter or `l` opens the detail/diff view, where Tab cycles Files, Diff, and the scrollable Commit message. Below 100 columns, browsing uses the full-width list and details show only the focused pane. Esc returns through fullscreen, file selection, and the commit list. `/` searches, `n`/`N` moves between matches, `b` opens branches, and `a` opens commit actions. Selecting a remote branch creates a local branch with that upstream configured.

Files remains available for tracked source, blame (`b`), and file history (`H`); `s` returns to source. Blame does not accept notes.

## Review comments

In Status, History, and Files' history diffs, `n` comments on a line or selected range, `N` comments on the hunk, and `C` comments on the file. Source supports file, line, and range notes. Notes on historical diffs retain commit identity.

Source and diff previews support [Helix-style code selection](https://docs.helix-editor.com/textobjects.html): `mip` selects a paragraph and `map` includes its trailing empty separator lines. Follow with `n` to comment on that selection. `x` selects a line and repeated `x` extends downward; `v` extends a range with movement. `[p`/`]p` jump to paragraph starts, `gg`/`ge` go to the first/last preview line, and `;` or Esc clears the selection before leaving the pane. Pending commands show their next keys in the footer. These are line-based selections; paragraph and `x` selections stop at hunk boundaries, line-number gaps, and changes between old/new sides. Manually extended ranges must stay within those boundaries to become comments. Whitespace-only lines belong to their paragraph; empty lines separate paragraphs.

Comments appear in bordered inline cards using the terminal's background. The active card shows its target, a visible input area, and save/cancel actions; a cyan gutter links it to the relevant code range. Saved comments use a quieter frame, with stale targets explicitly marked. The footer shows the selected line count before you open the composer.

The inline editor supports cursor movement, Home/End, Delete/Backspace, and multiline paste. **Enter saves; Shift-Enter inserts a newline.** Ctrl-S also saves. Invalid input stays in the editor, and Esc asks before discarding changed text. Shift-Enter requires a terminal that reports modified Enter; the application requests the enhanced keyboard protocol.

Use `e` to edit, `E` for the configured external editor, and `dd` to delete. When notes overlap, choose the intended scope from the note picker. `[n`/`]n` jumps between notes in the current document; `[c`/`]c` jumps between diff hunks. `u` and Ctrl-R undo and redo review changes.

`y` copies the review directly as Markdown through `wl-copy` (or the configured clipboard executable). The footer shows the note count and `*` for unexported changes. Failed copying preserves that state. Notes are session-only; quitting with unexported changes requires confirmation.

## Configuration

Configuration lives at `$XDG_CONFIG_HOME/tuigit-git/config.toml` (normally `~/.config/tuigit-git/config.toml`). Supported settings are `status_pane_percent` (20–45), `editor` (defaults to `$VISUAL`, then `$EDITOR`), and `clipboard` (defaults to `wl-copy`; receives `--type text/markdown`). The legacy `theme`, `syntax_palette`, and `worktrunk` fields are accepted for compatibility but do not customize the current interface. Key overrides are not implemented.

The last available view and Status pane width are saved under `$XDG_STATE_HOME/tuigit-git/ui.toml`. Review notes and operation output are not persisted. Missing optional editors, clipboard tools, or Helix highlighting runtimes are handled when those features are used.

## Opening files

In Status and the History diff pane, `o` opens the selected working-tree file in Helix (`hx` on `PATH`) and returns to tuigit when the editor exits. Diff rows with a new-side line number open at that line. Staged and historical content is not opened as a separate snapshot; missing or deleted working-tree files report an error.

In the Status diff pane, `l` enters fullscreen review. Further `l` presses scroll horizontally, and Esc returns to the file tree. In the History diff pane, `l` enters fullscreen review and Esc closes fullscreen first.

## Provenance

Selected backend crates were imported from [GitUI](https://github.com/gitui-org/gitui) 0.28.1 at commit `2fa693cb6ed431b21ebc300dd02e83c2476699ce`. GitUI is MIT licensed; its license and copyright notice are preserved in [`crates/LICENSE.md`](../../crates/LICENSE.md).

The history graph is visually inspired by [git-igitt](https://github.com/mlange-42/git-igitt) at commit `508d51379944f3ce612ae8b1a20d7b62cdc3a25a`. No git-igitt source is included. Wide graphs display an explicit overflow marker; octopus-merge rendering remains deferred.
