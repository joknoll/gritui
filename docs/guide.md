# Guide

See the [README](../README.md) to install and launch GritUI. This guide covers navigation, each view, comments, and settings.

## Navigation

| Keys | Action |
| --- | --- |
| `1` / `2` / `3` / `4` | Status / History / Files / Tickets |
| `Tab` / `Shift-Tab` | Change pane focus |
| `j` / `k` or `↓` / `↑` | Move the selection or scroll |
| `PgUp` / `PgDn` | Move one page |
| `gg` / `G` | First / last item in a list |
| `h` / `l` | Collapse / expand a tree entry, open a pane, or scroll horizontally, depending on focus |
| `Esc` | Go back, leave fullscreen, or cancel |
| `?` | Show every key of the current view, then the keys that work everywhere and in comments, full screen; scroll with `j` / `k`, `PgUp` / `PgDn`, or `g` / `G`. Close with `Esc`, `?`, or `q`. |
| `O` | Show the log of the last commit, fetch, push or ticket sync; scroll and close it like help |
| `q` | Quit |

The header shows the current view, repository, and branch. A `›` marks the focused pane. The footer shows shortcuts for the current focus, comment count, and whether comments need copying. Prompts and editors open at the bottom of the screen. Confirm with `y`, `1`, or `Enter`; decline with `n` or `2`; dismiss with `Esc`.

The line above the footer shows status, errors, and Git operation progress. Press `O` to view the latest commit, fetch, push, or ticket sync log. GritUI waits to show a completed revert or reword confirmation until other prompts and editors are closed.

### Text fields

Every text field edits the same way: searches, branch names, the file finder, ticket prompts, the commit editor and comments.

| Keys | Action |
| --- | --- |
| `←` / `→`, `Home` / `End` | Move the cursor; in a multi-line editor `Home` / `End` work on the current line and `↑` / `↓` move between lines |
| `Backspace` / `Delete` | Delete before / after the cursor |
| `Ctrl-w` or `Alt-Backspace` | Delete the word before the cursor |
| `Ctrl-u` | Delete to the start of the line |

Paste inserts at the cursor. One-line fields turn pasted line breaks and tabs into spaces.

## Status

The **Unstaged** and **Staged** trees show file counts and status letters: `A` added or untracked, `M` modified, `D` deleted, `R` renamed, `T` type change, `U` conflicted. Conflicts appear in Unstaged. The selected file's unified diff shows hunk headers, syntax colors when available, and word-level changes on paired lines.

If a diff is unavailable, press `R` to retry.

- `w` switches lists. `Tab` cycles Unstaged → Staged → diff.
- `l` expands a directory or opens the selected file's diff. In the diff, `l` goes fullscreen, then `h` / `l` scroll horizontally. `Esc` returns to the list.
- `<` / `>` resize the file lists in 2-point steps. GritUI remembers the width.
- `o` opens the working-tree file in the external editor. In a diff, the argument is `path:line` when a line is selected.

### Stage and discard

| Selection | `Enter` | `r` |
| --- | --- | --- |
| File in Unstaged / Staged | Stage / unstage the file | Confirm discard of an unstaged change; an untracked file is deleted |
| Directory in Unstaged / Staged | Stage / unstage the entries listed under it | |
| Hunk header or changed line in the diff | Stage / unstage that hunk or line | Confirm discard of that unstaged hunk or line |

`a` stages or unstages the focused list. Whole-file staging uses the file's current contents; bulk staging is limited to paths shown in Status. Hunk and line staging requires a tracked regular file whose diff still matches the preview. Wait for pending refreshes or writes to finish before staging again. Staging a conflicted file marks it resolved. GritUI refuses to discard changes if they no longer match the preview.

### Commit

