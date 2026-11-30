//! Stage worktree changes into the index (`grit add` / commit `-a` engine).
//!
//! Uses index/worktree diffs instead of a full [`status`](super::status::status) pass so
//! `add` does not compute staged-vs-HEAD or ahead/behind when only staging is needed.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::config::ConfigSet;
use crate::crlf;
use crate::diff::{
    classify_embedded_git_repo_for_stage, classify_worktree_entry_for_add, mode_from_metadata,
    DiffIndexToWorktreeOptions, DiffStatus, EmbeddedGitRepoStage, WorktreeAddRefresh,
    WorktreeAddRefreshParams,
};
use crate::error::Result;
use crate::index::{
    entry_from_metadata, index_file_mtime, worktree_path_from_index_rel, Index, WorktreeModePolicy,
};
use crate::objects::{FileMode, ObjectKind};
use crate::path_icase::{paths_equal_with_options, worktree_path_collision_options};
use crate::path_validate::{validate_path, PathValidationKind, ProtectOptions};
use crate::porcelain::status::{
    collect_untracked_and_ignored_inner, IgnoredMode, UntrackedCacheMissAction, UntrackedScan,
};
use crate::precompose_config::effective_core_precomposeunicode_with_config;
use crate::repo::Repository;
use crate::repo::RepositoryError;
use crate::repo_relpath::storage_string;
use crate::unicode_normalization::resolve_worktree_path_for_staging;
use crate::worktree::WorktreeError;
use crate::worktree_rules::WorktreeRules;

/// Stage the contents of one exact repository-relative byte path in `index`.
///
/// This does not publish the index or run an index hook. The caller is responsible
/// for holding the index lock and verifying any earlier selection against the
/// locked index. An explicitly selected conflict is replaced by stage zero, with
/// resolve-undo records. No pathspec, recursive add, or index path replacement is
/// performed. `expected_mode` may constrain the selected worktree file type. A
/// directory is eligible only for a selected or already tracked gitlink.
/// Uses the builtin clean filters of libgit2's `Index::add_path`, not configured
/// external clean/process drivers, even if a driver is marked required.
///
/// # Errors
///
/// Refuses missing paths, unsupported file types, unsafe leading components and
/// index path collisions. Propagates filter, object store, and I/O errors.
pub fn stage_exact_worktree_file(
    repo: &Repository,
    index: &mut Index,
    path: &[u8],
    expected_mode: Option<FileMode>,
) -> Result<()> {
    let work_tree = repo.work_tree().ok_or(RepositoryError::RequiresWorkTree)?;
    let rules = WorktreeRules::from_repository(repo, index)?;
    let abs = exact_worktree_path(work_tree, index, path, rules.config())?;
    let stored = storage_string(path);
    let meta = fs::symlink_metadata(&abs)?;
    let recorded = index.get(path, 0).or_else(|| index.get(path, 2));
    // An explicitly selected new file can be outside the sparse patterns when
    // the index is expanded. exact_worktree_path already refuses descendants
    // of sparse-directory entries rather than expanding them implicitly.
    if recorded.is_some_and(|entry| entry.skip_worktree() || entry.assume_unchanged()) {
        return Err(exact_path_error(
            &stored,
            "the index excludes this worktree path",
        ));
    }
    let (mode, oid) = if meta.is_dir() {
        if expected_mode != Some(FileMode::GITLINK)
            && !(expected_mode.is_none() && index.has_gitlink_at(path))
        {
            return Err(exact_path_error(
                &stored,
                "the selected file became a directory",
            ));
        }
        let EmbeddedGitRepoStage::Gitlink(oid) =
            classify_embedded_git_repo_for_stage(index, &stored, &abs)?
        else {
            return Err(exact_path_error(&stored, "not an exact file or gitlink"));
        };
        (FileMode::GITLINK, oid)
    } else if meta.is_file() || meta.file_type().is_symlink() {
        let policy = WorktreeModePolicy::from_config(rules.config());
        let recorded_mode = recorded.map(|entry| entry.mode);
        let mut mode = policy.index_mode_for_worktree(exact_stage_mode(&meta), recorded_mode);
        let regular = |mode| matches!(mode, FileMode::REGULAR | FileMode::EXECUTABLE);
        if !policy.trust_filemode && regular(mode) && !recorded_mode.is_some_and(regular) {
            mode = FileMode::REGULAR;
        }
        if expected_mode
            .is_some_and(|expected| mode != expected && !(regular(mode) && regular(expected)))
        {
            return Err(exact_path_error(
                &stored,
                "the selected worktree mode changed",
            ));
        }
        validate_exact_path(path, &stored, mode, rules.config())?;
        let oid = if meta.file_type().is_symlink() {
            let target = fs::read_link(&abs)?;
            repo.odb().write(
                ObjectKind::Blob,
                &crate::diff::symlink_target_bytes(&target),
            )?
        } else {
            // Even when core.symlinks=false preserves a recorded symlink mode,
            // libgit2 applies its builtin conversion to the physical regular file.
            let attrs = rules.exact_file_attribute_values(path);
            let clean = crlf::LegacyStageClean::new(rules.conversion(), &attrs);
            if clean.is_identity() {
                let mut file = fs::File::open(&abs)?;
                repo.odb().write_stream(
                    ObjectKind::Blob,
                    meta.len(),
                    &mut file,
                    repo.odb().bulk_stage_write_options(),
                )?
            } else {
                // Legacy auto-EOL uses the merge base for an unmerged path,
                // even though mode selection above uses the "ours" entry.
                let prior = index.get(path, 0).or_else(|| index.get(path, 1));
                let data = clean.convert(fs::read(&abs)?, &stored, || {
                    prior.is_some_and(|entry| {
                        !regular(entry.mode)
                            || repo.odb().read(&entry.oid).is_ok_and(|object| {
                                object.kind == ObjectKind::Blob && object.data.contains(&b'\r')
                            })
                    })
                })?;
                repo.odb().write_with(
                    ObjectKind::Blob,
                    &data,
                    repo.odb().bulk_stage_write_options(),
                )?
            }
        };
        (mode, oid)
    } else {
        return Err(exact_path_error(&stored, "unsupported worktree file type"));
    };
    // Another process can change the worktree while the contents are read.
    check_worktree_parents(work_tree, path, &stored)?;
    if !same_worktree_metadata(&meta, &fs::symlink_metadata(&abs)?) {
        return Err(WorktreeError::FileChanged { path: stored }.into());
    }
    let mut entry = entry_from_metadata(&meta, path, oid, mode);
    if mode == FileMode::GITLINK {
        entry.size = 0;
    } else {
        entry.mark_content_verified();
    }
    index.stage_file(entry);
    Ok(())
}

