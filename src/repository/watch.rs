//! Git topology and the relative paths an OS watcher needs to observe.
use std::path::Path;

use grit_lib::{
    index::{IndexLoadOptions, worktree_path_from_index_rel},
    progress::{CancelToken, NullProgress},
    repo_relpath::storage_bytes,
    status::{UntrackedCachePolicy, UntrackedOptions},
};
use rootcause::Report;

use super::SessionTarget;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RefreshScope {
    #[default]
    None,
    Status,
    History,
}

impl RefreshScope {
    pub(crate) fn merge(&mut self, other: Self) {
        if other > *self {
            *self = other;
        }
    }
}

/// Keep the failing step available for the runtime's outer watcher context.
pub(crate) struct WatchPathError {
    pub(crate) step: &'static str,
    pub(crate) cause: Report,
}

impl WatchPathError {
    fn new(step: &'static str, cause: grit_lib::error::Error) -> Self {
        Self {
            step,
            cause: Report::<grit_lib::error::Error>::new(cause).into_dynamic(),
        }
    }
}

/// Visit tracked paths first, so their coverage survives a later untracked scan error.
pub(crate) fn visit_worktree_paths(
    target: &SessionTarget,
    mut visit: impl FnMut(&Path),
) -> Result<(), WatchPathError> {
    let repo = target.open().map_err(|error| WatchPathError {
        step: "opening watcher repository",
        cause: error.into_dynamic(),
    })?;
    let mut index = repo
        .index()
        .load(&IndexLoadOptions::default())
        .map_err(|error| WatchPathError::new("loading watcher index", error))?;
    for entry in index.entries() {
        visit(&worktree_path_from_index_rel(Path::new(""), &entry.path));
    }
    // Directory coverage is independent of Status's untracked-file setting.
    let (untracked, _) = repo
        .status()
        .untracked(
            &mut index,
            &UntrackedOptions::default()
                .with_show_all(true)
                .with_cache(UntrackedCachePolicy::Skip),
            &mut NullProgress,
            &CancelToken::never(),
        )
        .map_err(|error| WatchPathError::new("discovering untracked watch paths", error))?;
    for stored in &untracked {
        // An embedded repository is a single entry, not another tree to watch.
        let bytes = storage_bytes(stored.trim_end_matches('/'));
        visit(&worktree_path_from_index_rel(Path::new(""), &bytes));
    }
    Ok(())
}

pub(crate) struct PathChange {
    pub(crate) scope: RefreshScope,
    pub(crate) rebuild: bool,
}

/// For a file of the local `TicGit` store, whether it holds ticket data: the database and its
/// write-ahead log do; SQLite's shared-memory index and rollback journal do not. `None` for
/// any other path. Readers such as the Tickets board touch only the index, so they cannot
/// trigger themselves.
pub(crate) fn ticket_store_file(path: &Path, git_dir: &Path) -> Option<bool> {
    let name = path
        .strip_prefix(git_dir)
        .ok()?
        .to_str()?
        .strip_prefix(super::tickets::DATABASE)?;
    match name {
        "" | "-wal" => Some(true),
        "-shm" | "-journal" => Some(false),
        _ => None,
    }
}

pub(crate) fn classify_path(path: &Path, git_dir: &Path, common_dir: &Path) -> PathChange {
    let rebuild = path.file_name().is_some_and(|name| name == ".gitignore")
        || path == common_dir.join("config")
        || path == common_dir.join("info/exclude")
        || path == git_dir.join("config.worktree")
        || path == git_dir.join("index");
    let relative = path
        .strip_prefix(common_dir)
        .or_else(|_| path.strip_prefix(git_dir))
        .ok();
    let scope = if path == git_dir.join("HEAD")
        || relative.is_some_and(|path| {
            path == Path::new("HEAD")
                || path == Path::new("packed-refs")
                || path.starts_with("refs")
        }) {
        RefreshScope::History
    } else {
        RefreshScope::Status
    };
    PathChange { scope, rebuild }
}
