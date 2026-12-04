use crate::repository::error::fail;
use std::{fs, path::Path};

use grit_lib::{
    config::ConfigSet,
    index::{Index, worktree_path_from_index_rel},
    objects::FileMode,
    path_validate::{PathValidationKind, ProtectOptions, validate_path},
    porcelain::add::StageOptions,
    progress::{CancelToken, NullProgress},
    repo::Repository,
    repo_relpath::storage_string,
};
use rootcause::{Report, prelude::ResultExt};

use super::diff::worktree_metadata;
use crate::repository::{RepositoryError, RepositoryResult};

// TODO(grit): Remove once stock literal staging matches tracked non-UTF-8 paths encoded
// with storage_string. Also recheck nested untracked literal paths in the ignored test
// staging_a_collapsed_untracked_directory_stages_its_files.
pub(super) fn literal(path: &[u8]) -> String {
    format!(":(top,literal){}", storage_string(path))
}

pub(super) fn is_below(path: &[u8], dir: &[u8]) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|tail| tail.starts_with(b"/"))
}

/// Refuse directories: a status leaf must never turn into a recursive edit.
pub(super) fn present(root: &Path, path: &[u8], config: &ConfigSet) -> RepositoryResult<bool> {
    let validate = || RepositoryError::Operation("checking selected worktree leaf");
    #[cfg(not(unix))]
    std::str::from_utf8(path).context(validate())?;
    validate_path(
        path,
        FileMode::REGULAR,
        ProtectOptions::from_config(config),
        PathValidationKind::Worktree,
    )
    .context(validate())?;
    match worktree_metadata(root, path).context(validate())? {
        None => Ok(false),
        Some(meta) if meta.is_file() || meta.is_symlink() => Ok(true),
        Some(_) => Err(Report::<RepositoryError>::new(validate())
            .attach("selected path is not a file or symlink")),
    }
}

/// Let Grit stage and apply its filters, then take only the explicitly selected entries.
pub(super) fn stage(repo: &Repository, index: &mut Index, paths: &[&[u8]]) -> RepositoryResult<()> {
    const OPERATION: &str = "staging selected worktree paths";
    if paths.is_empty() {
        return Ok(());
    }
    let mut candidate = index.clone();
    let mut options = StageOptions::default();
    options.pathspecs = paths.iter().map(|path| literal(path)).collect();
    repo.index()
        .stage_on(
            &mut candidate,
            &options,
            &mut NullProgress,
            &CancelToken::never(),
        )
        .context(RepositoryError::Operation(OPERATION))?;
    let replacements = paths
        .iter()
        .map(|path| {
            candidate.get(path, 0).cloned().ok_or_else(|| {
                fail(OPERATION).attach(format!(
                    "Grit did not stage {}",
                    String::from_utf8_lossy(path)
                ))
            })
        })
        .collect::<RepositoryResult<Vec<_>>>()?;
    for entry in replacements {
        index.stage_file(entry);
    }
    Ok(())
}

pub(super) fn remove_untracked(root: &Path, path: &[u8]) -> RepositoryResult<()> {
    fs::remove_file(worktree_path_from_index_rel(root, path)).context(RepositoryError::Operation(
        "removing selected untracked file",
    ))
}
