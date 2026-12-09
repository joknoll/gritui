use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use grit_lib::{
    config::ConfigSet,
    diff::DiffStatus,
    error::Error as GritError,
    index::{Index, sparse_checkout::SparseCheckout},
    objects::FileMode,
    path_validate::ProtectOptions,
    porcelain::{
        restore::RestoreOptions,
        status::{StatusModel, UntrackedMode},
    },
    progress::{CancelToken, NullProgress},
    repo::Repository,
    repo_relpath::{
        storage_bytes, stored_directory_marker_parent, stored_path_is_directory_marker,
    },
};
use rootcause::prelude::ResultExt;

use super::{
    bulk::BulkUnstageTargets,
    index::{
        FileState, HeadSnapshot, head_leaf, load_edit_index, stage_slot, status_untracked_mode,
    },
    patch::{self, DiscardApproval, DiscardDiffSnapshot, StageSnapshot},
    path::{self, check_path, is_below},
    selection::{PartialSelection, PathScope},
};
use crate::repository::{
    RepositoryError, RepositoryResult, SessionTarget,
    error::{fail, selection_changed},
};

/// One exact edit of selected Status path.
/// Bulk scopes and repository-wide changes are separate `Mutation`s.
pub(crate) struct FileEdit {
    /// Stored repo-relative path from Status snapshot, not pathspec.
    pub(crate) path: String,
    pub(crate) action: EditAction,
}

/// What exact edit does to its path; each partial edit carries check its diff was shown with.
pub(crate) enum EditAction {
    /// Stage worktree file; collapsed untracked directory stages its files instead.
    Stage,
    StageDeletion,
    StagePart {
        selection: PartialSelection,
        snapshot: Option<StageSnapshot>,
    },
    Unstage,
    UnstagePart {
        selection: PartialSelection,
        /// `status_diff_snapshot` of staged diff the selection was made in.
        snapshot: u64,
    },
    /// Discard path's working-tree change; reverting commit is `Command::Revert`.
    Discard {
        opening_generation: u64,
    },
    DiscardPart {
        selection: PartialSelection,
        approval: DiscardApproval,
    },
}

impl EditAction {
    /// Status generation a discard was confirmed in; other edits carry none.
    pub(crate) const fn opening_generation(&self) -> Option<u64> {
        match self {
            Self::Discard { opening_generation } => Some(*opening_generation),
            Self::DiscardPart { approval, .. } => Some(approval.generation),
            Self::Stage
            | Self::StageDeletion
            | Self::StagePart { .. }
            | Self::Unstage
            | Self::UnstagePart { .. } => None,
        }
    }
}

pub(in crate::repository) struct FileEditTargets {
    pub(super) generation: u64,
    untracked_mode: UntrackedMode,
    head: HeadSnapshot,
    staged: HashMap<String, Option<FileState>>,
    bulk_unstage: BulkUnstageTargets,
    worktree: HashMap<String, WorktreeTarget>,
}

struct WorktreeTarget {
    index: SelectedIndex,
    change: WorktreeChange,
    discard: Option<bool>,
}

#[derive(PartialEq)]
enum SelectedIndex {
    Merged(Option<FileState>),
    Unmerged([Option<FileState>; 3]),
}

enum WorktreeChange {
    /// `gitlink` when Status saw repository at path.
    Contents {
        gitlink: bool,
    },
    Deleted,
}

/// Eligible Status target and index evidence to check after locking.
enum ResolvedEdit<'a> {
    Unstage {
        expected: &'a Option<FileState>,
        part: Option<UnstagePatch>,
    },
    Worktree {
        expected: &'a SelectedIndex,
        action: WorktreeEdit<'a>,
    },
}

impl ResolvedEdit<'_> {
    fn matches_index(&self, current: &SelectedIndex) -> bool {
        match self {
            // Like `git restore --staged`, whole-file unstage restores HEAD over whatever
            // index holds now. Hunk or line applies only to entry its diff was shown for.
            Self::Unstage { expected, part } => {
                matches!(current, SelectedIndex::Merged(entry) if part.is_none() || entry == *expected)
            }
            Self::Worktree { expected, .. } => current == *expected,
        }
    }
}

