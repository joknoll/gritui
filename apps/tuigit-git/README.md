# tuigit-git

`tuigit-git` is a Linux-first terminal Git client focused on staging, history, source browsing, worktrees, responsive repository operations, and inline review notes.

The application is a hard fork of selected GitUI 0.28.1 backend code under a new minimal interface. It shares this workspace with the standalone `tiui` TicGit board and `tuigit-highlight` library/service. The older `tuigit` review and Pi live-edit application is not included.

Implementation status and accepted product decisions are tracked in [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md).

## Provenance

Selected backend crates were imported from [GitUI](https://github.com/gitui-org/gitui) 0.28.1 at commit `2fa693cb6ed431b21ebc300dd02e83c2476699ce`. GitUI is MIT licensed; its license and copyright notice are preserved in [`crates/LICENSE.md`](../../crates/LICENSE.md).

The planned history graph is visually inspired by [git-igitt](https://github.com/mlange-42/git-igitt) at commit `508d51379944f3ce612ae8b1a20d7b62cdc3a25a`. No git-igitt source is currently included.
