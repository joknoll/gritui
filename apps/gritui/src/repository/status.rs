mod bulk_stage;
pub(super) mod discard_partial;
mod file_edit;
mod selected_path;
mod stage_partial;
mod unstage_line;
mod worktree_diff;

use std::{
    borrow::Cow,
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

use grit_lib::{
    config::ConfigSet,
    diff::{DiffEntry, DiffStatus},
    index::{Index, IndexFile, IndexLoadOptions, SparseIndexLoad},
    porcelain::status::{RenameDetection, StatusOptions, UntrackedMode},
    progress::{CancelToken, NullProgress},
};
use rootcause::{Report, prelude::ResultExt};

use super::{
    Completion, DiffKey, DiffLinePosition, DiscardDiffSnapshot, FileDiff, Mutation,
    RepositoryError, RepositoryResult, StatusItem, StatusItemType, commit_diff,
    discovery::discover, revert,
};
use file_edit::{FileEditTargets, FileIndexAction};

/// The displayed diff and both repository-form byte sides used to build it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageSnapshot {
    display: u64,
    index_oid: grit_lib::objects::ObjectId,
    index_mode: grit_lib::objects::FileMode,
    worktree_oid: grit_lib::objects::ObjectId,
    worktree_mode: grit_lib::objects::FileMode,
}

pub(crate) fn status_diff_snapshot(diff: &FileDiff) -> u64 {
    let mut hasher = DefaultHasher::new();
    diff.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn status_path_label(path: &str) -> Cow<'_, str> {
    if let Cow::Owned(bytes) = grit_lib::repo_relpath::storage_bytes(path) {
        return Cow::Owned(
            String::from_utf8(bytes)
                .unwrap_or_else(|_| grit_lib::repo_relpath::display(path, true)),
        );
    }
    Cow::Borrowed(path)
}

pub(crate) fn status_worktree_path(root: &Path, path: &str) -> (PathBuf, String) {
    let absolute = grit_lib::repo_relpath::worktree_abs(root, path);
    (absolute, status_path_label(path).into_owned())
}

pub(super) struct StatusDiff {
    pub(super) diff: FileDiff,
    pub(super) stage_snapshot: Option<StageSnapshot>,
    pub(super) discard_snapshot: Option<Arc<DiscardDiffSnapshot>>,
}

pub(super) fn load_diff(repo: &Path, key: &DiffKey) -> RepositoryResult<StatusDiff> {
    let result = if key.staged {
        commit_diff::staged(repo, &key.path).map(|diff| StatusDiff {
            diff,
            stage_snapshot: None,
            discard_snapshot: None,
        })
    } else {
        worktree_diff::load(repo, &key.path)
    };
    result.attach_with(|| key.path.clone())
}

pub(super) struct StatusTargets {
    pub index: FileEditTargets,
    pub stage: bulk_stage::BulkStageTargets,
}

// Index edits load after locking and must preserve sparse directory entries.
fn load_edit_index(index: IndexFile<'_>) -> RepositoryResult<Index> {
    index
        .load(&IndexLoadOptions::default().with_sparse(SparseIndexLoad::Preserve))
        .context(RepositoryError::Operation("loading locked index"))
}

fn operation(message: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(message))
}

fn selection_changed() -> Report<RepositoryError> {
    Report::new(RepositoryError::StatusSelectionChanged)
}

fn stale(reason: &'static str) -> Report<RepositoryError> {
    selection_changed().attach(reason)
}

