pub(super) mod branch_edit;
pub(super) mod commit;
pub(super) mod commit_diff;
pub(super) mod file_edit;
pub(super) mod history;
pub(super) mod revert;
pub(super) mod reword;
mod stage_partial;
mod unstage_line;
pub(super) mod worktree_diff;

use std::{borrow::Cow, collections::HashSet, path::Path};

use asyncgit::{
    StatusItem, StatusItemType,
    sync::{
        RepoPath,
        diff::{DiffLinePosition, DiffLineType},
    },
};
use grit_lib::{
    config::{ConfigSet, environment::RepositoryOptions},
    diff::{DiffEntry, DiffStatus},
    porcelain::status::{RenameDetection, StatusOptions, UntrackedMode},
    progress::{CancelToken, NullProgress},
    repo::Repository,
};
use rootcause::{Report, prelude::ResultExt};

use super::{
    Completion, DiffKey, Mutation, RepositoryError, RepositoryResult, status_diff_snapshot,
};
use file_edit::{FileEditTargets, FileIndexAction};

pub(super) struct StatusTargets {
    pub index: FileEditTargets,
    generation: u64,
    staged: HashSet<String>,
    worktree: HashSet<String>,
}

impl StatusTargets {
    fn allows_partial(&self, generation: u64, key: &DiffKey) -> bool {
        let paths = if key.staged {
            &self.staged
        } else {
            &self.worktree
        };
        self.generation == generation && paths.contains(&key.path)
    }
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

pub(super) fn index_file_action(mutation: &Mutation) -> Option<(&str, FileIndexAction)> {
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

pub(super) fn legacy_status_edit(
    repo: &RepoPath,
    mut mutation: Mutation,
    status: Option<(u64, &StatusTargets)>,
) -> RepositoryResult<Mutation> {
    let selection = match &mutation {
        Mutation::RevertHunk {
            key,
            hash,
            snapshot,
        } => Some((key, *snapshot, PartialSelection::Hunk(*hash))),
        Mutation::RevertLine {
            key,
            line,
            snapshot,
        } => Some((key, *snapshot, PartialSelection::Line(*line))),
        _ => None,
    };
    if let Some((key, snapshot, selection)) = selection {
        if !status.is_some_and(|(generation, targets)| targets.allows_partial(generation, key)) {
            return Err(
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(key.path.clone()),
            );
        }
        verify_partial_status_edit(repo, key, snapshot, selection)
            .attach_with(|| key.path.clone())?;
    }
    match &mut mutation {
        Mutation::StageDirectory { path }
        | Mutation::UnstageDirectory { path }
        | Mutation::RevertHunk {
            key: super::DiffKey { path, .. },
            ..
        }
        | Mutation::RevertLine {
            key: super::DiffKey { path, .. },
            ..
        } => {
            if let Cow::Owned(decoded) = legacy_status_path(path)? {
                *path = decoded;
            }
        }
        _ => {}
    }
    Ok(mutation)
}

#[derive(Clone, Copy)]
pub(super) enum PartialSelection {
    Hunk(u64),
    Line(DiffLinePosition),
}

fn verify_partial_status_edit(
    repo: &RepoPath,
    key: &DiffKey,
    snapshot: u64,
    selection: PartialSelection,
) -> RepositoryResult<()> {
    let path = legacy_status_path(&key.path)?;
    let current = super::load_diff(repo, key)?.diff;
    if status_diff_snapshot(&current) != snapshot {
        return Err(Report::new(RepositoryError::StatusSelectionChanged));
    }
    let matches = match selection {
        PartialSelection::Hunk(hash) => current
            .hunks
            .iter()
            .filter(|hunk| hunk.header_hash == hash)
            .count(),
        PartialSelection::Line(position) => current
            .hunks
            .iter()
            .flat_map(hunk_coordinates)
            .filter(|(pos, kind, _)| {
                *pos == position && matches!(kind, DiffLineType::Add | DiffLineType::Delete)
            })
            .count(),
    };
    if matches != 1 {
        return Err(Report::new(RepositoryError::StatusSelectionChanged));
    }

    // The remaining writers build libgit2 patches. Reject a partial write when their
    // patch and the one shown to the user disagree, including non-header body rows.
    let legacy = asyncgit::sync::diff::get_exact_file_diff(repo, &path, key.staged)
        .context(RepositoryError::Operation("checking exact file selection"))?;
    if current.untracked != legacy.untracked
        || current.hunks.len() != legacy.hunks.len()
        || !current.hunks.iter().zip(&legacy.hunks).all(|(a, b)| {
            a.header_hash == b.header_hash && hunk_coordinates(a).eq(hunk_coordinates(b))
        })
    {
        return Err(Report::new(RepositoryError::Operation(
            "cannot change part of this file: diff coordinates do not match",
        )));
    }
    Ok(())
}

fn hunk_coordinates(
    hunk: &asyncgit::sync::diff::Hunk,
) -> impl Iterator<Item = (DiffLinePosition, DiffLineType, &str)> {
    hunk.lines
        .iter()
        .filter(|line| line.line_type != DiffLineType::Header)
        .map(|line| (line.position, line.line_type, line.content.as_ref()))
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
    let collapsed: HashSet<_> = model
        .untracked
        .iter()
        .filter(|path| grit_lib::repo_relpath::stored_path_is_directory_marker(path))
        .map(|path| grit_lib::repo_relpath::stored_directory_marker_parent(path))
        .collect();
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
        generation,
        staged: staged.iter().map(|row| row.path.clone()).collect(),
        worktree: unstaged
            .iter()
            .filter(|row| {
                row.status != StatusItemType::Conflicted && !collapsed.contains(&row.path)
            })
            .map(|row| row.path.clone())
            .collect(),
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
