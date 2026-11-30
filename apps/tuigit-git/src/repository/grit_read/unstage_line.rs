use std::ops::Range;

use asyncgit::{
    FileDiff,
    sync::diff::{DiffLinePosition, DiffLineType},
};
use grit_lib::{
    diff::{
        TreeDiffStructured,
        structured::{StructuredHunk, StructuredLineKind},
    },
    index::{Index, IndexEntry},
    objects::{FileMode, ObjectId, ObjectKind},
    repo::Repository,
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, commit_diff};
use crate::repository::status_diff_snapshot;

/// The caller holds the index lock and has checked the exact entry and HEAD against Status.
/// Reverse one row of the staged diff, not a re-diff with different context or a fuzzy patch.
pub(super) fn reverse(
    repo: &Repository,
    index: &Index,
    entry: &IndexEntry,
    tree: Option<&ObjectId>,
    position: DiffLinePosition,
    snapshot: u64,
) -> RepositoryResult<IndexEntry> {
    let (files, shown) = checked_staged_diff(repo, index, tree, &entry.path, snapshot)?;
    let mut matching = shown
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .filter(|line| {
            line.position == position
                && matches!(line.line_type, DiffLineType::Add | DiffLineType::Delete)
        });
    // The EOF marker can share its coordinate with a content row. The request only
    // carries the coordinate, so neither of the two ambiguous rows is actionable.
    let selected = matching.next().ok_or_else(selection_changed)?;
    if matching.next().is_some() {
        return Err(selection_changed());
    }
    let [file] = files.as_slice() else {
        return Err(Report::new(RepositoryError::Operation(
            "cannot unstage a line from a staged file type change",
        )));
    };
    if !matches!(
        entry.mode,
        FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK
    ) {
        return Err(Report::new(RepositoryError::Operation(
            "unstaging a line requires an indexed blob",
        )));
    }

    let mut updated = read_blob(repo, &entry.oid)?;
    match (selected.line_type, position.old_lineno, position.new_lineno) {
        (DiffLineType::Add, None, Some(new)) => {
            let start = zero_based(new)?;
            let range = row_bytes(&updated, start, 1).ok_or_else(selection_changed)?;
            updated.drain(range);
        }
        (DiffLineType::Delete, Some(old), None) => {
            let old = usize::try_from(old)
                .context(RepositoryError::Operation("reading old line coordinate"))?;
            // Locate the insertion boundary using the new-side cursor of the shown hunk.
            // Replacements have deletions before additions; the new rows stay staged.
            let insertion =
                deletion_boundary(&file.structured.hunks, old).ok_or_else(selection_changed)?;
            let head = read_blob(repo, &file.entry.old_oid)?;
            let old_start = old.checked_sub(1).ok_or_else(selection_changed)?;
            let old_range = row_bytes(&head, old_start, 1).ok_or_else(selection_changed)?;
            let at = row_bytes(&updated, insertion, 0).ok_or_else(selection_changed)?;
            // Copy raw blob bytes, not the rendered text, and don't normalize other rows.
            updated.splice(at, head[old_range].iter().copied());
        }
        _ => return Err(selection_changed()),
    }

    write_replacement(repo, entry, &updated)
}

/// The caller holds the index lock and has checked the exact path and HEAD against Status.
/// Return no entry only if the selected hunk removes an entire staged addition.
pub(super) fn reverse_hunk(
    repo: &Repository,
    index: &Index,
    path: &[u8],
    tree: Option<&ObjectId>,
    hash: u64,
    snapshot: u64,
) -> RepositoryResult<Option<IndexEntry>> {
    let (files, shown) = checked_staged_diff(repo, index, tree, path, snapshot)?;
    let file = match files.as_slice() {
        [file] => file,
        [] => return Err(selection_changed()),
        _ => {
            return Err(Report::new(RepositoryError::Operation(
                "unstage the whole file to undo a staged file type change",
            )));
        }
    };
    let mut matching = shown
        .hunks
        .iter()
        .zip(&file.structured.hunks)
        .filter(|(displayed, _)| displayed.header_hash == hash);
    let (_, hunk) = matching.next().ok_or_else(selection_changed)?;
    if matching.next().is_some() {
        return Err(selection_changed());
    }

    let change = &file.entry;
    if ![change.old_mode, change.new_mode].into_iter().all(|mode| {
        matches!(
            mode,
            FileMode::ABSENT | FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK
        )
    }) {
        return Err(Report::new(RepositoryError::Operation(
            "unstaging a hunk requires blob content; unstage the whole file instead",
        )));
    }
    let current = index.get(path, 0);
    let old = if change.old_mode == FileMode::ABSENT {
        Vec::new()
    } else {
        read_blob(repo, &change.old_oid)?
    };
    let mut new = match current {
        Some(entry) => read_blob(repo, &entry.oid)?,
        None => Vec::new(),
    };
    let old_range = hunk_bytes(&old, hunk.old_start, hunk.old_lines)?;
    let new_range = hunk_bytes(&new, hunk.new_start, hunk.new_lines)?;
    let Some(entry) = current else {
        if old_range != (0..old.len()) {
            return Err(selection_changed());
        }
        return Ok(Some(IndexEntry::new(
            path.to_vec(),
            change.old_oid,
            change.old_mode,
        )));
    };
    if change.old_mode == FileMode::ABSENT && new_range == (0..new.len()) {
        return Ok(None);
    }

    // The diff compares raw lines (including CR and the final LF). Its context is
    // identical on both sides; keep all bytes outside the selected ranges untouched.
    new.splice(new_range, old[old_range].iter().copied());
    write_replacement(repo, entry, &new).map(Some)
}

