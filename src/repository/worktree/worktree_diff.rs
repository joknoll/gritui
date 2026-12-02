use std::{
    fs::{self, Metadata},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use grit_lib::{
    diff::{
        DiffEntry, DiffStatus, DiffTarget, FileChange, RenameDetection, UncommittedDiff,
        structured::{SideBytes, StructuredHunk, structured_file_diff},
    },
    index::{Index, IndexLoadOptions, worktree_path_from_index_rel},
    objects::{FileMode, ObjectId},
    path_validate::{PathValidationKind, ProtectOptions, validate_component, validate_path},
    repo::Repository,
    repo_relpath::{as_utf8_for_matching, storage_bytes},
    worktree::pathspec::PathspecOptions,
    worktree::{crlf::is_binary, ignore::IgnoreMatcher},
};
use rootcause::prelude::ResultExt;

use super::scan::{PartialSelection, StatusDiff};
use crate::repository::{
    DiffLineType, FileDiff, RepositoryError, RepositoryResult,
    commit_diff::{append_file, diff_options},
    discovery::discover,
    error::{fail, selection_changed},
};

pub(super) struct WorktreePatch {
    pub(super) change: FileChange,
    pub(super) hunks: Vec<StructuredHunk>,
}

pub(super) fn hunk_start(start: usize, count: usize) -> Option<usize> {
    // A zero-length unified range starts after the named line, not at it.
    start.checked_sub(usize::from(count != 0))
}

pub(super) fn next_row<'a, T>(
    rows: &'a [T],
    pos: &mut usize,
    number: Option<usize>,
) -> RepositoryResult<&'a T> {
    if number != pos.checked_add(1) {
        return Err(selection_changed());
    }
    let row = rows.get(*pos).ok_or_else(selection_changed)?;
    *pos += 1;
    Ok(row)
}

pub(super) fn selected_hunk(
    shown: &FileDiff,
    selection: PartialSelection,
) -> RepositoryResult<usize> {
    let mut matching = shown.hunks.iter().enumerate().filter_map(|(i, hunk)| {
        let count = match selection {
            PartialSelection::Hunk(hash) => usize::from(hunk.header_hash == hash),
            PartialSelection::Line(position) => hunk
                .lines
                .iter()
                .filter(|line| {
                    line.position == position
                        && matches!(line.line_type, DiffLineType::Add | DiffLineType::Delete)
                })
                .count(),
        };
        (count != 0).then_some((i, count))
    });
    // A no-newline marker and its content row can have the same coordinate.
    if let Some((i, 1)) = matching.next()
        && matching.next().is_none()
    {
        Ok(i)
    } else {
        Err(selection_changed())
    }
}