/// Stage a selected unmerged file's contents, or resolve it by deletion when it is absent.
/// The caller must verify the selected conflict stages under the index lock before calling this.
pub fn stage_exact_conflict_resolution(
    repo: &Repository,
    index: &mut Index,
    path: &[u8],
) -> Result<()> {
    let stored = storage_string(path);
    if index.get(path, 0).is_some() || !(1..=3).any(|stage| index.get(path, stage).is_some()) {
        return Err(exact_path_error(
            &stored,
            "the selected path is not conflicted",
        ));
    }
    let worktree = repo.work_tree().ok_or(RepositoryError::RequiresWorkTree)?;
    let config = repo.config().snapshot()?;
    let abs = exact_worktree_path(worktree, index, path, &config)?;
    match fs::symlink_metadata(abs) {
        Ok(_) => stage_exact_worktree_file(repo, index, path, None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            index.remove_path_all_stages(path);
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn exact_stage_mode(meta: &fs::Metadata) -> FileMode {
    if meta.file_type().is_symlink() {
        return FileMode::SYMLINK;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // libgit2 canonicalizes the owner execute bit, not group/other bits.
        if meta.permissions().mode() & 0o100 != 0 {
            return FileMode::EXECUTABLE;
        }
    }
    FileMode::REGULAR
}

// Checkout's bulk writer can remove obstructing parents. An exact edit may not.
pub(super) fn exact_worktree_path(
    work_tree: &Path,
    index: &Index,
    path: &[u8],
    config: &ConfigSet,
) -> Result<PathBuf> {
    let stored = storage_string(path);
    validate_exact_path(path, &stored, FileMode::REGULAR, config)?;
    #[cfg(not(unix))]
    if std::str::from_utf8(path).is_err() {
        return Err(WorktreeError::NonUtf8Path { path: stored }.into());
    }
    let opts = worktree_path_collision_options(config.ignore_case(), config.precompose_unicode());
    let collides = |a: &[u8], b: &[u8]| {
        paths_equal_with_options(a, b, opts)
            || a.iter()
                .enumerate()
                .any(|(i, &c)| c == b'/' && paths_equal_with_options(&a[..i], b, opts))
    };
    for entry in index.entries() {
        if entry.path != path {
            let other = entry.path.strip_suffix(b"/").unwrap_or(&entry.path);
            if collides(path, other) || collides(other, path) {
                return Err(exact_path_error(
                    &stored,
                    "collides with another index path",
                ));
            }
        }
    }
    check_worktree_parents(work_tree, path, &stored)?;
    Ok(worktree_path_from_index_rel(work_tree, path))
}

pub(super) fn check_worktree_parents(work_tree: &Path, path: &[u8], stored: &str) -> Result<()> {
    for (i, _) in path.iter().enumerate().filter(|&(_, &c)| c == b'/') {
        let parent = worktree_path_from_index_rel(work_tree, &path[..i]);
        match fs::symlink_metadata(parent) {
            Ok(meta) if meta.is_dir() => (),
            Ok(_) => {
                return Err(exact_path_error(
                    stored,
                    "a leading component is not a real directory",
                ))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

pub(super) fn same_worktree_metadata(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino(), a.mode(), a.ctime(), a.ctime_nsec())
            != (b.dev(), b.ino(), b.mode(), b.ctime(), b.ctime_nsec())
        {
            return false;
        }
    }
    a.file_type() == b.file_type() && a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

pub(super) fn validate_exact_path(
    path: &[u8],
    stored: &str,
    mode: FileMode,
    config: &ConfigSet,
) -> Result<()> {
    let protect = ProtectOptions::from_config(config);
    // NTFS aliases and native separators are not exact byte paths even with protection disabled.
    #[cfg(windows)]
    let protect = ProtectOptions {
        protect_ntfs: true,
        ..protect
    };
    validate_path(path, mode, protect, PathValidationKind::Worktree)
        .map_err(|reason| crate::error::Error::invalid_path_component(stored, reason))
}

pub(super) fn exact_path_error(path: &str, reason: &str) -> crate::error::Error {
    WorktreeError::Path {
        detail: format!("{path}: {reason}"),
    }
    .into()
}

/// Result of [`stage_worktree_changes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StageWorktreeChangesOutcome {
    /// Index entries added, updated, or removed.
    pub changed: usize,
    /// Nested repositories newly recorded as gitlinks.
    pub embedded_gitlinks: Vec<String>,
}

/// Stage paths matching `pathspecs` (empty = entire worktree).
///
/// # Errors
///
/// Propagates I/O, diff, and object-database failures.
pub(crate) fn stage_worktree_changes(
    repo: &Repository,
    pathspecs: &[String],
) -> Result<StageWorktreeChangesOutcome> {
    let work_tree = repo.work_tree().ok_or(RepositoryError::RequiresWorkTree)?;

    let index_path = repo.index_path();
    let index_mtime = index_file_mtime(&index_path);
    let mut index = repo.load_index()?;
    let worktree_rules = crate::worktree_rules::WorktreeRules::from_repository(repo, &index)?;
    let config_arc = worktree_rules.config_arc();
    let precompose_unicode =
        effective_core_precomposeunicode_with_config(Some(repo.git_dir()), Some(&config_arc));

    let matcher = repo.pathspec_matcher(pathspecs)?;

    let rules_arc = std::sync::Arc::new(std::sync::Mutex::new(worktree_rules));
    let diff_opts = DiffIndexToWorktreeOptions {
        index_mtime,
        ignore_submodule_untracked: false,
        repository_git_dir: Some(repo.git_dir().to_path_buf()),
        config: Some(config_arc.clone()),
        worktree_rules: Some(std::sync::Arc::clone(&rules_arc)),
        refresh_fsmonitor: false,
        ..Default::default()
    };
    let (unstaged, _) = crate::diff::diff_index_to_worktree_with_options(
        repo.odb(),
        &mut index,
        work_tree,
        diff_opts,
    )?;
    let mut worktree_rules = rules_arc
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let conv = worktree_rules.conversion().clone();

    let mut embedded_gitlinks = Vec::new();
    let mut staged = 0usize;
    for entry in unstaged {
        let path = entry.path();
        if !matcher.matches(path) {
            continue;
        }
        if entry.status == DiffStatus::Deleted {
            if index.remove(path.as_bytes()) {
                staged += 1;
            }
            continue;
        }
        if stage_tracked_worktree_path(
            repo,
            work_tree,
            path,
            &mut index,
            index_mtime,
            &conv,
            &mut worktree_rules,
            precompose_unicode,
            &mut embedded_gitlinks,
        )? {
            staged += 1;
        }
    }

    let (untracked, _, _) = collect_untracked_and_ignored_inner(
        repo,
        &mut index,
        work_tree,
        pathspecs,
        None,
        UntrackedScan {
            ignored_mode: IgnoredMode::No,
            show_all: true,
            sort_paths: true,
            use_untracked_cache: false,
            cache_miss: UntrackedCacheMissAction::RefreshFull,
            clean_unit_dirs: None,
            listing_cache: None,
        },
        &worktree_rules,
        None,
    )?;
    for path in untracked {
        if !matcher.matches(&path) {
            continue;
        }
        if stage_new_worktree_path(
            repo,
            work_tree,
            &path,
            &mut index,
            precompose_unicode,
            &worktree_rules,
            &mut embedded_gitlinks,
        )? {
            staged += 1;
        }
    }

    if staged > 0 {
        repo.write_index(&mut index)?;
    }
    embedded_gitlinks.sort();
    embedded_gitlinks.dedup();
    Ok(StageWorktreeChangesOutcome {
        changed: staged,
        embedded_gitlinks,
    })
}

#[allow(clippy::too_many_arguments)]
fn stage_tracked_worktree_path(
    repo: &Repository,
    work_tree: &Path,
    rel_path: &str,
    index: &mut Index,
    index_mtime: Option<(u32, u32)>,
    conv: &crlf::ConversionConfig,
    rules: &mut crate::worktree_rules::WorktreeRules,
    precompose_unicode: bool,
    embedded_gitlinks: &mut Vec<String>,
) -> Result<bool> {
    let resolved = resolve_worktree_path_for_staging(work_tree, rel_path, precompose_unicode);
    let abs = resolved.abs;
    let meta = match std::fs::symlink_metadata(&abs) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    };
    let Some(ie) = index.get(rel_path.as_bytes(), 0).cloned() else {
        return stage_new_worktree_path(
            repo,
            work_tree,
            rel_path,
            index,
            precompose_unicode,
            rules,
            embedded_gitlinks,
        );
    };

    let staged_mode = WorktreeModePolicy::from_config(rules.config())
        .index_mode_for_worktree(mode_from_metadata(&meta), Some(ie.mode));
    let file_attrs = rules.file_attrs(rel_path, false);
    let refresh = classify_worktree_entry_for_add(&WorktreeAddRefreshParams {
        odb: repo.odb(),
        ie: &ie,
        meta: &meta,
        abs_path: &abs,
        rel_path,
        conv,
        file_attrs: &file_attrs,
        index_mtime,
        staged_mode,
        filter_process: Some(rules.filter_process()),
    })?;

    match refresh {
        WorktreeAddRefresh::UpToDate => Ok(false),
        WorktreeAddRefresh::ModeOnly { mode } => {
            if let Some(entry) = index.get_mut(rel_path.as_bytes(), 0) {
                entry.mode = mode;
            }
            Ok(true)
        }
        WorktreeAddRefresh::StatOnly => {
            let updated =
                crate::index::entry_from_metadata(&meta, rel_path.as_bytes(), ie.oid, ie.mode);
            index.add_or_replace(updated);
            Ok(true)
        }
        WorktreeAddRefresh::NeedsRestage => stage_new_worktree_path(
            repo,
            work_tree,
            rel_path,
            index,
            precompose_unicode,
            rules,
            embedded_gitlinks,
        ),
    }
}

fn stage_new_worktree_path(
    repo: &Repository,
    work_tree: &Path,
    rel_path: &str,
    index: &mut Index,
    precompose_unicode: bool,
    rules: &crate::worktree_rules::WorktreeRules,
    embedded_gitlinks: &mut Vec<String>,
) -> Result<bool> {
    let resolved = resolve_worktree_path_for_staging(work_tree, rel_path, precompose_unicode);
    let abs = resolved.abs;
    let index_relpath = resolved.index_relpath.trim_end_matches('/').to_owned();
    let meta = std::fs::symlink_metadata(&abs).map_err(crate::error::Error::Io)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        if let EmbeddedGitRepoStage::Gitlink(head_oid) =
            classify_embedded_git_repo_for_stage(index, &index_relpath, &abs)?
        {
            let mut entry =
                entry_from_metadata(&meta, index_relpath.as_bytes(), head_oid, FileMode::GITLINK);
            entry.size = 0;
            index.add_or_replace(entry);
            embedded_gitlinks.push(index_relpath);
            return Ok(true);
        }
        return Ok(false);
    }
    let recorded_mode = index.get(index_relpath.as_bytes(), 0).map(|e| e.mode);
    let mode = WorktreeModePolicy::from_config(rules.config())
        .index_mode_for_worktree(mode_from_metadata(&meta), recorded_mode);
    if mode == FileMode::TREE {
        return Ok(false);
    }

    let file_attrs = rules.file_attrs(&index_relpath, false);
    let conv = rules.conversion();
    let filter_fp = Some(rules.filter_process());
    let oid = if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&abs).map_err(crate::error::Error::Io)?;
        let data = crate::diff::symlink_target_bytes(&target);
        repo.odb().write(ObjectKind::Blob, &data)?
    } else {
        crate::diff::materialize_worktree_blob(
            repo.odb(),
            &abs,
            &meta,
            conv,
            &file_attrs,
            &index_relpath,
            None,
            filter_fp,
        )?
    };
    let entry = crate::index::entry_from_stat(&abs, index_relpath.as_bytes(), oid, mode)?;
    index.add_or_replace(entry);
    if index.fsmonitor_last_update.is_some() {
        if let Some(staged) = index.get_mut(index_relpath.as_bytes(), 0) {
            staged.set_fsmonitor_valid(true);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::RepositoryOptions;
    use std::process::Command;

    fn have_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Write with grit staging, verify index matches `git add` on the same tree.
    #[cfg_attr(
        not(feature = "full-tests"),
        ignore = "starts system git or is heavy; run with --features full-tests"
    )]
    #[test]
    fn stage_one_file_matches_git_index() {
        if !have_git() {
            return;
        }
        let td = tempfile::tempdir().expect("tempdir");
        let wt = td.path();
        let git_dir = wt.join(".git");
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(wt)
            .output()
            .expect("git init");
        std::fs::write(wt.join("a.txt"), b"one\n").expect("write");
        std::fs::write(wt.join("b.txt"), b"two\n").expect("write");
        Command::new("git")
            .args(["add", "a.txt", "b.txt"])
            .current_dir(wt)
            .output()
            .expect("git add");
        Command::new("git")
            .args(["commit", "-qm", "init"])
            .current_dir(wt)
            .output()
            .expect("commit");

        std::fs::write(wt.join("a.txt"), b"one changed\n").expect("modify");

        let repo = Repository::open(&git_dir, &RepositoryOptions::empty().with_work_tree(wt))
            .expect("open grit repo");
        let n = stage_worktree_changes(&repo, &[]).expect("stage");
        assert_eq!(n.changed, 1);

        let grit_index = repo.load_index().expect("grit index");
        let grit_blob = grit_index
            .get(b"a.txt", 0)
            .map(|e| e.oid)
            .expect("a.txt staged");

        Command::new("git")
            .args(["add", "a.txt"])
            .current_dir(wt)
            .output()
            .expect("git add");
        let git_index_path = git_dir.join("index");
        let git_index = Index::load(&git_index_path).expect("git index");
        let git_blob = git_index
            .get(b"a.txt", 0)
            .map(|e| e.oid)
            .expect("git a.txt");

        assert_eq!(grit_blob, git_blob);

        let fsck = Command::new("git")
            .args(["fsck"])
            .current_dir(wt)
            .output()
            .expect("fsck");
        assert!(
            fsck.status.success(),
            "{}",
            String::from_utf8_lossy(&fsck.stderr)
        );
    }
}
