//! Index state that exact edits check under the index lock.
use grit_lib::{
    config::ConfigSet,
    index::{Index, IndexEntry, IndexFile, IndexLoadOptions, SparseIndexLoad},
    objects::{FileMode, ObjectId, TreeEntry},
    porcelain::status::UntrackedMode,
    state::HeadState,
};
use rootcause::prelude::ResultExt;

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

pub(super) fn status_untracked_mode(config: &ConfigSet) -> RepositoryResult<UntrackedMode> {
    // GritUI defaults to individual files, unlike Git's `normal` default.
    Ok(
        match config
            .get("status.showUntrackedFiles")
            .context(RepositoryError::Operation("reading untracked file mode"))?
            .as_deref()
        {
            Some("no") => UntrackedMode::No,
            Some("normal") => UntrackedMode::Normal,
            _ => UntrackedMode::All,
        },
    )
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

pub(super) fn from_head(path: Vec<u8>, entry: &TreeEntry) -> RepositoryResult<IndexEntry> {
    if !matches!(
        entry.mode,
        FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK | FileMode::GITLINK
    ) {
        return Err(fail("cannot restore an unsupported HEAD file mode"));
    }
    // The worktree may hold different content: don't attach its cached stat data.
    Ok(IndexEntry::new(path, entry.oid, entry.mode))
}

/// HEAD as a Status snapshot saw it, with the tree its index edits restore from.
pub(super) struct HeadSnapshot {
    pub(super) head: HeadState,
    pub(super) tree: Option<ObjectId>,
}

impl HeadSnapshot {
    pub(super) fn checked_tree(
        &self,
        repo: &grit_lib::repo::Repository,
    ) -> RepositoryResult<Option<&ObjectId>> {
        let head = repo
            .references()
            .head()
            .context(RepositoryError::Operation("reading HEAD under index lock"))?;
        if matches!(head, HeadState::Invalid) || head != self.head {
            return Err(selection_changed().attach("HEAD changed or is invalid"));
        }
        // Use the tree captured with the status snapshot, not another ref resolution.
        if self.tree.is_none() && !head.is_unborn() {
            return Err(selection_changed().attach("status did not record a HEAD tree"));
        }
        Ok(self.tree.as_ref())
    }
}