fn checked_staged_diff(
    repo: &Repository,
    index: &Index,
    tree: Option<&ObjectId>,
    path: &[u8],
    snapshot: u64,
) -> RepositoryResult<(Vec<TreeDiffStructured>, FileDiff)> {
    let files = commit_diff::staged_structured(repo, index, tree, path)?;
    let shown = commit_diff::staged_display(&files)?;
    if status_diff_snapshot(&shown) != snapshot {
        return Err(selection_changed());
    }
    Ok((files, shown))
}

fn write_replacement(
    repo: &Repository,
    entry: &IndexEntry,
    updated: &[u8],
) -> RepositoryResult<IndexEntry> {
    let oid = repo
        .odb()
        .write(ObjectKind::Blob, updated)
        .context(RepositoryError::Operation(
            "writing partially unstaged blob",
        ))?;
    // The indexed bytes no longer describe the worktree stat (which we did not read).
    let mut replacement = IndexEntry::new(entry.path.clone(), oid, entry.mode);
    replacement.set_skip_worktree(entry.skip_worktree());
    replacement.set_assume_unchanged(entry.assume_unchanged());
    Ok(replacement)
}

fn deletion_boundary(hunks: &[StructuredHunk], old: usize) -> Option<usize> {
    hunks.iter().find_map(|hunk| {
        let row = hunk
            .lines
            .iter()
            .position(|line| line.kind == StructuredLineKind::Del && line.old == Some(old))?;
        let start = hunk_start(hunk.new_start, hunk.new_lines)?;
        start.checked_add(
            hunk.lines[..row]
                .iter()
                .filter(|line| line.new.is_some())
                .count(),
        )
    })
}

fn zero_based(row: u32) -> RepositoryResult<usize> {
    usize::try_from(row)
        .context(RepositoryError::Operation("reading new line coordinate"))?
        .checked_sub(1)
        .ok_or_else(selection_changed)
}

fn hunk_start(start: usize, count: usize) -> Option<usize> {
    // A zero-length unified range starts after the named line, not at it.
    start.checked_sub(usize::from(count != 0))
}

fn hunk_bytes(bytes: &[u8], start: usize, count: usize) -> RepositoryResult<Range<usize>> {
    hunk_start(start, count)
        .and_then(|start| row_bytes(bytes, start, count))
        .ok_or_else(selection_changed)
}

fn row_bytes(bytes: &[u8], start: usize, count: usize) -> Option<Range<usize>> {
    let mut rows = bytes.split_inclusive(|&byte| byte == b'\n');
    let start = (0..start).try_fold(0, |offset, _| Some(offset + rows.next()?.len()))?;
    let end = (0..count).try_fold(start, |offset, _| Some(offset + rows.next()?.len()))?;
    Some(start..end)
}

fn read_blob(repo: &Repository, oid: &ObjectId) -> RepositoryResult<Vec<u8>> {
    let object = repo
        .odb()
        .read(oid)
        .context(RepositoryError::Operation("reading staged diff blob"))?;
    if object.kind != ObjectKind::Blob {
        return Err(Report::new(RepositoryError::Operation(
            "staged diff object is not a blob",
        )));
    }
    Ok(object.data)
}

fn selection_changed() -> Report<RepositoryError> {
    Report::new(RepositoryError::StatusSelectionChanged)
}