pub(in crate::repository) fn load(root: &Path, stored_path: &str) -> RepositoryResult<StatusDiff> {
    let repo = discover(root).context(RepositoryError::Operation(
        "opening worktree diff repository",
    ))?;
    let index = repo
        .index()
        .load(&IndexLoadOptions::default())
        .context(RepositoryError::Operation("reading worktree diff index"))?;
    let path = storage_bytes(stored_path);
    let (diff, snapshots) =
        load_from_index_map(&repo, stored_path, index, |index, diff, patch| {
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

pub(super) fn load_from_index(
    repo: &Repository,
    stored_path: &str,
    index: Index,
) -> RepositoryResult<(FileDiff, Option<WorktreePatch>)> {
    load_from_index_map(repo, stored_path, index, |_, _, patch| Ok(patch))
}

fn load_from_index_map<T>(
    repo: &Repository,
    stored_path: &str,
    index: Index,
    use_patch: impl FnOnce(&Index, &FileDiff, WorktreePatch) -> RepositoryResult<T>,
) -> RepositoryResult<(FileDiff, Option<T>)> {
    let worktree = repo
        .work_tree()
        .ok_or_else(|| fail("diff requires a working tree"))?;
    let path = storage_bytes(stored_path);
    validate_path(
        &path,
        FileMode::REGULAR,
        ProtectOptions::default(),
        PathValidationKind::Worktree,
    )
    .context(RepositoryError::Operation("validating worktree diff path"))?;
    let metadata = worktree_metadata(worktree, &path)
        .context(RepositoryError::Operation("reading worktree diff path"))?;

    let mut out = FileDiff::default();
    if (1..=3).any(|stage| index.get(&path, stage).is_some()) {
        // A conflict has no stage-0 baseline. Do not make its markers stageable hunks.
        append_file(&mut out, 0, metadata.as_ref().map_or(0, Metadata::len), &[])?;
        return Ok((out, None));
    }
    let Some(tracked) = index.get(&path, 0) else {
        // A rename destination absent from the index is an untracked addition in the
        // single-path diff. Do not substitute the rename source's blob.
        let Some(metadata) = metadata else {
            return Ok((out, None));
        };
        if !inside_superproject(worktree, &index, &path)? {
            return Ok((out, None));
        }
        let mut ignore = IgnoreMatcher::from_repository(repo)
            .context(RepositoryError::Operation("loading worktree ignore rules"))?;
        let abs = worktree_path_from_index_rel(worktree, &path);
        if metadata.is_dir() {
            return match single_untracked_child(repo, &index, &mut ignore, worktree, &path, abs)? {
                Some((child, metadata)) => Ok((load_untracked(&child, &metadata)?, None)),
                None => Ok((out, None)),
            };
        }
        if is_ignored(
            &mut ignore,
            repo,
            &index,
            &as_utf8_for_matching(stored_path),
            false,
        )? {
            return Ok((out, None));
        }
        return Ok((load_untracked(&abs, &metadata)?, None));
    };

    if tracked.skip_worktree() || tracked.assume_unchanged() {
        return Ok((out, None));
    }
    let index_size = u64::from(tracked.size);
    let baseline = (tracked.oid, tracked.mode);
    let mut stageable = !tracked.intent_to_add()
        && tracked.mode.is_regular()
        && metadata.as_ref().is_some_and(Metadata::is_file);
    #[cfg(not(unix))]
    {
        stageable &= std::str::from_utf8(&path).is_ok();
    }
    #[cfg(windows)]
    {
        stageable &= !path.contains(&b'\\') && !path.contains(&b':');
    }
    // A boundary we cannot check must not get a writable snapshot, but should
    // not prevent the user from viewing the diff.
    stageable = stageable && matches!(inside_superproject(worktree, &index, &path), Ok(true));
    let deletion = metadata.is_none().then(|| {
        DiffEntry::new(
            DiffStatus::Deleted,
            Some(stored_path.to_owned()),
            None,
            tracked.mode,
            FileMode::ABSENT,
            tracked.oid,
            ObjectId::zero(),
        )
    });
    let mut work = UncommittedDiff::new(repo, index);
    let entries = if let Some(deletion) = deletion {
        vec![deletion]
    } else {
        const OPERATION: &str = "looking up worktree diff path";
        let pathspec = repo
            .pathspec(
                &[super::selected_path::literal(&path)],
                &PathspecOptions::default(),
            )
            .context(RepositoryError::Operation(OPERATION))?;
        work.entries(
            &DiffTarget::WorktreeVsIndex,
            &pathspec,
            &diff_options().with_renames(RenameDetection::Off),
        )
        .context(RepositoryError::Operation(OPERATION))?
        .entries
        .into_iter()
        .filter(|entry| storage_bytes(entry.path()) == path)
        .collect()
    };
    let entries = entries
        .into_iter()
        // The legacy pane has no patch for a dirty submodule at the same commit.
        .filter(|entry| {
            entry.old_mode != FileMode::GITLINK
                || entry.new_mode != FileMode::GITLINK
                || (!entry.new_oid.is_zero() && entry.old_oid != entry.new_oid)
        })
        .flat_map(split_type_change)
        .collect();
    let changes = work
        .load_worktree_changes(entries)
        .context(RepositoryError::Operation("loading worktree diff"))?;
    stageable &= changes.len() == 1;
    let mut staging = None;
    for change in changes {
        // Compare repository-form bytes, but report filesystem size for the live side.
        let old_size = match change.old_mode {
            FileMode::ABSENT => 0,
            FileMode::GITLINK => index_size,
            _ if index_size != 0 => index_size,
            _ => change.old_bytes.byte_len(),
        };
        let new_size = if change.new_mode == FileMode::ABSENT {
            0
        } else {
            metadata.as_ref().map_or(0, Metadata::len)
        };
        // Use the same hunks for display and selection. Driver matches affect only
        // the optional label, not the coordinates or the change's source bytes.
        let mut hunks = repo
            .diff()
            .file_diffs_from_changes(std::slice::from_ref(&change), diff_options())
            .context(RepositoryError::Operation("building worktree diff hunks"))?
            .pop()
            .map_or_else(Vec::new, |file| file.hunks);
        fill_missing_hunk_context(&mut hunks, &change.old_bytes.data);
        append_file(&mut out, old_size, new_size, &hunks)?;
        if stageable
            && !hunks.is_empty()
            && change.status == DiffStatus::Modified
            && change.old_path.is_none()
            && storage_bytes(&change.path) == path
            && (change.old_oid, change.old_mode) == baseline
            && change.new_mode.is_regular()
            && stable_regular_file(worktree, &path, metadata.as_ref())
        {
            staging = Some(WorktreePatch { change, hunks });
        }
    }
    let extra = staging
        .map(|patch| use_patch(work.index(), &out, patch))
        .transpose()?;
    Ok((out, extra))
}

fn stable_regular_file(worktree: &Path, path: &[u8], before: Option<&Metadata>) -> bool {
    let (Some(a), Ok(Some(b))) = (before, worktree_metadata(worktree, path)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino(), a.mode(), a.ctime(), a.ctime_nsec())
            != (b.dev(), b.ino(), b.mode(), b.ctime(), b.ctime_nsec())
        {
            return false;
        }
    }
    b.is_file()
        && a.len() == b.len()
        && a.modified()
            .ok()
            .zip(b.modified().ok())
            .is_some_and(|(a, b)| a == b)
}

fn single_untracked_child(
    repo: &Repository,
    index: &Index,
    ignore: &mut IgnoreMatcher,
    worktree: &Path,
    path: &[u8],
    abs: PathBuf,
) -> RepositoryResult<Option<(PathBuf, Metadata)>> {
    const OPERATION: &str = "listing collapsed untracked directory";
    // A collapsed untracked row has no index paths below it. Do not preview paths
    // inside a tracked directory or registered/embedded repository on a stale selection.
    let has_tracked_child = index.entries().iter().any(|entry| {
        entry
            .path
            .split_at_checked(path.len())
            .is_some_and(|(prefix, tail)| {
                tail.starts_with(b"/")
                    && (prefix == path
                        || (ignore.ignore_case() && prefix.eq_ignore_ascii_case(path)))
            })
    });
    if has_tracked_child {
        return Ok(None);
    }
    // IgnoreMatcher takes a UTF-8 lookup path, including for loading nested ignore
    // files. Do not guess which child is unique if we cannot resolve its ignore rules.
    let Ok(rel) = std::str::from_utf8(path) else {
        return Ok(None);
    };
    let mut pending = vec![(rel.to_owned(), abs)];
    let mut child = None;
    while let Some((rel, abs)) = pending.pop() {
        if is_ignored(ignore, repo, index, &rel, true)? {
            continue;
        }
        if metadata_if_present(&abs.join(".git"))
            .context(RepositoryError::Operation(OPERATION))?
            .is_some()
        {
            return Ok(None);
        }
        for entry in fs::read_dir(&abs).context(RepositoryError::Operation(OPERATION))? {
            let entry = entry.context(RepositoryError::Operation(OPERATION))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Ok(None);
            };
            if validate_component(
                name.as_bytes(),
                FileMode::REGULAR,
                ProtectOptions::default(),
                PathValidationKind::Worktree,
            )
            .is_err()
            {
                return Ok(None);
            }
            let kind = entry
                .file_type()
                .context(RepositoryError::Operation(OPERATION))?;
            let rel = format!("{rel}/{name}");
            if kind.is_dir() {
                pending.push((rel, entry.path()));
            } else if (kind.is_file() || kind.is_symlink())
                && !is_ignored(ignore, repo, index, &rel, false)?
            {
                if child.is_some() {
                    return Ok(None);
                }
                child = Some(rel);
            }
        }
    }
    let Some(child) = child else {
        return Ok(None);
    };
    let metadata = worktree_metadata(worktree, child.as_bytes())
        .context(RepositoryError::Operation("reading untracked child path"))?;
    Ok(metadata
        .filter(|meta| !meta.is_dir())
        .map(|meta| (worktree.join(child), meta)))
}

fn inside_superproject(worktree: &Path, index: &Index, path: &[u8]) -> RepositoryResult<bool> {
    for (end, _) in path.iter().enumerate().filter(|&(_, b)| *b == b'/') {
        let parent = &path[..end];
        if index
            .get(parent, 0)
            .is_some_and(|entry| entry.mode.is_gitlink())
        {
            return Ok(false);
        }
        let parent = worktree_path_from_index_rel(worktree, parent);
        if metadata_if_present(&parent.join(".git"))
            .context(RepositoryError::Operation(
                "checking worktree repository boundary",
            ))?
            .is_some()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_ignored(
    ignore: &mut IgnoreMatcher,
    repo: &Repository,
    index: &Index,
    rel: &str,
    is_dir: bool,
) -> RepositoryResult<bool> {
    ignore
        .is_path_ignored(repo, Some(index), rel, is_dir)
        .context(RepositoryError::Operation("checking untracked diff path"))
}

fn load_untracked(abs: &Path, metadata: &Metadata) -> RepositoryResult<FileDiff> {
    // Untracked previews compare against the actual on-disk bytes, not a clean-filtered blob.
    let (mode, data) = if metadata.file_type().is_symlink() {
        let target =
            fs::read_link(abs).context(RepositoryError::Operation("reading untracked symlink"))?;
        (
            FileMode::SYMLINK,
            target.as_os_str().as_encoded_bytes().to_vec(),
        )
    } else {
        let data = fs::read(abs).context(RepositoryError::Operation("reading untracked file"))?;
        (FileMode::REGULAR, data)
    };
    let binary = is_binary(&data);
    let bytes = SideBytes::from_bytes(data);
    let hunks = if binary {
        Vec::new()
    } else {
        structured_file_diff(
            FileMode::ABSENT,
            mode,
            &SideBytes::unread(0),
            &bytes,
            diff_options(),
        )
        .hunks
    };
    let mut out = FileDiff {
        untracked: true,
        ..FileDiff::default()
    };
    append_file(&mut out, 0, bytes.byte_len(), &hunks)?;
    Ok(out)
}

fn fill_missing_hunk_context(hunks: &mut [StructuredHunk], old: &[u8]) {
    // The legacy header labels a hunk with the nearest preceding unindented
    // identifier line (80 bytes max), without expanding the hunk's context.
    let mut lines = old.split(|byte| *byte == b'\n');
    let mut consumed = 0;
    let mut label = None;
    for hunk in hunks {
        let before = if hunk.old_lines == 0 {
            hunk.old_start
        } else {
            hunk.old_start.saturating_sub(1)
        };
        for line in lines.by_ref().take(before.saturating_sub(consumed)) {
            if line
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'$'))
            {
                label = Some(line.trim_ascii_end());
            }
        }
        consumed = before;
        if hunk.context.is_none() {
            hunk.context =
                label.map(|line| String::from_utf8_lossy(&line[..line.len().min(80)]).into_owned());
        }
    }
}

fn split_type_change(mut entry: DiffEntry) -> impl Iterator<Item = DiffEntry> {
    // A type change has separate deletion and addition hunks, in that order. The last
    // delta also supplies the displayed sizes, just like the old single-path reader.
    if entry.status != DiffStatus::TypeChanged {
        return [Some(entry), None].into_iter().flatten();
    }
    let mut removed = entry.clone();
    removed.status = DiffStatus::Deleted;
    removed.new_path = None;
    removed.new_mode = FileMode::ABSENT;
    removed.new_oid = ObjectId::zero();
    entry.status = DiffStatus::Added;
    entry.old_path = None;
    entry.old_mode = FileMode::ABSENT;
    entry.old_oid = ObjectId::zero();
    [Some(removed), Some(entry)].into_iter().flatten()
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

fn metadata_if_present(path: &Path) -> std::io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}
