use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use grit_lib::{
    config::ConfigSet,
    diff::DiffStatus,
    error::Error as GritError,
    index::{
        Index, IndexEntry, IndexLoadOptions, SparseIndexLoad, sparse_checkout::SparseCheckout,
    },
    objects::{FileMode, ObjectId, TreeEntry},
    path_validate::{PathValidationKind, ProtectOptions, validate_path},
    porcelain::{
        restore::{DiscardSnapshot, discard_exact_worktree_file},
        staging::stage_exact_worktree_file,
        status::{StatusModel, UntrackedMode},
    },
    repo_relpath::{
        storage_bytes, stored_directory_marker_parent, stored_path_is_directory_marker,
    },
    state::HeadState,
};
use rootcause::{Report, prelude::ResultExt};

mod bulk_unstage;

use super::{
    PartialSelection, RepositoryError, RepositoryResult,
    discard_partial::{self, DiscardApproval},
    discover,
};
use crate::repository::{DiffLinePosition, StageSnapshot};
use bulk_unstage::BulkUnstageTargets;

#[derive(Clone, Copy)]
pub(in crate::repository) enum FileIndexAction<'a> {
    Unstage,
    UnstageHunk {
        hash: u64,
        snapshot: u64,
    },
    UnstageLine {
        position: DiffLinePosition,
        snapshot: u64,
    },
    StageDeletion,
    StageContents,
    StagePartial {
        selection: PartialSelection,
        snapshot: Option<StageSnapshot>,
    },
    Discard {
        opening_generation: u64,
    },
    DiscardPartial {
        selection: PartialSelection,
        approval: &'a DiscardApproval,
    },
}

impl FileIndexAction<'_> {
    fn opening_generation(self) -> Option<u64> {
        match self {
            Self::Discard { opening_generation } => Some(opening_generation),
            Self::DiscardPartial { approval, .. } => Some(approval.generation),
            _ => None,
        }
    }

    fn unstages(self) -> bool {
        matches!(
            self,
            Self::Unstage | Self::UnstageHunk { .. } | Self::UnstageLine { .. }
        )
    }
}

pub(in crate::repository) struct FileEditTargets {
    generation: u64,
    untracked_mode: UntrackedMode,
    head: HeadState,
    head_tree: Option<ObjectId>,
    staged: HashMap<String, Option<FileState>>,
    bulk_unstage: BulkUnstageTargets,
    worktree: HashMap<String, WorktreeTarget>,
}

struct WorktreeTarget {
    index: SelectedIndex,
    change: WorktreeChange,
    discard: Option<DiscardSnapshot>,
}

#[derive(PartialEq, Eq)]
enum SelectedIndex {
    Merged(Option<FileState>),
    Unmerged([Option<FileState>; 3]),
}

#[derive(Clone, Copy)]
enum WorktreeChange {
    Contents(Option<FileMode>),
    Deleted,
}

