pub(super) mod branch_edit;
pub(super) mod commit;
pub(super) mod commit_diff;
pub(super) mod discard_partial;
pub(super) mod file_edit;
pub(super) mod history;
pub(super) mod revert;
pub(super) mod reword;
mod stage_partial;
mod unstage_line;
pub(super) mod worktree_diff;

use std::{borrow::Cow, path::Path};

use asyncgit::{StatusItem, StatusItemType, sync::diff::DiffLinePosition};
use grit_lib::{
    config::{ConfigSet, environment::RepositoryOptions},
    diff::{DiffEntry, DiffStatus},
    porcelain::status::{RenameDetection, StatusOptions, UntrackedMode},
    progress::{CancelToken, NullProgress},
    repo::Repository,
};
use rootcause::prelude::ResultExt;

use super::{Completion, Mutation, RepositoryError, RepositoryResult};
use file_edit::{FileEditTargets, FileIndexAction};

pub(super) struct StatusTargets {
    pub index: FileEditTargets,
}

pub(crate) fn target_override() -> Option<&'static str> {
    [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
    ]
    .into_iter()
    .find(|name| std::env::var_os(name).is_some())
}

pub(crate) fn discover(path: &Path) -> grit_lib::error::Result<Repository> {
    discover_with_options(path, &RepositoryOptions::from_process())
}

fn discover_with_options(
    path: &Path,
    options: &RepositoryOptions,
) -> grit_lib::error::Result<Repository> {
    #[cfg(unix)]
    {
        let start = if path.is_absolute() {
            Cow::Borrowed(path)
        } else {
            Cow::Owned(options.environment.discovery_cwd().join(path))
        };
        // TODO(grit): Remove after discovery and ownership checks both preserve path identity.
        require_utf8_repository_path(&start)?;
    }

    // Grit still needs the original start to apply the configured ceiling rules.
    let repo = Repository::discover(Some(path), options)?;

    #[cfg(unix)]
    for resolved in [
        Some(repo.git_dir()),
        Some(repo.common_git_dir()),
        repo.work_tree(),
    ]
    .into_iter()
    .flatten()
    {
        require_utf8_repository_path(resolved)?;
    }
    Ok(repo)
}

#[cfg(unix)]
fn require_utf8_repository_path(path: &Path) -> grit_lib::error::Result<()> {
    if path.to_str().is_none()
        || path
            .canonicalize()
            .is_ok_and(|canonical| canonical.to_str().is_none())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cannot safely open a repository through a non-UTF-8 path",
        )
        .into());
    }
    Ok(())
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

fn legacy_status_path(path: &str) -> RepositoryResult<Cow<'_, str>> {
    let decoded = match grit_lib::repo_relpath::storage_bytes(path) {
        Cow::Borrowed(bytes) => std::str::from_utf8(bytes).map(Cow::Borrowed),
        Cow::Owned(bytes) => std::str::from_utf8(&bytes).map(|text| Cow::Owned(text.to_owned())),
    };
    decoded
        .context(RepositoryError::Operation(
            "this action cannot use a non-UTF-8 path yet",
        ))
        .attach_with(|| path.to_owned())
}

pub(super) fn legacy_status_edit(mut mutation: Mutation) -> RepositoryResult<Mutation> {
    if let Mutation::StageDirectory { path } = &mut mutation
        && let Cow::Owned(decoded) = legacy_status_path(path)?
    {
        *path = decoded;
    }
    Ok(mutation)
}

#[derive(Clone, Copy)]
pub(super) enum PartialSelection {
    Hunk(u64),
    Line(DiffLinePosition),
}

pub(super) fn branches(root: &Path) -> RepositoryResult<Vec<super::BranchEntry>> {
    use grit_lib::{refs::check_ref_format::RefNameRef, state::HeadState};

    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let refs = repo.references();
    let head = refs
        .head()
        .context(RepositoryError::Operation("reading branch HEAD"))?;
    let mut entries = Vec::new();
    for (prefix, is_local) in [("refs/heads/", true), ("refs/remotes/", false)] {
        for (reference, oid) in refs
            .list(prefix)
            .context(RepositoryError::Operation("listing branch refs"))
            .attach(prefix)?
        {
            let Some(name) = reference.as_str().strip_prefix(prefix) else {
                continue;
            };
            // Like the old branch list, skip refs that do not resolve to a readable commit.
            let Ok(oid) = repo.revwalk().peel_to_commit(oid) else {
                continue;
            };
            let Ok(commit) = repo.objects().read_commit(&oid) else {
                continue;
            };
            let is_head = is_local
                && matches!(&head, HeadState::Branch { refname, .. } if refname == reference.as_str());
            let upstream = is_local
                .then(|| repo.branches().upstream_tracking_full_ref(name))
                .flatten()
                .filter(|upstream| {
                    RefNameRef::new(upstream).is_ok_and(|name| refs.resolve(name).is_ok())
                });
            entries.push(super::BranchEntry {
                name: name.to_owned(),
                reference: reference.into(),
                id: oid.to_string(),
                subject: commit_subject_pretty(&commit.message),
                is_local,
                is_head,
                upstream,
            });
        }
    }
    Ok(entries)
}

/// Fold the first paragraph for branch and Files display, preserving leading and internal spaces.
// TODO(grit): Remove once the pinned library exposes its pretty subject formatter publicly.
pub(crate) fn commit_subject_pretty(message: &str) -> String {
    let mut parts = Vec::new();
    for line in message.trim_start_matches('\n').lines() {
        if line.trim().is_empty() {
            break;
        }
        parts.push(line.trim_end());
    }
    parts.join(" ")
}

pub(super) fn status(
    path: &Path,
    generation: u64,
    revert: &mut revert::RevertWorker,
) -> RepositoryResult<(Completion, StatusTargets)> {
    // Reopen on refresh so config edits made outside Tuigit are visible.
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
        .with_write_index(false)
        // TODO(grit): Drop the vendored policy when upstream Status can retain
        // other rows and report omitted paths after a clean-filter failure.
        .with_skip_failed_clean_filters();
    let model = repo
        .status()
        .run(&options, &mut NullProgress, &CancelToken::never())
        .context(RepositoryError::Operation("reading Git status"))?;

    let index_targets =
        FileEditTargets::from_status(generation, &model, repo.work_tree(), &config, untracked);
    let mut renames = Vec::new();
    let mut staged = status_rows(&model.staged, true, &mut renames);
    let mut unstaged = status_rows(&model.unstaged, false, &mut renames);
    // Grit lists conflicts on the staged side; Tuigit acts on them from the worktree pane.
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
    };
    Ok((
        Completion::Status {
            generation,
            unstaged,
            staged,
            renames,
            skipped_clean_filters: model.skipped_clean_filter_paths.len(),
            revert: revert.status(&repo, model.state.revert_in_progress),
        },
        targets,
    ))
}

fn status_untracked_mode(config: &ConfigSet) -> RepositoryResult<UntrackedMode> {
    // Tuigit historically defaults to individual files, unlike Git's `normal` default.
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
// untracked-mode parsing. Keep Tuigit's untracked default and fallback unchanged.
fn status_renames_from_config(config: &ConfigSet) -> Option<RenameDetection> {
    // These fixed keys are valid. Keep the vendor helper's lenient lookup and precedence.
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
