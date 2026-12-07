use std::{hash::Hash, path::Path, sync::Arc};

use grit_lib::{
    config::ConfigSet,
    diff::{DiffEntry, DiffStatus},
    index::IndexLoadOptions,
    porcelain::status::{RenameDetection, StatusOptions},
    progress::{CancelToken, NullProgress},
    repo_relpath::storage_bytes,
    state::HeadState,
};
use rootcause::prelude::ResultExt;

use super::{
    DiscardDiffSnapshot, StageSnapshot, bulk, diff, edit::FileEditTargets,
    index::status_untracked_mode,
};
use crate::repository::{
    DiffKey, FileDiff, RepositoryError, RepositoryResult, SessionTarget, diff::tree,
    log::short_commit_id, revert,
};

/// One Status file diff with the snapshots that partial staging and discarding check.
pub(crate) struct StatusDiff {
    pub(crate) diff: FileDiff,
    pub(crate) stage_snapshot: Option<StageSnapshot>,
    pub(crate) discard_snapshot: Option<Arc<DiscardDiffSnapshot>>,
}

pub(in crate::repository) fn load_diff(
    target: &SessionTarget,
    key: &DiffKey,
) -> RepositoryResult<StatusDiff> {
    let result = if key.staged {
        tree::staged(target, &key.path).map(|diff| StatusDiff {
            diff,
            stage_snapshot: None,
            discard_snapshot: None,
        })
    } else {
        load_worktree(target, &key.path)
    };
    result.attach_with(|| key.path.clone())
}

fn load_worktree(target: &SessionTarget, stored_path: &str) -> RepositoryResult<StatusDiff> {
    let repo = target.open().context(RepositoryError::Operation(
        "opening worktree diff repository",
    ))?;
    let index = repo
        .index()
        .load(&IndexLoadOptions::default())
        .context(RepositoryError::Operation("reading worktree diff index"))?;
    let path = storage_bytes(stored_path);
    let (diff, snapshots) =
        diff::load_from_index_map(&repo, stored_path, index, |index, diff, patch| {
            let stage = patch.snapshot(&repo, diff)?;
            let discard = patch.capture(&repo, index, &path, diff).ok();
            Ok((stage, discard))
        })?;
    let (stage_snapshot, discard_snapshot) =
        snapshots.map_or((None, None), |(stage, discard)| (Some(stage), discard));
    Ok(StatusDiff {
        diff,
        stage_snapshot,
        discard_snapshot,
    })
}

/// The rows one Status snapshot shows.
pub(in crate::repository) struct StatusRows {
    /// The checked-out branch, `detached at` a short id, or empty when HEAD is unreadable.
    pub(in crate::repository) head: String,
    pub(in crate::repository) unstaged: Vec<StatusItem>,
    pub(in crate::repository) staged: Vec<StatusItem>,
    pub(in crate::repository) revert: revert::RevertStatus,
}

/// What one Status snapshot allows to be edited: exact paths and bulk scopes.
pub(in crate::repository) struct StatusTargets {
    pub(crate) index: FileEditTargets,
    pub(crate) stage: bulk::BulkStageTargets,
}

pub(in crate::repository) fn status(
    target: &SessionTarget,
    generation: u64,
) -> RepositoryResult<(StatusRows, StatusTargets)> {
    // Reopen on refresh so config edits made outside GritUI are visible.
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening status repository"))?;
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

    bulk::normalize_directory_markers(&mut model.untracked);
    let index_targets =
        FileEditTargets::from_status(generation, &model, repo.work_tree(), &config, untracked);
    let stage = bulk::BulkStageTargets::capture(generation, &repo, &mut model, &config, untracked);
    let mut staged = status_rows(&model.staged, true);
    let mut unstaged = status_rows(&model.unstaged, false);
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
    let targets = StatusTargets {
        index: index_targets,
        stage,
    };
    let head = match &model.head {
        HeadState::Branch { short_name, .. } => short_name.clone(),
        HeadState::Detached { oid } => format!("detached at {}", short_commit_id(&oid.to_hex())),
        HeadState::Invalid => String::new(),
    };
    Ok((
        StatusRows {
            head,
            unstaged,
            staged,
            revert: if model.state.revert_in_progress {
                revert::RevertStatus::InProgress
            } else {
                revert::RevertStatus::None
            },
        },
        targets,
    ))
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

fn status_rows(entries: &[DiffEntry], staged: bool) -> Vec<StatusItem> {
    entries
        .iter()
        .filter_map(|entry| {
            let status = if staged
                && matches!(
                    entry.status,
                    DiffStatus::Copied | DiffStatus::Renamed | DiffStatus::TypeChanged
                ) {
                StatusItemType::Modified
            } else {
                // Conflicts come from the separate status list, not diff entries.
                [
                    (DiffStatus::Deleted, StatusItemType::Deleted),
                    (DiffStatus::Modified, StatusItemType::Modified),
                    (DiffStatus::Added, StatusItemType::New),
                    (DiffStatus::Copied, StatusItemType::New),
                    (DiffStatus::Renamed, StatusItemType::Renamed),
                    (DiffStatus::TypeChanged, StatusItemType::Typechange),
                ]
                .into_iter()
                .find_map(|(known, status)| (entry.status == known).then_some(status))?
            };
            Some(StatusItem {
                path: entry.path().to_owned(),
                status,
            })
        })
        .collect()
}

#[derive(Copy, Clone, Hash, PartialEq, Eq, Debug)]
pub(crate) enum StatusItemType {
    New,
    Modified,
    Deleted,
    Renamed,
    Typechange,
    Conflicted,
}

pub(crate) struct StatusItem {
    /// Repository-relative storage key, not the display label or an OS path.
    pub(crate) path: String,
    pub(crate) status: StatusItemType,
}