#[derive(PartialEq, Eq)]
struct FileState {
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
            let snapshot = DiscardSnapshot::capture(worktree?, path, config).ok()?;
            (snapshot.is_present() == present).then_some(snapshot)
        };
        let unstaged = model.unstaged.iter().filter_map(|row| {
            let change = match row.status {
                DiffStatus::Deleted => WorktreeChange::Deleted,
                DiffStatus::Modified
                | DiffStatus::TypeChanged
                | DiffStatus::Added
                | DiffStatus::Renamed
                | DiffStatus::Copied => WorktreeChange::Contents(
                    (row.new_mode != FileMode::ABSENT).then_some(row.new_mode),
                ),
                _ => return None,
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
                    change: WorktreeChange::Contents(mode),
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
            // At this point the status row does not describe a mode for the conflict resolution.
            // A directory is not staged recursively, even for a file/directory conflict.
            (
                path.clone(),
                Some(WorktreeTarget {
                    index: SelectedIndex::Unmerged(conflict_entries),
                    change: WorktreeChange::Contents(None),
                    discard: None,
                }),
            )
        });
        Self {
            generation,
            untracked_mode,
            head: model.head.clone(),
            head_tree: model.head_tree,
            staged,
            bulk_unstage: BulkUnstageTargets::from_status(model, &conflicts),
            worktree: distinct(unstaged.chain(untracked).chain(unmerged)),
        }
    }

    pub(in crate::repository) fn apply(
        &self,
        root: &Path,
        generation: u64,
        path: &str,
        action: FileIndexAction<'_>,
    ) -> RepositoryResult<()> {
        self.apply_exact(root, generation, path, action)
            .attach_with(|| path.to_owned())
    }

    fn apply_exact(
        &self,
        root: &Path,
        generation: u64,
        stored_path: &str,
        action: FileIndexAction<'_>,
    ) -> RepositoryResult<()> {
        if generation != self.generation
            || action
                .opening_generation()
                .is_some_and(|opening| opening != generation)
        {
            return Err(selection_changed("status generation no longer matches"));
        }
        let worktree_target = self.worktree.get(stored_path);
        let discard = worktree_target.and_then(|target| target.discard.as_ref());
        let unavailable = || selection_changed("not a distinct status path for this action");
        if !match action {
            FileIndexAction::Unstage
            | FileIndexAction::UnstageHunk { .. }
            | FileIndexAction::UnstageLine { .. } => self.staged.contains_key(stored_path),
            FileIndexAction::StageDeletion => matches!(
                worktree_target,
                Some(WorktreeTarget {
                    change: WorktreeChange::Deleted,
                    ..
                })
            ),
            FileIndexAction::StageContents => matches!(
                worktree_target,
                Some(WorktreeTarget {
                    change: WorktreeChange::Contents(_),
                    ..
                })
            ),
            FileIndexAction::StagePartial { .. } => worktree_target.is_some(),
            FileIndexAction::Discard { .. } => discard.is_some(),
            FileIndexAction::DiscardPartial { .. } => {
                discard.is_some_and(DiscardSnapshot::is_present)
            }
        } {
            return Err(unavailable());
        }
        let staged_target = self.staged.get(stored_path);
        let path = storage_bytes(stored_path);
        let repo = discover(root).context(RepositoryError::Operation("opening file repository"))?;
        let index_file = repo.index();
        let mut lock = index_file
            .begin_update()
            .context(RepositoryError::Operation("locking index for file edit"))?;
        // Read the current index only after locking, so unrelated newer edits survive.
        // TODO(grit): Use the public load once it can keep shared-index mtimes unchanged
        // on a refused edit.
        let mut index = index_file
            .load(
                &IndexLoadOptions::default()
                    .with_sparse(SparseIndexLoad::Preserve)
                    .without_shared_index_freshening(),
            )
            .context(RepositoryError::Operation("loading locked index"))?;
        let current = exact_index_state(&index, &path)?;
        let matches_selection = if action.unstages() {
            matches!(&current, SelectedIndex::Merged(entry) if Some(entry) == staged_target)
        } else {
            worktree_target.is_some_and(|target| current == target.index)
        };
        if !matches_selection {
            return Err(selection_changed("the selected index entry changed"));
        }
        let current = index.get(&path, 0);
        let config = repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation(
                "reading file edit configuration",
            ))?;
        let protect = ProtectOptions::from_config(&config);
        check_path(&path, FileMode::REGULAR, protect)?;

        match action {
            FileIndexAction::Discard { .. } => {
                let snapshot = discard.ok_or_else(unavailable)?;
                if current.is_none()
                    && super::status_untracked_mode(&config)? != self.untracked_mode
                {
                    return Err(selection_changed("the untracked file display mode changed"));
                }
                // TODO(grit): Drop the vendored restore when upstream supports an exact
                // byte path and selected-leaf checks without rewriting the index.
                return discard_exact_worktree_file(&repo, &index, &lock, &path, snapshot)
                    .context(RepositoryError::Operation("discarding exact file changes"));
            }
            FileIndexAction::DiscardPartial {
                selection,
                approval,
            } => {
                return discard_partial::reverse(
                    &repo,
                    index,
                    &lock,
                    stored_path,
                    selection,
                    &approval.snapshot,
                    discard.ok_or_else(unavailable)?,
                );
            }
            FileIndexAction::UnstageLine { position, snapshot } => {
                let tree = self.checked_head_tree(&repo)?;
                let Some(current) = current else {
                    return Err(operation(
                        "unstaging a line requires an existing index entry",
                    ));
                };
                check_path(&path, current.mode, protect)?;
                let entry =
                    super::unstage_line::reverse(&repo, &index, current, tree, position, snapshot)?;
                index.add_or_replace(entry);
            }
            FileIndexAction::Unstage | FileIndexAction::UnstageHunk { .. } => {
                let tree = self.checked_head_tree(&repo)?;
                let replacement = if let FileIndexAction::UnstageHunk { hash, snapshot } = action {
                    super::unstage_line::reverse_hunk(&repo, &index, &path, tree, hash, snapshot)?
                } else if let Some(tree) = tree {
                    repo.odb()
                        .tree_entry_at_path(tree, &path)
                        .context(RepositoryError::Operation("looking up exact HEAD path"))?
                        .filter(|entry| entry.mode != FileMode::TREE)
                        .map(|leaf| from_head(path.to_vec(), &leaf))
                        .transpose()?
                } else {
                    None
                };
                if let Some(mut entry) = replacement {
                    check_path(&path, entry.mode, protect)?;
                    if index
                        .entries()
                        .iter()
                        .any(|entry| is_below(&entry.path, &path) || is_below(&path, &entry.path))
                    {
                        return Err(operation(
                            "restoring this file would collide with another index path",
                        ));
                    }
                    let skip_worktree = match current {
                        Some(entry) => entry.skip_worktree(),
                        None => SparseCheckout::from_config(repo.git_dir(), &config)
                            .context(RepositoryError::Operation("reading sparse checkout rules"))?
                            .is_some_and(|sparse| !sparse.includes_index_path(&path)),
                    };
                    entry.set_skip_worktree(skip_worktree);
                    if skip_worktree {
                        index.version = index.version.max(3);
                    }
                    index.add_or_replace(entry);
                } else if !index.remove(&path) {
                    return Err(selection_changed(
                        "there is no exact staged entry to remove",
                    ));
                }
            }
            FileIndexAction::StagePartial {
                selection,
                snapshot,
            } => {
                let (Some(entry), Some(snapshot)) = (current, snapshot) else {
                    return Err(operation(
                        "partial staging requires a tracked regular-file diff",
                    ));
                };
                let replacement = super::stage_partial::forward(
                    &repo,
                    &index,
                    entry,
                    stored_path,
                    selection,
                    snapshot,
                )?;
                index.add_or_replace(replacement);
            }
            FileIndexAction::StageContents => {
                let Some(WorktreeTarget {
                    change: WorktreeChange::Contents(mode),
                    ..
                }) = worktree_target
                else {
                    return Err(unavailable());
                };
                // TODO(grit): Drop the vendored primitive when upstream stages a single
                // raw path with compatible built-in conversion under the caller's lock.
                if matches!(
                    worktree_target.map(|target| &target.index),
                    Some(SelectedIndex::Unmerged(_))
                ) {
                    grit_lib::porcelain::staging::stage_exact_conflict_resolution(
                        &repo, &mut index, &path,
                    )
                    .context(RepositoryError::Operation(
                        "staging exact conflict resolution",
                    ))?;
                } else {
                    stage_exact_worktree_file(&repo, &mut index, &path, *mode)
                        .context(RepositoryError::Operation("staging exact file contents"))?;
                }
            }
            FileIndexAction::StageDeletion => {
                let Some(entry) = current else {
                    return Err(selection_changed("the selected deletion is not tracked"));
                };
                if entry.skip_worktree() || entry.assume_unchanged() {
                    return Err(selection_changed(
                        "the index now excludes this path from worktree checks",
                    ));
                }
                #[cfg(not(unix))]
                std::str::from_utf8(&path).context(RepositoryError::Operation(
                    "cannot probe a non-UTF-8 worktree path",
                ))?;
                #[cfg(windows)]
                if path.contains(&b'\\') || path.contains(&b':') {
                    return Err(operation(
                        "the index path does not name one exact Windows path",
                    ));
                }
                let changes = repo
                    .diff()
                    .index_to_worktree_path(&mut index, &path)
                    .context(RepositoryError::Operation(
                        "rechecking the selected deletion",
                    ))?;
                if !matches!(changes.as_slice(), [change] if change.status == DiffStatus::Deleted && storage_bytes(change.path()) == path)
                {
                    return Err(selection_changed("the worktree path is no longer deleted"));
                }
                index.remove(&path);
            }
        }
        if action.unstages() {
            // Selected unstage uses Grit's normal post-index-change hook.
            let result = index_file.commit_update(&mut lock, &mut index, false);
            let context = if matches!(&result, Err(GritError::Hook(_))) {
                // Grit runs this hook only after replacing the index.
                if matches!(action, FileIndexAction::Unstage) {
                    "file unstaged, but post-index-change hook failed"
                } else {
                    "selection unstaged, but post-index-change hook failed"
                }
            } else {
                "writing index after unstage"
            };
            return result.context(RepositoryError::Operation(context));
        }
        index_file
            .commit_update_without_hook(&mut lock, &mut index)
            .context(RepositoryError::Operation("writing index after file edit"))
    }

    fn checked_head_tree(
        &self,
        repo: &grit_lib::repo::Repository,
    ) -> RepositoryResult<Option<&ObjectId>> {
        let head = repo
            .references()
            .head()
            .context(RepositoryError::Operation("reading HEAD under index lock"))?;
        if matches!(head, HeadState::Invalid) || head != self.head {
            return Err(selection_changed("HEAD changed or is invalid"));
        }
        // Use the tree captured with the status snapshot, not another ref resolution.
        if self.head_tree.is_none() && !head.is_unborn() {
            return Err(selection_changed("status did not record a HEAD tree"));
        }
        Ok(self.head_tree.as_ref())
    }
}

