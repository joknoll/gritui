//! Index state that exact edits check under index lock.
use grit_lib::{
    config::{ConfigSet, parse_git_config_maybe_bool},
    index::{Index, IndexEntry, IndexFile, IndexLoadOptions, SparseIndexLoad},
    objects::{FileMode, ObjectId, TreeEntry},
    porcelain::status::UntrackedMode,
    repo::Repository,
    state::HeadState,
};
use rootcause::prelude::ResultExt;
use std::collections::HashSet;

use super::path::parents;
use crate::repository::{
    RepositoryError, RepositoryResult,
    error::{fail, selection_changed},
};

// Index edits load after locking and must preserve sparse directory entries.
pub(super) fn load_edit_index(index: IndexFile<'_>) -> RepositoryResult<Index> {
    index
        .load(&IndexLoadOptions::default().with_sparse(SparseIndexLoad::Preserve))
        .context(RepositoryError::Operation("loading locked index"))
}

/// Resolve index entry's Git merge stage without trusting it as array index.
pub(super) fn stage_slot<T>(
    slots: &mut [Option<T>; 4],
    stage: u8,
) -> RepositoryResult<&mut Option<T>> {
    slots
        .get_mut(usize::from(stage))
        .ok_or_else(|| selection_changed().attach("the selected index entry has an invalid stage"))
}

pub(super) fn status_untracked_mode(config: &ConfigSet) -> RepositoryResult<UntrackedMode> {
    // GritUI defaults to individual files, unlike Git's `normal` default.
    let Some(value) = config
        .get("status.showUntrackedFiles")
        .context(RepositoryError::Operation("reading untracked file mode"))?
    else {
        return Ok(UntrackedMode::All);
    };
    // Like Git, boolean false means `no` and true means `normal`.
    Ok(match parse_git_config_maybe_bool(&value) {
        Some(false) => UntrackedMode::No,
        Some(true) => UntrackedMode::Normal,
        None if value == "normal" => UntrackedMode::Normal,
        None => UntrackedMode::All,
    })
}

#[derive(PartialEq)]
pub(super) struct FileState {
    oid: ObjectId,
    mode: FileMode,
    intent_to_add: bool,
}

impl From<&IndexEntry> for FileState {
    fn from(entry: &IndexEntry) -> Self {
        Self {
            oid: entry.oid,
            mode: entry.mode,
            intent_to_add: entry.intent_to_add(),
        }
    }
}

/// Every index field a bulk edit checks before replacing entry.
#[derive(PartialEq)]
pub(super) struct IndexState {
    oid: ObjectId,
    mode: FileMode,
    skip_worktree: bool,
    assume_unchanged: bool,
    intent_to_add: bool,
}

impl From<&IndexEntry> for IndexState {
    fn from(entry: &IndexEntry) -> Self {
        Self {
            oid: entry.oid,
            mode: entry.mode,
            skip_worktree: entry.skip_worktree(),
            assume_unchanged: entry.assume_unchanged(),
            intent_to_add: entry.intent_to_add(),
        }
    }
}

/// Directories a sparse index keeps as single placeholder entries.
pub(super) fn sparse_directories(index: &Index) -> HashSet<&[u8]> {
    index
        .entries()
        .iter()
        .filter(|entry| entry.is_sparse_directory_placeholder())
        .map(|entry| entry.path.strip_suffix(b"/").unwrap_or(&entry.path))
        .collect()
}

pub(super) fn inside_sparse_directory(path: &[u8], directories: &HashSet<&[u8]>) -> bool {
    directories.contains(path) || parents(path).any(|parent| directories.contains(parent))
}

pub(super) fn from_head(path: Vec<u8>, entry: &TreeEntry) -> RepositoryResult<IndexEntry> {
    if !matches!(
        entry.mode,
        FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK | FileMode::GITLINK
    ) {
        return Err(fail("cannot restore an unsupported HEAD file mode"));
    }
    // Worktree may hold different content: don't attach its cached stat data.
    Ok(IndexEntry::new(path, entry.oid, entry.mode))
}

/// File at `path` in HEAD as it is now, as index entry, or `None` if HEAD has none.
pub(super) fn head_leaf(repo: &Repository, path: &[u8]) -> RepositoryResult<Option<IndexEntry>> {
    let Some(tree) = repo
        .head_tree()
        .context(RepositoryError::Operation("reading HEAD tree"))?
    else {
        return Ok(None);
    };
    repo.odb()
        .tree_entry_at_path(&tree, path)
        .context(RepositoryError::Operation("looking up exact HEAD path"))?
        .filter(|entry| entry.mode != FileMode::TREE)
        .map(|leaf| from_head(path.to_vec(), &leaf))
        .transpose()
}

/// HEAD as Status snapshot saw it, with tree its partial unstages restore from.
pub(super) struct HeadSnapshot {
    pub(super) head: HeadState,
    pub(super) tree: Option<ObjectId>,
}

impl HeadSnapshot {
    pub(super) fn checked_tree(&self, repo: &Repository) -> RepositoryResult<Option<&ObjectId>> {
        let head = repo
            .references()
            .head()
            .context(RepositoryError::Operation("reading HEAD under index lock"))?;
        if matches!(head, HeadState::Invalid) || head != self.head {
            return Err(selection_changed().attach("HEAD changed or is invalid"));
        }
        // Use tree captured with status snapshot, not another ref resolution.
        if self.tree.is_none() && !head.is_unborn() {
            return Err(selection_changed().attach("status did not record a HEAD tree"));
        }
        Ok(self.tree.as_ref())
    }
}
