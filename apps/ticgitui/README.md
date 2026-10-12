# tiui

A standalone repository-local TicGit kanban TUI. It has no Herdr dependency and can run in a regular terminal or inside a Herdr scratchpad.

The default board shows three columns:

- Todo: `assigned`
- In Progress: `in-progress`, `blocked`, `review`
- Done: `resolved`, `wontfix`, `duplicate`

New tickets use TicGit's `new` state and appear in a separate full-width Backlog list. Press `b` to switch between the board and Backlog, `L` to promote a Backlog ticket to Todo, or `H` on a Todo ticket to return it to Backlog. Moving a ticket into In Progress or Done sets `in-progress` or `resolved`; its exact TicGit state otherwise remains visible. Archiving sets a ticket to `invalid` after confirmation, hides it from the board, and preserves its metadata.

## Install and run

```sh
cargo install --path apps/ticgitui --locked
cd /path/to/repository
tiui
```

By default, `tiui` discovers the Git repository from the current directory. Pass a repository path as its sole argument to open another repository:

```sh
tiui /path/to/repository
```

TicGit must already be initialized. `tiui` does not pull or push ticket metadata.

## Controls

| Key               | Action                                                      |
| ----------------- | ----------------------------------------------------------- |
| `h j k l`, arrows | Navigate                                                    |
| `H`, `L`          | Move the selected ticket; promote from or return to Backlog |
| `b`               | Toggle Board and Backlog                                    |
| `x`               | Archive as `invalid` after confirmation                     |
| `Enter`           | Open details                                                |
| `d`               | Archive immediately from Todo; open details elsewhere       |
| `a`, `e`          | Create or edit                                              |
| `c`               | Add a comment                                               |
| `/`               | Filter                                                      |
| `r`               | Refresh                                                     |
| `?`               | Help                                                        |
| `q`               | Close                                                       |

The create dialog accepts only a title and assigns the effective Git `user.email`. Press `Enter` to create, or `Ctrl+e` to create and immediately open the new ticket in the editor. Press `e` on an existing ticket to edit its title and description in `$VISUAL`, then `$EDITOR`, falling back to Helix (`hx`). The editor buffer uses the first line as the title and everything after it as the description. Saving and closing the editor updates the ticket. Comments are native TicGit ticket comments: `c` writes one into the ticket's Git metadata, and the detail view displays the comment history.
