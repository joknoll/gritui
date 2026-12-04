use crate::repository::error::fail;
use std::{
    fs::{self, Metadata},
    io::ErrorKind,
    path::Path,
};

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

use crate::repository::{RepositoryError, RepositoryResult};

/// A pathspec that matches exactly `path` from the repository root. Grit's options take
/// root-relative pathspecs, so a path with no glob characters and no leading `:` already
/// means itself; only the others need `:(top,literal)`.
// TODO(grit): Always use `:(top,literal)` once stock Grit matches magic pathspecs to
// untracked files below a directory, as `git add` does (staging_nested_untracked_paths
// covers it), and literal staging matches tracked non-UTF-8 paths encoded with
// storage_string. Until then, an untracked file below a directory whose name has glob
// characters cannot be staged.
pub(super) fn literal(path: &[u8]) -> String {
    let path = storage_string(path);
    // Git's glob metacharacters (`simple_length` in Git and Grit).
    if path.starts_with(':') || path.contains(['*', '?', '[', '\\']) {
        format!(":(top,literal){path}")
    } else {
        path
    }
}

/// The stored directories above a path, outermost first.
pub(super) fn parents(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.iter()
        .enumerate()
        .filter_map(|(i, &byte)| (byte == b'/').then_some(&path[..i]))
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

pub(super) fn worktree_metadata(worktree: &Path, path: &[u8]) -> std::io::Result<Option<Metadata>> {
    // Treat paths hidden by a replaced parent as absent, never read through its symlink.
    for (end, _) in path.iter().enumerate().filter(|&(_, b)| *b == b'/') {
        let parent = worktree_path_from_index_rel(worktree, &path[..end]);
        if !metadata_if_present(&parent)?.is_some_and(|metadata| metadata.is_dir()) {
            return Ok(None);
        }
    }
    let metadata = metadata_if_present(&worktree_path_from_index_rel(worktree, path))?;
    Ok(metadata.filter(|meta| meta.is_file() || meta.is_dir() || meta.file_type().is_symlink()))
}

pub(super) fn metadata_if_present(path: &Path) -> std::io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

pub(super) fn check_path(
    path: &[u8],
    mode: FileMode,
    protect: ProtectOptions,
) -> RepositoryResult<()> {
    validate_path(path, mode, protect, PathValidationKind::Worktree)
        .context(RepositoryError::Operation("validating exact index path"))
}
