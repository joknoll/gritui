use std::path::Path;

use asyncgit::{StatusItem, StatusItemType};
use grit_lib::{
    config::environment::RepositoryOptions,
    diff::{DiffEntry, DiffStatus},
    porcelain::status::{StatusOptions, UntrackedMode, status_renames_from_config},
    progress::{CancelToken, NullProgress},
    repo::Repository,
};
use rootcause::prelude::ResultExt;

use super::{Completion, RepositoryError, RepositoryResult};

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

pub(super) fn status(path: &Path, generation: u64) -> RepositoryResult<Completion> {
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
    let options = StatusOptions {
        untracked,
        renames: status_renames_from_config(&config),
        ahead_behind: false,
        write_index: false,
        ..StatusOptions::default()
    };
    let model = repo
        .status()
        .run(&options, &mut NullProgress, &CancelToken::never())
        .context(RepositoryError::Operation("reading Git status"))?;

    let mut renames = Vec::new();
    let mut staged = status_rows(&model.staged, true, &mut renames);
    let mut unstaged = status_rows(&model.unstaged, false, &mut renames);
    // Grit lists conflicts on the staged side; Tuigit acts on them from the worktree pane.
    unstaged.extend(model.conflicts.into_iter().map(|path| StatusItem {
        path,
        status: StatusItemType::Conflicted,
    }));
    unstaged.extend(model.untracked.into_iter().map(|path| StatusItem {
        path: path.trim_end_matches('/').to_owned(),
        status: StatusItemType::New,
    }));
    for rows in [&mut staged, &mut unstaged] {
        rows.sort_by(|a, b| Path::new(&a.path).cmp(Path::new(&b.path)));
    }
    renames.sort_unstable();
    renames.dedup();
    Ok(Completion::Status {
        generation,
        unstaged,
        staged,
        renames,
    })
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
                DiffStatus::Unmerged => return None,
            };
            Some(StatusItem {
                path: entry.path().to_owned(),
                status,
            })
        })
        .collect()
}