struct UnstagePatch {
    selection: PartialSelection,
    snapshot: u64,
}

/// Edit selected on worktree side of Status, including staging into index.
enum WorktreeEdit<'a> {
    Stage {
        gitlink: bool,
    },
    StageDeletion,
    StagePart {
        selection: PartialSelection,
        snapshot: Option<StageSnapshot>,
    },
    Discard {
        was_present: bool,
    },
    DiscardPart {
        selection: PartialSelection,
        snapshot: &'a DiscardDiffSnapshot,
    },
}

impl FileEditTargets {
    pub(in crate::repository) fn from_status(
        generation: u64,
        model: &StatusModel,
        worktree: Option<&Path>,
        config: &ConfigSet,
        untracked_mode: UntrackedMode,
    ) -> Self {
        let conflicts: HashSet<&str> = model.conflicts.iter().map(String::as_str).collect();
        let staged = distinct(model.staged.iter().map(|row| {
            let path = row.path();
            let entry = model.index.get(&storage_bytes(path), 0);
            let target = (row.status != DiffStatus::Unmerged
                && !conflicts.contains(path)
                && (entry.is_some() || row.status == DiffStatus::Deleted))
                .then(|| entry.map(FileState::from));
            (path.to_owned(), target)
        }));
        let capture_discard = |path: &[u8], present| {
            let observed = path::present(worktree?, path, config, false).ok()?;
            (observed == present).then_some(observed)
        };
        let unstaged = model.unstaged.iter().filter_map(|row| {
            let change = if row.status == DiffStatus::Deleted {
                WorktreeChange::Deleted
            } else if matches!(
                row.status,
                DiffStatus::Modified
                    | DiffStatus::TypeChanged
                    | DiffStatus::Added
                    | DiffStatus::Renamed
                    | DiffStatus::Copied
            ) {
                WorktreeChange::Contents {
                    gitlink: row.new_mode == FileMode::GITLINK,
                }
            } else {
                // Conflicts are captured separately; unknown statuses are not edit targets.
                return None;
            };
            Some((
                row.path().to_owned(),
                (!conflicts.contains(row.path())).then(|| {
                    let path = storage_bytes(row.path());
                    let entry = model.index.get(&path, 0);
                    let discard = (row.new_mode != FileMode::GITLINK
                        && matches!(
                            row.status,
                            DiffStatus::Modified
                                | DiffStatus::TypeChanged
                                | DiffStatus::Added
                                | DiffStatus::Deleted
                        )
                        && entry.is_some_and(|entry| {
                            matches!(
                                entry.mode,
                                FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK
                            ) && !entry.skip_worktree()
                                && !entry.assume_unchanged()
                        }))
                    .then(|| capture_discard(&path, !matches!(change, WorktreeChange::Deleted)))
                    .flatten();
                    WorktreeTarget {
                        index: SelectedIndex::Merged(entry.map(FileState::from)),
                        change,
                        discard,
                    }
                }),
            ))
        });
        let untracked = model.untracked.iter().map(|path| {
            let mode = stored_path_is_directory_marker(path).then_some(FileMode::GITLINK);
            (
                stored_directory_marker_parent(path),
                Some(WorktreeTarget {
                    index: SelectedIndex::Merged(None),
                    change: WorktreeChange::Contents {
                        gitlink: mode.is_some(),
                    },
                    discard: mode
                        .is_none()
                        .then(|| capture_discard(&storage_bytes(path), true))
                        .flatten(),
                }),
            )
        });
        let unmerged = model.conflicts.iter().map(|path| {
            let raw = storage_bytes(path);
            let conflict_entries =
                [1, 2, 3].map(|stage| model.index.get(&raw, stage).map(FileState::from));
            // Status gives no mode for resolution, and file/directory conflict never
            // stages directory recursively.
            (
                path.clone(),
                Some(WorktreeTarget {
                    index: SelectedIndex::Unmerged(conflict_entries),
                    change: WorktreeChange::Contents { gitlink: false },
                    discard: None,
                }),
            )
        });
        Self {
            generation,
            untracked_mode,
            head: HeadSnapshot {
                head: model.head.clone(),
                tree: model.head_tree,
            },
            staged,
            bulk_unstage: BulkUnstageTargets::from_status(model, &conflicts),
            worktree: distinct(unstaged.chain(untracked).chain(unmerged)),
        }
    }