fn distinct<T>(rows: impl IntoIterator<Item = (String, Option<T>)>) -> HashMap<String, T> {
    let mut distinct = HashMap::new();
    for (path, target) in rows {
        // A duplicate label can never pick one of the competing targets.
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
                return Err(operation(
                    "selected path is covered by a sparse index directory",
                ));
            }
        }
        if entry.path == path
            && stages[usize::from(entry.stage())]
                .replace(FileState::from(entry))
                .is_some()
        {
            return Err(selection_changed("the selected index path is ambiguous"));
        }
    }
    let [merged, base, ours, theirs] = stages;
    if base.is_none() && ours.is_none() && theirs.is_none() {
        Ok(SelectedIndex::Merged(merged))
    } else if merged.is_none() {
        Ok(SelectedIndex::Unmerged([base, ours, theirs]))
    } else {
        Err(selection_changed(
            "the selected index path is both merged and unmerged",
        ))
    }
}

fn is_below(path: &[u8], dir: &[u8]) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|tail| tail.starts_with(b"/"))
}

fn check_path(path: &[u8], mode: FileMode, protect: ProtectOptions) -> RepositoryResult<()> {
    validate_path(path, mode, protect, PathValidationKind::Worktree)
        .context(RepositoryError::Operation("validating exact index path"))
}

fn from_head(path: Vec<u8>, entry: &TreeEntry) -> RepositoryResult<IndexEntry> {
    if !matches!(
        entry.mode,
        FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK | FileMode::GITLINK
    ) {
        return Err(operation("cannot restore an unsupported HEAD file mode"));
    }
    // The worktree may hold different content: don't attach its cached stat data.
    Ok(IndexEntry::new(path, entry.oid, entry.mode))
}

fn operation(message: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(message))
}

fn selection_changed(reason: &'static str) -> Report<RepositoryError> {
    Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged).attach(reason)
}
