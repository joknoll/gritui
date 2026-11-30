pub(super) mod branch_edit;
pub(super) mod commit_diff;
pub(super) mod file_edit;
pub(super) mod reword;

use std::{borrow::Cow, path::Path};

use asyncgit::{StatusItem, StatusItemType, sync::RepoPath};
use grit_lib::{
    config::environment::RepositoryOptions,
    diff::{DiffEntry, DiffStatus},
    porcelain::status::{StatusOptions, UntrackedMode, status_renames_from_config},
    progress::{CancelToken, NullProgress},
    repo::Repository,
};
use rootcause::prelude::ResultExt;

use super::{Completion, Mutation, RepositoryError, RepositoryResult};
use file_edit::{FileEditTargets, FileIndexAction};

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
    Repository::discover(Some(path), &RepositoryOptions::from_process())
}

pub(super) fn index_file_action(mutation: &Mutation) -> Option<(&str, FileIndexAction)> {
    match mutation {
        Mutation::UnstageFile { path } => Some((path, FileIndexAction::Unstage)),
        Mutation::StageFile {
            path,
            status: StatusItemType::Deleted,
        } => Some((path, FileIndexAction::StageDeletion)),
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
) -> RepositoryResult<Mutation> {
    if let Mutation::UnstageHunk { key, .. } | Mutation::UnstageLine { key, .. } = &mutation {
        let path = legacy_status_path(&key.path)?;
        let shown = commit_diff::staged(repo.gitpath(), &key.path)?;
        let legacy = asyncgit::sync::get_diff(repo, path.as_ref(), true, None)
            .context(RepositoryError::Operation("checking staged selection"))?;
        // Legacy writes interpret coordinates against their own patch. Do not apply them
        // when the engines align the same lines differently. Only body rows are actionable.
        if shown.hunks.len() != legacy.hunks.len()
            || !shown.hunks.iter().zip(&legacy.hunks).all(|(a, b)| {
                a.header_hash == b.header_hash && hunk_coordinates(a).eq(hunk_coordinates(b))
            })
        {
            return Err(
                rootcause::Report::<RepositoryError>::new(RepositoryError::Operation(
                    "cannot unstage part of this file: diff coordinates do not match",
                ))
                .attach(key.path.clone()),
            );
        }
    }
    match &mut mutation {
        Mutation::StageFile { path, .. }
        | Mutation::StageDirectory { path }
        | Mutation::UnstageDirectory { path }
        | Mutation::RevertFile { path }
        | Mutation::StageHunk {
            key: super::DiffKey { path, .. },
            ..
        }
        | Mutation::UnstageHunk {
            key: super::DiffKey { path, .. },
            ..
        }
        | Mutation::StageLine {
            key: super::DiffKey { path, .. },
            ..
        }
        | Mutation::UnstageLine {
            key: super::DiffKey { path, .. },
            ..
        }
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

fn hunk_coordinates(
    hunk: &asyncgit::sync::diff::Hunk,
) -> impl Iterator<
    Item = (
        asyncgit::sync::diff::DiffLinePosition,
        asyncgit::sync::diff::DiffLineType,
        &str,
    ),
> {
    use asyncgit::sync::diff::DiffLineType;

    hunk.lines
        .iter()
        .filter(|line| line.line_type != DiffLineType::Header)
        .map(|line| (line.position, line.line_type, line.content.as_ref()))
}

pub(super) fn branches(root: &Path) -> RepositoryResult<Vec<super::BranchEntry>> {
    use grit_lib::{
        objects::commit_subject_pretty, refs::check_ref_format::RefNameRef, state::HeadState,
    };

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
                subject: commit_subject_pretty(commit.message.trim_start_matches('\n')),
                is_local,
                is_head,
                upstream,
            });
        }
    }
    Ok(entries)
}

pub(super) fn status(
    path: &Path,
    generation: u64,
) -> RepositoryResult<(Completion, FileEditTargets)> {
    // Reopen on refresh so config edits made outside Tuigit are visible.
    let repo = discover(path).context(RepositoryError::Operation("opening status repository"))?;
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation("reading status configuration"))?;
    // Tuigit historically defaults to individual files, unlike Git's `normal` default.
    let untracked = match config
        .get("status.showUntrackedFiles")
        .context(RepositoryError::Operation("reading untracked file mode"))?
        .as_deref()
    {
        Some("no") => UntrackedMode::No,
        Some("normal") => UntrackedMode::Normal,
        _ => UntrackedMode::All,
    };
    let options = StatusOptions::default()
        .with_untracked(untracked)
        .with_renames(status_renames_from_config(&config))
        .with_ahead_behind(false)
        .with_write_index(false);
    let model = repo
        .status()
        .run(&options, &mut NullProgress, &CancelToken::never())
        .context(RepositoryError::Operation("reading Git status"))?;

    let file_targets = FileEditTargets::new(generation, &model);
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
    Ok((
        Completion::Status {
            generation,
            unstaged,
            staged,
            renames,
        },
        file_targets,
    ))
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