    pub(in crate::repository) fn apply(
        &self,
        session: &SessionTarget,
        generation: u64,
        edit: &FileEdit,
    ) -> RepositoryResult<()> {
        self.apply_exact(session, generation, &edit.path, &edit.action)
            .attach_with(|| edit.path.clone())
    }

    fn resolve_exact<'a>(
        &'a self,
        stored_path: &str,
        action: &'a EditAction,
    ) -> Option<ResolvedEdit<'a>> {
        let unstage = |part| {
            Some(ResolvedEdit::Unstage {
                expected: self.staged.get(stored_path)?,
                part,
            })
        };
        let target = self.worktree.get(stored_path);
        let action = match *action {
            EditAction::Unstage => return unstage(None),
            EditAction::UnstagePart {
                selection,
                snapshot,
            } => {
                return unstage(Some(UnstagePatch {
                    selection,
                    snapshot,
                }));
            }
            EditAction::Stage => match target?.change {
                WorktreeChange::Contents { gitlink } => WorktreeEdit::Stage { gitlink },
                WorktreeChange::Deleted => return None,
            },
            EditAction::StageDeletion if matches!(target?.change, WorktreeChange::Deleted) => {
                WorktreeEdit::StageDeletion
            }
            EditAction::StagePart {
                selection,
                snapshot,
            } => WorktreeEdit::StagePart {
                selection,
                snapshot,
            },
            EditAction::Discard { .. } => WorktreeEdit::Discard {
                was_present: target?.discard?,
            },
            EditAction::DiscardPart {
                selection,
                ref approval,
            } if target?.discard == Some(true) => WorktreeEdit::DiscardPart {
                selection,
                snapshot: &approval.snapshot,
            },
            EditAction::StageDeletion | EditAction::DiscardPart { .. } => return None,
        };
        Some(ResolvedEdit::Worktree {
            expected: &target?.index,
            action,
        })
    }

    fn apply_exact(
        &self,
        session: &SessionTarget,
        generation: u64,
        stored_path: &str,
        action: &EditAction,
    ) -> RepositoryResult<()> {
        if generation != self.generation
            || action
                .opening_generation()
                .is_some_and(|opening| opening != generation)
        {
            return Err(selection_changed().attach("status generation no longer matches"));
        }
        let edit = self.resolve_exact(stored_path, action).ok_or_else(|| {
            selection_changed().attach("not a distinct status path for this action")
        })?;
        let path = storage_bytes(stored_path);
        let repo = session
            .open()
            .context(RepositoryError::Operation("opening file repository"))?;
        let index_file = repo.index();
        let mut lock = index_file
            .begin_update()
            .context(RepositoryError::Operation("locking index for file edit"))?;
        // Read current index only after locking, so unrelated newer edits survive.
        let mut index = load_edit_index(index_file)?;
        if !edit.matches_index(&exact_index_state(&index, &path)?) {
            return Err(selection_changed().attach("the selected index entry changed"));
        }
        let config = repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation(
                "reading file edit configuration",
            ))?;
        let protect = ProtectOptions::from_config(&config);
        check_path(&path, FileMode::REGULAR, protect)?;

        let action = match edit {
            ResolvedEdit::Unstage { part, .. } => {
                self.apply_unstage_to_index(
                    &repo,
                    &mut index,
                    &path,
                    &config,
                    protect,
                    part.as_ref(),
                )?;
                let result = index_file.commit_update(&mut lock, &mut index, false);
                let context = if matches!(&result, Err(GritError::Hook(_))) {
                    // Grit runs this hook only after replacing index.
                    if part.is_some() {
                        "selection unstaged, but post-index-change hook failed"
                    } else {
                        "file unstaged, but post-index-change hook failed"
                    }
                } else {
                    "writing index after unstage"
                };
                return result.context(RepositoryError::Operation(context));
            }
            ResolvedEdit::Worktree { action, .. } => action,
        };
        let current = index.get(&path, 0);
        match action {
            WorktreeEdit::Discard { was_present } => {
                if current.is_none() && status_untracked_mode(&config)? != self.untracked_mode {
                    return Err(
                        selection_changed().attach("the untracked file display mode changed")
                    );
                }
                let worktree = repo
                    .work_tree()
                    .ok_or_else(|| fail("discard requires a worktree"))?;
                if path::present(worktree, &path, &config, false)? != was_present
                    || index
                        .entries()
                        .iter()
                        .any(|entry| is_below(&entry.path, &path))
                {
                    return Err(selection_changed()
                        .attach("selected path is no longer the same kind of leaf"));
                }
                if current.is_none() {
                    return path::remove_untracked(worktree, &path);
                }
                // Checkout restore acquires its own index lock. Untracked removal above
                // and partial discard below keep this lock until edit finishes.
                drop(lock);
                return repo
                    .checkout()
                    .restore(
                        &RestoreOptions::new(vec![path::literal(&path)]),
                        &mut NullProgress,
                        &CancelToken::never(),
                    )
                    .map(|_| ())
                    .context(RepositoryError::Operation(
                        "discarding selected file changes",
                    ));
            }
            WorktreeEdit::DiscardPart {
                selection,
                snapshot,
            } => {
                return patch::discard::reverse(&repo, &index, stored_path, selection, snapshot);
            }
            WorktreeEdit::StagePart {
                selection,
                snapshot,
            } => {
                let (Some(entry), Some(snapshot)) = (current, snapshot) else {
                    return Err(fail("partial staging requires a tracked regular-file diff"));
                };
                let replacement =
                    patch::stage::forward(&repo, &index, entry, stored_path, selection, snapshot)?;
                index.add_or_replace(replacement);
            }
            // Like `git add`, missing tracked path stages its removal, conflict stages included.
            WorktreeEdit::Stage { gitlink } => {
                let worktree = repo
                    .work_tree()
                    .ok_or_else(|| fail("stage requires a worktree"))?;
                let gitlink = gitlink || path::is_gitlink(&index, &path);
                if path::present(worktree, &path, &config, gitlink)? {
                    path::stage(&repo, &mut index, &[&path])?;
                } else if index
                    .entries()
                    .iter()
                    .any(|e| e.path == *path && (e.skip_worktree() || e.assume_unchanged()))
                {
                    return Err(selection_changed()
                        .attach("the index now excludes this path from worktree checks"));
                } else if !index.remove(&path) {
                    return Err(selection_changed().attach("selected worktree file is missing"));
                }
            }
            WorktreeEdit::StageDeletion => {
                let Some(entry) = current else {
                    return Err(selection_changed().attach("the selected deletion is not tracked"));
                };
                if entry.skip_worktree() || entry.assume_unchanged() {
                    return Err(selection_changed()
                        .attach("the index now excludes this path from worktree checks"));
                }
                #[cfg(not(unix))]
                std::str::from_utf8(&path).context(RepositoryError::Operation(
                    "cannot probe a non-UTF-8 worktree path",
                ))?;
                #[cfg(windows)]
                if path.contains(&b'\\') || path.contains(&b':') {
                    return Err(fail("the index path does not name one exact Windows path"));
                }
                let root = repo
                    .work_tree()
                    .ok_or_else(|| fail("stage requires a worktree"))?;
                if path::present(root, &path, &config, false)? {
                    return Err(
                        selection_changed().attach("the worktree path is no longer deleted")
                    );
                }
                index.remove(&path);
            }
        }
        index_file
            .commit_update(&mut lock, &mut index, false)
            .context(RepositoryError::Operation("writing index after file edit"))
    }

    /// Prepares replacement index without publishing it; caller owns lock.
    fn apply_unstage_to_index(
        &self,
        repo: &Repository,
        index: &mut Index,
        path: &[u8],
        config: &ConfigSet,
        protect: ProtectOptions,
        part: Option<&UnstagePatch>,
    ) -> RepositoryResult<()> {
        let current = index.get(path, 0);
        let replacement = match part {
            Some(UnstagePatch {
                selection: PartialSelection::Line(position),
                snapshot,
            }) => {
                let Some(current) = current else {
                    return Err(fail("unstaging a line requires an existing index entry"));
                };
                check_path(path, current.mode, protect)?;
                let tree = self.head.checked_tree(repo)?;
                let entry =
                    patch::unstage::reverse(repo, index, current, tree, *position, *snapshot)?;
                index.add_or_replace(entry);
                return Ok(());
            }
            Some(UnstagePatch {
                selection: PartialSelection::Hunk(hash),
                snapshot,
            }) => {
                let tree = self.head.checked_tree(repo)?;
                patch::unstage::reverse_hunk(repo, index, path, tree, *hash, *snapshot)?
            }
            // Like `git restore --staged`, restore from HEAD as it is now.
            None => head_leaf(repo, path)?,
        };
        if let Some(mut entry) = replacement {
            check_path(path, entry.mode, protect)?;
            if index
                .entries()
                .iter()
                .any(|entry| is_below(&entry.path, path) || is_below(path, &entry.path))
            {
                return Err(fail(
                    "restoring this file would collide with another index path",
                ));
            }
            let skip_worktree = match current {
                Some(entry) => entry.skip_worktree(),
                None => SparseCheckout::from_config(repo.git_dir(), config)
                    .context(RepositoryError::Operation("reading sparse checkout rules"))?
                    .is_some_and(|sparse| !sparse.includes_index_path(path)),
            };
            entry.set_skip_worktree(skip_worktree);
            if skip_worktree {
                index.version = index.version.max(3);
            }
            index.add_or_replace(entry);
        } else if !index.remove(path) {
            return Err(selection_changed().attach("there is no exact staged entry to remove"));
        }
        Ok(())
    }

    pub(in crate::repository) fn unstage_bulk(
        &self,
        session: &SessionTarget,
        generation: u64,
        scope: &PathScope,
    ) -> RepositoryResult<()> {
        let result = if generation == self.generation {
            self.bulk_unstage.unstage(session, scope)
        } else {
            Err(selection_changed().attach("status generation no longer matches"))
        };
        result.attach_with(|| scope.label().to_owned())
    }
}