In the Staged list, `c` opens the message editor at the bottom of the screen when changes are staged. It loads a pending Git message if one exists. Type at the cursor, use `Enter` for a newline and `Tab` to indent; the [text field keys](#text-fields) move and delete. The footer counts the subject's characters and flags subjects over 50; they are still accepted.

- `Ctrl-s` or `Ctrl-d` submits. `Ctrl-a` loads the `HEAD` message and switches to amend. An amend is refused if `HEAD` moved after the editor opened.
- `Esc` cancels editing. While a commit runs, `Esc` hides the editor and `1` / `2` / `3` switch views.
- Git commit hooks apply, as do `commit.gpgsign`, `gpg.format`, and `user.signingkey`. A failed hook or signing error keeps the editor open. The editor shows the error and the last lines of any available hook output. SSH signing keys specified as `~/…` are expanded.

### Fetch and push

- `f` fetches every configured remote and reports the ref-result count per remote. A failed remote does not stop the rest.
- `p` asks for confirmation, then pushes using Git's configured destination, refspecs, and `push.pushOption` values. It reports each ref as `updated`, `up to date`, `deleted`, `non-fast-forward`, or `fetch first`. Any rejection fails the push. `push.autoSetupRemote` can set the upstream after a successful push.

Beside the checked-out branch in Status, `↑` counts commits only in the local branch and `↓` counts commits only in its upstream. These counts use the **local tracking ref**; fetch updates remote-tracking refs. They are not a live server comparison or a preview of the push destination. A branch without a configured upstream shows `no upstream`.

Use Git to pull, merge, rebase, stash, or force-push.

## History

History shows local and remote-tracking branches, tags, and `HEAD` in a commit graph. It loads more commits as needed. Each row shows the subject, ref hints, and relative age when space allows. At 100 columns or wider, the sidebar also shows the full commit message, metadata, and changed files.

History draws connected commit nodes on Ghostty, kitty 0.36.2 or newer, and Rex 1.0.2 or newer. Other terminals use the classic graph by default. `GRITUI_GRAPH=connected` enables connected nodes on other terminals or fonts that support the same branch-drawing glyphs; `GRITUI_GRAPH=classic` forces the fallback.

`/` searches commit IDs, subjects, authors, emails, and refs without regard to case. Use `n` / `N` for the next / previous match and `Esc` to clear the search.

### Commit detail

`Enter` or `l` opens a commit. `Tab` cycles three panes; below 100 columns, only the focused pane is shown.

- **Files:** Browse the changed-file tree. `Enter` or `l` on a file opens its diff.
- **Diff:** Inspect that file's change. `l` goes fullscreen and `o` opens the working-tree file at the selected line when available. Review comments work here. Press `s` to read the full file as it was in this commit, starting at the selected line. On a deleted line it opens the first-parent version instead. The source preview is read-only and shows the revision it loaded; `Esc` returns to the same diff. As in Files, binary, non-UTF-8, symlink, and oversized files cannot be previewed.
- **Commit:** Read the author, date, ID, refs, and full message. Scroll with `j` / `k`, `PgUp` / `PgDn`, `Home` / `End`, or `gg` / `G`.

`Esc` returns from the diff or message to Files and then to the commit list.

### Branches

`b` opens the branch list. `*` marks `HEAD` and `→` shows a local branch's upstream. Use `/`, `n`, and `N` to search names; `Esc` or `b` closes the list.

| Key | Action |
| --- | --- |
| `Enter` | Check out a local branch. On a remote-tracking branch, confirm checkout of the local branch with the same name, or create a tracking branch if that name is available. |
| `c` | Name a branch at the commit selected in History. Then `y` creates and checks it out, `n` creates it without checkout, and `Esc` cancels. |
| `r` | Rename a local branch. |
| `d` | Delete a local branch other than the current one. The confirmation shows a `git branch <name> <id>` recovery command. Merged-branch and worktree checks apply. |
| `=` | Compare the current branch with the selected branch as the base. Does not check out either branch. |

### Compare branches

The comparison shows committed changes on the current branch since it diverged from the selected branch. The heading names both branches and shows the exact merge base and `HEAD` being compared.

`Enter` or `l` focuses a file's diff. On narrow terminals only the focused pane is shown. `v` marks or unmarks a file as viewed. `R` refreshes the comparison and clears marks for files whose diffs changed. `Esc` backs out to the file list and then to Branches. The comparison is read-only and does not take inline comments.

### Commit actions

`a` opens the action menu for the selected commit. Choose with `j` / `k` and `Enter`, or press an entry's number.

- **Reword** (also `r` in the commit list or detail): Edit the message externally. The confirmation shows how many commits will be rewritten. Reword rewrites the selected commit and its descendants on the current branch without changing the `HEAD` tree. It refuses merges, honors `commit.gpgsign`, skips post-rewrite hooks, and marks review comments on the old commit stale.
- **Revert:** Confirm a revert of one non-merge commit. A clean revert commits immediately. If it conflicts or would be empty, GritUI leaves Git's revert in progress: resolve and stage the files in Status, then finish with `git revert --continue` or `git revert --abort`. GritUI refuses to commit or start another revert until then.
- **Soft reset to selection** / **Mixed reset to selection:** Move the current branch to the selected commit. Soft reset leaves the index alone; mixed reset replaces it with the target tree. To undo the last commit, select its parent.

Resets require an attached local branch; like `git reset`, the target can be any commit. The confirmation describes the effect. If the branch moves before confirmation is applied, the reset is refused. No reset here writes working-tree files; there is no hard reset.

## Files

Browse tracked files in the index. Directories start collapsed, with subdirectories listed first. Names sort without regard to ASCII case and in natural number order (`file2` before `file10`). Press `l` or `Enter` to expand a directory or view a file. `Tab` switches panes; `h` / `l` scroll horizontally in content. Press `Esc` to return to the tree or leave file history, and `R` to reload.

| Key | Mode |
| --- | --- |
| `s` | **Source:** working-tree text with syntax highlighting when available. Files over 2 MiB, symlinks, and files containing NUL or invalid UTF-8 cannot be previewed; only file-level comments are available for them. |
| `H` | **File history:** commits reachable from `HEAD` whose content at the exact path differs from their first parent, in date order. No rename following or mode-only changes. Select a commit and press `Enter` or `l` to focus the file diff. |

In the Files tree, `/` finds tracked files by any part of their full path, ignoring case. Results include files in collapsed directories. Use `↑` / `↓` to select, `Enter` to reveal and preview the file, or `Esc` to leave the tree as it was.

## Tickets

Press `4` to browse the repository's TicGit board. Todo contains assigned tickets, In Progress includes blocked and review tickets, and Done contains resolved, duplicate, and won't-fix tickets. Press `b` for the backlog of new tickets. Invalid tickets are hidden. Each card shows the title, the exact TicGit state, the priority, the milestone (`◆v1`), the owner, and, when there is room, the points and tags. People appear by their `ti users` nick, or your own `user.name` for your `user.email`; anyone else shows the part of their email before `@` on cards and the whole email in the details. The line above the lanes shows `local · editable` and the name your changes are recorded under for the local TicGit store, or `read-only` and the ref for a serialized snapshot. Use `h` / `l` to switch lanes, `j` / `k` to select a ticket, and `Enter` to read its description and comments. Use `/` to filter and `Esc` to close the details or clear the filter.

The board reads the local git-meta database used by `ti list`, including unsynced changes, and reloads when the database changes. If no local TicGit database exists, it can read a serialized git-meta snapshot. After fetching a snapshot, press `R` to reload. With the default namespace, fetch one with:

```sh
git fetch origin refs/meta/main:refs/meta/remotes/main
```

### Changing tickets

Ticket changes require a local TicGit store and the `ti` command installed. Press `I` to initialize a local store after confirmation. The new store is empty until synced. A board loaded from a serialized snapshot is read-only until a local store exists.

GritUI runs `ti` in the worktree. Ticket changes stay in the local store until you sync them with `S`. TicGit records changes under Git's `user.email`, or as `unknown` when it is not set.

| Keys | Action |
| --- | --- |
| `n` | Create a ticket. Type the title, then press `Enter`, or `Ctrl-E` to also open it in the external editor for a description. The ticket starts in Backlog, unassigned |
| `H` / `L` | Move the card to the previous / next lane. `L` in Backlog promotes the ticket to Todo, and `H` in Todo returns it to Backlog |
| `s` | Choose the exact state, such as `blocked`, `review`, `wontfix`, or `invalid` |
| `A` | Assign the ticket to the repository's `user.email` without changing its state. This needs `user.email` set |
| `a` | Choose the assignee: Unassigned, you, the `ti users` people, or anyone the board mentions. Type to filter; text that matches no one is offered as `Use "…"` and must be an email or a `ti users` nick |
| `P` | Set the priority, a whole number where lower is more important. Clear the field to remove it |
| `t` | Edit the tags, separated by spaces or commas. GritUI adds and removes only what changed |
| `m` | Choose a milestone already on the board, type a new one, or pick No milestone |
| `e` | Edit the title and description in the external editor. The first line is the title |
| `c` | Add a comment |
| `S` | Sync tickets with the git-meta remote after confirmation |
| `f` / `p` | Fetch / push, as in Status |

Moving a card changes its state to match the lane. Assigning a person does not move it. After an edit, the board reloads and keeps the ticket selected; new tickets are selected in Backlog. If `ti` fails, the error appears above the footer. Unchanged values are not written. The edit keys also work in ticket details, which show the milestone, points, and creator.

### Syncing tickets

`S` runs `ti sync`, which pulls ticket metadata from the git-meta remote and then pushes local ticket changes to it. Like `ti`, GritUI syncs with the first remote that has `remote.<name>.meta` set, else `origin`, else the first remote. If that remote has no `refs/<namespace>/main` yet, GritUI first pushes an empty start commit there, because `ti sync` cannot pull from a remote without one. Sync runs like fetch and push: progress appears above the footer, `O` shows its output, and the board reloads when it finishes. `f` and `p` fetch and push exactly as in Status; `S` and `p` both ask first because they write to the remote.

## Comments

Leave comments on Status and History diffs, Files source, or file-history diffs. GritUI keeps them for the session only, with no saved copy or posting to a hosting service. `y` copies all comments to the clipboard as Markdown. Each comment appears under its target as a tinted block with a bar in the comment colour. The footer counts comments and shows `not copied` when they changed after the last copy; quitting then asks first.

Comments on a commit diff appear in both History and Files history for that commit and path. Status diff comments follow the worktree path.

| Keys | Action |
| --- | --- |
| `n` / `C` | Comment on a line or range / a file |
| `v` | Start or end a range; move with `j` / `k` to extend it |
| `[c` / `]c`, `[n` / `]n` | Previous / next hunk or comment |
| `Ctrl-d` / `Ctrl-u`, `Ctrl-f` / `Ctrl-b` | Move down / up 10 lines, or down / up 20 lines |
| `;` or `Esc` | Clear the selection |
| `e` / `E` | Edit inline / in the external editor |
| `dd` | Delete a comment |
| `y` | Copy all comments as Markdown |

- **Selection:** In source, select contiguous lines. In a diff, the range must be contiguous and on one side of one hunk. Deleted lines refer to the old side. Comments appear under their target. When several comments match the cursor, `e`, `E`, and `dd` open a chooser; pick with `j` / `k` and `Enter` or by number.
- **Editing:** `Enter` or `Ctrl-s` saves. `Shift-Enter` inserts a newline, `Tab` indents, and the [text field keys](#text-fields) move and delete. Paste works; blank comments are rejected. `Esc` asks before discarding unsaved changes. `E` opens the comment in a temporary Markdown file for the external editor. On an uncommented line, it starts a new comment.
- **Anchors:** A comment moves when its excerpt and context match a unique location. If there is no unique match, the comment is kept but marked stale. Renamed paths, reworded commits, and source paths no longer tracked also leave stale comments.
- **Export:** Copy sends a numbered `## Review notes` list with targets such as `` `path:12-14` ``, `` `path:7 (old)` ``, `` `abcd1234:path:3` ``, or `` `path:3` (source) ``. Stale comments are labeled `(stale)`. Copy has a five-second timeout; success clears `not copied`.

## Settings

The optional config file is `$XDG_CONFIG_HOME/gritui/config.toml` (default `~/.config/gritui/config.toml`). Unknown keys prevent startup. Legacy keys `theme`, `syntax_palette`, and `worktrunk` are ignored.

| Key | Default | Meaning |
| --- | --- | --- |
| `status_pane_percent` | `30` | Status list width, clamped to 20–45. Used until a saved width takes precedence. |
| `editor` | `$VISUAL`, then `$EDITOR` | Shell command for file editing (`o`), external comment editing (`E`), and reword. GritUI passes the file argument after the command and gives the editor the terminal until it exits. Editor failures are reported; `o` triggers a Status refresh after editing. |
| `clipboard` | `wl-copy` | Executable that takes Markdown on stdin and is called with `--type text/markdown`. This is not a shell command; use a wrapper if different arguments are needed. |

GritUI stores the last view and Status list width in `$XDG_STATE_HOME/gritui/ui.toml` (default `~/.local/state/gritui/ui.toml`).

Git settings include `status.showUntrackedFiles`, `status.renames` / `diff.renames`, signing, remote and push options, and credential helpers. When `status.showUntrackedFiles` is unset, GritUI lists untracked files individually (`all`) instead of collapsing their directories (`normal`).

### Highlighting

Syntax highlighting is built in and uses the Dark+ colors. At startup GritUI asks the terminal for its foreground and background colors and derives the interface colors from them, so muted text, selections and diff backgrounds suit light and dark terminals alike; accents come from the Dark+ theme, and syntax colors that would be hard to read on the terminal's background are brightened or darkened. Terminals that don't answer are treated as dark. `COLORTERM=truecolor` enables exact colors; otherwise colors are reduced to the 256-color palette, or to the 16 ANSI colors when `TERM` doesn't mention 256. GritUI picks the language from the file extension, from names such as `Makefile`, `justfile`, and `Dockerfile`, or from a shebang line. Other files show plain text.

The default build highlights Bash, C, C++, CMake, CSS, diff, Dockerfile, Elixir, Erlang, fish, `.gitattributes`, Go, GraphQL, HCL, HTML, INI, Java, JavaScript, JSON, just, KDL, Lua, Make, Markdown, Meson, Nix, PHP, Protocol Buffers, Python, R, RON, Ruby, Rust, SCSS, SSH config, TOML, TSX, TypeScript, Vim script, XML, YAML, Zig, and Zsh. Install with `--features extra-languages` to add C#, Haskell, Julia, Kotlin, OCaml, Perl, Scala, SQL, and Swift (about 35 MB more). Markdown highlighting covers headings and code blocks, not inline formatting.

## Repositories

Run `gritui [PATH]` to open the repository containing `PATH` (defaults to `.`). Use `--help` or `--version` for command-line options. Bare repositories and paths with invalid UTF-8 are not supported. GritUI also refuses Git target overrides such as `GIT_DIR` and `GIT_WORK_TREE`.

GritUI refreshes Status when the worktree changes and History when refs change. Press `R` to reload Status or Files manually.