pub(super) fn index_file_action(mutation: &Mutation) -> Option<(&str, FileIndexAction<'_>)> {
    match mutation {
        Mutation::StageHunk {
            key,
            hash,
            snapshot,
        } if !key.staged => Some((
            &key.path,
            FileIndexAction::StagePartial {
                selection: PartialSelection::Hunk(*hash),
                snapshot: *snapshot,
            },
        )),
        Mutation::StageLine {
            key,
            line,
            snapshot,
        } if !key.staged => Some((
            &key.path,
            FileIndexAction::StagePartial {
                selection: PartialSelection::Line(*line),
                snapshot: *snapshot,
            },
        )),
        Mutation::UnstageFile { path } => Some((path, FileIndexAction::Unstage)),
        Mutation::UnstageHunk {
            key,
            hash,
            snapshot,
        } if key.staged => Some((
            &key.path,
            FileIndexAction::UnstageHunk {
                hash: *hash,
                snapshot: *snapshot,
            },
        )),
        Mutation::UnstageLine {
            key,
            line,
            snapshot,
        } if key.staged => Some((
            &key.path,
            FileIndexAction::UnstageLine {
                position: *line,
                snapshot: *snapshot,
            },
        )),
        Mutation::StageFile {
            path,
            status: StatusItemType::Deleted,
        } => Some((path, FileIndexAction::StageDeletion)),
        Mutation::StageFile { path, .. } => Some((path, FileIndexAction::StageContents)),
        Mutation::RevertFile {
            path,
            opening_generation,
        } => Some((
            path,
            FileIndexAction::Discard {
                opening_generation: *opening_generation,
            },
        )),
        Mutation::RevertHunk {
            key,
            hash,
            approval,
        } if !key.staged => Some((
            &key.path,
            FileIndexAction::DiscardPartial {
                selection: PartialSelection::Hunk(*hash),
                approval,
            },
        )),
        Mutation::RevertLine {
            key,
            line,
            approval,
        } if !key.staged => Some((
            &key.path,
            FileIndexAction::DiscardPartial {
                selection: PartialSelection::Line(*line),
                approval,
            },
        )),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) enum PartialSelection {
    Hunk(u64),
    Line(DiffLinePosition),
}

pub(super) fn status(
    path: &Path,
    generation: u64,
    revert: &mut revert::RevertWorker,
) -> RepositoryResult<(Completion, StatusTargets)> {
    // Reopen on refresh so config edits made outside GritUI are visible.
    let repo = discover(path).context(RepositoryError::Operation("opening status repository"))?;
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation("reading status configuration"))?;
    let untracked = status_untracked_mode(&config)?;
    let options = StatusOptions::default()
        .with_untracked(untracked)
        .with_renames(status_renames_from_config(&config))
        .with_ahead_behind(false)
        .with_write_index(false);
    let mut model = repo
        .status()
        .run(&options, &mut NullProgress, &CancelToken::never())
        .context(RepositoryError::Operation("reading Git status"))?;

    bulk_stage::normalize_directory_markers(&mut model.untracked);
    let index_targets =
        FileEditTargets::from_status(generation, &model, repo.work_tree(), &config, untracked);
    let stage =
        bulk_stage::BulkStageTargets::capture(generation, &repo, &mut model, &config, untracked);
    let mut renames = Vec::new();
    let mut staged = status_rows(&model.staged, true, &mut renames);
    let mut unstaged = status_rows(&model.unstaged, false, &mut renames);
    // Grit lists conflicts on the staged side; GritUI acts on them from the worktree pane.
    unstaged.extend(model.conflicts.into_iter().map(|path| StatusItem {
        path,
        status: StatusItemType::Conflicted,
    }));
    unstaged.extend(model.untracked.into_iter().map(|path| StatusItem {
        path: grit_lib::repo_relpath::stored_directory_marker_parent(&path),
        status: StatusItemType::New,
    }));
    for rows in [&mut staged, &mut unstaged] {
        rows.sort_by(|a, b| Path::new(&a.path).cmp(Path::new(&b.path)));
    }
    renames.sort_unstable();
    renames.dedup();
    let targets = StatusTargets {
        index: index_targets,
        stage,
    };
    Ok((
        Completion::Status {
            generation,
            unstaged,
            staged,
            renames,
            revert: revert.status(&repo, model.state.revert_in_progress),
        },
        targets,
    ))
}

fn status_untracked_mode(config: &ConfigSet) -> RepositoryResult<UntrackedMode> {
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

// TODO(grit): Remove once the pinned library exposes rename policy independently of
// untracked-mode parsing. Keep GritUI's untracked default and fallback unchanged.
fn status_renames_from_config(config: &ConfigSet) -> Option<RenameDetection> {
    // These fixed keys are valid. Keep Grit's lenient lookup and precedence.
    let value = config
        .get("status.renames")
        .ok()
        .flatten()
        .or_else(|| config.get("diff.renames").ok().flatten());
    let Some(value) = value.as_deref().map(str::trim) else {
        return Some(RenameDetection::default());
    };
    if value.eq_ignore_ascii_case("false")
        || value.eq_ignore_ascii_case("no")
        || value.eq_ignore_ascii_case("off")
        || value == "0"
    {
        return None;
    }
    let copies = value.eq_ignore_ascii_case("copy") || value.eq_ignore_ascii_case("copies");
    Some(RenameDetection::default().with_copies(copies))
}

fn status_rows(
    entries: &[DiffEntry],
    staged: bool,
    renames: &mut Vec<(String, String)>,
) -> Vec<StatusItem> {
    entries
        .iter()
        .filter_map(|entry| {
            if entry.status == DiffStatus::Renamed
                && let (Some(old), Some(new)) = (&entry.old_path, &entry.new_path)
            {
                renames.push((old.clone(), new.clone()));
            }
            let status = match entry.status {
                DiffStatus::Deleted => StatusItemType::Deleted,
                DiffStatus::Modified => StatusItemType::Modified,
                DiffStatus::Copied | DiffStatus::Renamed | DiffStatus::TypeChanged if staged => {
                    StatusItemType::Modified
                }
                DiffStatus::Added | DiffStatus::Copied => StatusItemType::New,
                DiffStatus::Renamed => StatusItemType::Renamed,
                DiffStatus::TypeChanged => StatusItemType::Typechange,
                _ => return None,
            };
            Some(StatusItem {
                path: entry.path().to_owned(),
                status,
            })
        })
        .collect()
}