fn distinct<T>(rows: impl IntoIterator<Item = (String, Option<T>)>) -> HashMap<String, T> {
    let mut distinct = HashMap::new();
    for (path, target) in rows {
        // Path listed twice is ambiguous, so neither of its targets is editable.
        distinct
            .entry(path)
            .and_modify(|entry| *entry = None)
            .or_insert(target);
    }
    distinct
        .into_iter()
        .filter_map(|(path, target)| target.map(|target| (path, target)))
        .collect()
}

fn exact_index_state(index: &Index, path: &[u8]) -> RepositoryResult<SelectedIndex> {
    let mut stages = [None, None, None, None];
    for entry in index.entries() {
        if entry.is_sparse_directory_placeholder() {
            let dir = entry.path.strip_suffix(b"/").unwrap_or(&entry.path);
            if dir == path || is_below(path, dir) {
                return Err(fail("selected path is covered by a sparse index directory"));
            }
        }
        if entry.path == path
            && stage_slot(&mut stages, entry.stage())?
                .replace(FileState::from(entry))
                .is_some()
        {
            return Err(selection_changed().attach("the selected index path is ambiguous"));
        }
    }
    let [merged, base, ours, theirs] = stages;
    if base.is_none() && ours.is_none() && theirs.is_none() {
        Ok(SelectedIndex::Merged(merged))
    } else if merged.is_none() {
        Ok(SelectedIndex::Unmerged([base, ours, theirs]))
    } else {
        Err(selection_changed().attach("the selected index path is both merged and unmerged"))
    }
}
