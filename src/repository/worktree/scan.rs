use std::{hash::Hash, path::Path, sync::Arc};

use grit_lib::{
    config::{ConfigSet, parse_git_config_maybe_bool},
    diff::{DiffEntry, DiffStatus},
    index::IndexLoadOptions,
    objects::ObjectId,
    porcelain::status::{RenameDetection, StatusOptions, UntrackedMode},
    progress::{CancelToken, NullProgress},
    refs::{check_ref_format::RefNameRef, store::RefStoreError},
    repo::Repository,
    repo_relpath::storage_bytes,
    revwalk::AheadBehindOptions,
    state::HeadState,
};
use rootcause::prelude::ResultExt;

use super::{DiscardDiffSnapshot, StageSnapshot, bulk, diff, edit::FileEditTargets};
use crate::repository::{
    DiffKey, FileDiff, RepositoryError, RepositoryResult, SessionTarget, diff::tree,
    path::short_commit, revert,
};

/// One Status file diff with snapshots that partial staging and discarding check.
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

/// Rows one Status snapshot shows.
pub(in crate::repository) struct StatusRows {
    /// Checked-out branch, `detached at` short id, or empty when HEAD is unreadable.
    pub(in crate::repository) head: String,
    pub(in crate::repository) tracking: String,
    pub(in crate::repository) unstaged: Vec<StatusItem>,
    pub(in crate::repository) staged: Vec<StatusItem>,
    pub(in crate::repository) revert: revert::RevertStatus,
}

/// What one Status snapshot allows to be edited: exact paths and bulk scopes.
pub(in crate::repository) struct StatusTargets {
    pub(crate) generation: u64,
    pub(crate) index: FileEditTargets,
    pub(crate) stage: bulk::BulkStageTargets,
}

#[cfg(test)]
pub(in crate::repository) fn status(
    target: &SessionTarget,
    generation: u64,
) -> RepositoryResult<(StatusRows, StatusTargets)> {
    scan_status(target, generation, &mut None)
}

/// Last ahead/behind counts, reused while both tips and shallow boundary are unchanged.
pub(in crate::repository) struct Divergence {
    tips: (ObjectId, ObjectId),
    shallow: std::collections::HashSet<ObjectId>,
    counts: (usize, usize),
}

pub(in crate::repository) fn scan_status(
    target: &SessionTarget,
    generation: u64,
    divergence: &mut Option<Divergence>,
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
    let index_targets = FileEditTargets::from_status(&model);
    let stage = bulk::BulkStageTargets::capture(&repo, &mut model, &config);
    let mut staged = status_rows(&model.staged, true);
    let mut unstaged = status_rows(&model.unstaged, false);
    // Grit lists conflicts on staged side; GritUI acts on them from worktree pane.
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
        generation,
        index: index_targets,
        stage,
    };
    let head = match &model.head {
        HeadState::Branch { short_name, .. } => short_name.clone(),
        HeadState::Detached { oid } => format!("detached at {}", short_commit(&oid.to_hex())),
        HeadState::Invalid => String::new(),
    };
    Ok((
        StatusRows {
            tracking: tracking_label(&repo, &config, &model.head, divergence),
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

fn tracking_label(
    repo: &Repository,
    config: &ConfigSet,
    head: &HeadState,
    cache: &mut Option<Divergence>,
) -> String {
    let HeadState::Branch {
        short_name, oid, ..
    } = head
    else {
        return String::new();
    };
    let Some(head) = *oid else {
        return "unborn".into();
    };
    let Some(reference) = repo.branches().upstream_tracking_full_ref(short_name) else {
        if config
            .get(&format!("branch.{short_name}.merge"))
            .ok()
            .flatten()
            .is_some()
        {
            return "upstream not mapped locally".into();
        }
        return "no upstream".into();
    };
    let display = reference
        .strip_prefix("refs/remotes/")
        .or_else(|| reference.strip_prefix("refs/heads/"))
        .unwrap_or(&reference);
    let label = format!("upstream {display}");
    let Ok(name) = RefNameRef::new(&reference) else {
        return format!("{label} (invalid ref)");
    };
    let upstream = match repo.references().resolve(name) {
        Ok(oid) => oid,
        Err(grit_lib::error::Error::Ref(grit_lib::error::RefError::Store(
            RefStoreError::NotFound { .. },
        ))) => return format!("{label} (missing locally)"),
        Err(_) => return format!("{label} (unavailable)"),
    };
    if head == upstream {
        return format!("{label} ↑0 ↓0");
    }
    let cacheable = stable_ancestry(repo, config);
    let walk = repo.revwalk();
    let shallow = walk.shallow_boundary_oids();
    let tips = (head, upstream);
    let (ahead, behind) = if let Some(hit) = cache
        .as_ref()
        .filter(|hit| cacheable && hit.tips == tips && hit.shallow == shallow)
    {
        hit.counts
    } else {
        let Ok(result) = walk.ahead_behind(head, upstream, &AheadBehindOptions::default()) else {
            return format!("{label} (counts unavailable)");
        };
        let counts = (result.ahead, result.behind);
        *cache = cacheable.then_some(Divergence {
            tips,
            shallow,
            counts,
        });
        counts
    };
    format!("{label} ↑{ahead} ↓{behind}")
}

// Grafts, replace refs, and promisor object availability can change parents without tip move.
fn stable_ancestry(repo: &Repository, config: &ConfigSet) -> bool {
    if grit_lib::objects::promisor::repo_treats_promisor_packs(config)
        || !matches!(
            repo.common_git_dir().join("info/grafts").try_exists(),
            Ok(false)
        )
        || repo.environment().git_replace_ref_base.is_some()
    {
        return false;
    }
    let mut replaced = false;
    let refs = repo.ref_store().for_each_ref("refs/replace/", &mut |_| {
        replaced = true;
        std::ops::ControlFlow::Break(())
    });
    refs.is_ok() && !replaced
}

fn status_untracked_mode(config: &ConfigSet) -> RepositoryResult<UntrackedMode> {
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

// TODO(grit): Remove once Grit exposes rename policy apart from untracked-mode parsing, which
// would replace GritUI's untracked default and fallback.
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
                // Conflicts come from separate status list, not diff entries.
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
    /// Repository-relative storage key, not display label or OS path.
    pub(crate) path: String,
    pub(crate) status: StatusItemType,
}
