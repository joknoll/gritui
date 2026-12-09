# GritUI

GritUI is a terminal Git client built on [Grit](https://github.com/gitbutlerapp/grit), an experimental Rust git library.

## Features

| Feature | Screenshot |
| --- | --- |
| **Status**: Review changes with their diffs. Stage or discard whole files, hunks, or lines, then commit. Add review comments to diffs and copy them as Markdown. | <img src="docs/images/status.webp" width="560" alt="GritUI showing the Status view with a file diff and an inline review comment"> |
| **History**: Browse commits and branches, inspect changes, and compare branches. | <img src="docs/images/history.webp" width="560" alt="GritUI showing the History view with a commit graph and the selected commit's details"> |
| **Files**: Browse tracked files and inspect their history. | <img src="docs/images/files.webp" width="560" alt="GritUI showing the Files view with the file tree and a source preview"> |
| **Tickets**: Browse and manage repository tickets using [TicGit](https://github.com/schacon/ticgit). | <img src="docs/images/tickets.webp" width="560" alt="GritUI showing the Tickets view with a board of TicGit tickets"> |

Press `?` in the app to see the keys for the current view. See the [guide](docs/guide.md) for workflows, settings, and details.

## Installation

Install from source via:

```sh
cargo install --locked --path .
```

Open the current repository, or pass a repository path:

```sh
gritui
# or
gritui /path/to/repo
```

## Project status

> GritUI is personal software I built for my own Git workflow and use myself. It depends on [Grit](https://github.com/gitbutlerapp/grit), an experimental Rust library developed with AI assistance, so behavior and compatibility may change.

Parts of GritUI and its dependencies were developed with assistance from LLMs.

## License

GritUI is licensed under the [MIT License](LICENSE).
