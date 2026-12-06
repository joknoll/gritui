use std::ops::Range;

use grit_lib::{
    diff::{
        TreeDiffStructured,
        structured::{StructuredHunk, StructuredLineKind},
    },
    index::{Index, IndexEntry},
    objects::{FileMode, ObjectId, ObjectKind},
    repo::Repository,
};
use rootcause::prelude::ResultExt;

use crate::repository::worktree::diff::{hunk_range, selected_hunk};
use crate::repository::{
    DiffLinePosition, DiffLineType, FileDiff, PartialSelection, RepositoryError, RepositoryResult,
    diff,
    error::{fail, selection_changed},
    status_diff_snapshot,
};

/// The caller holds the index lock and has checked the exact entry and HEAD against Status.
/// Reverse one row of the staged diff, not a re-diff with different context or a fuzzy patch.
pub(in crate::repository::worktree) fn reverse(
    repo: &Repository,
    index: &Index,
    entry: &IndexEntry,
    tree: Option<&ObjectId>,
    position: DiffLinePosition,
    snapshot: u64,
) -> RepositoryResult<IndexEntry> {
    let (files, shown) = checked_staged_diff(repo, index, tree, &entry.path, snapshot)?;
    let mut matching = shown.lines_with_hunk().filter(|(line, _)| {
        line.position == position
            && matches!(line.line_type, DiffLineType::Add | DiffLineType::Delete)
    });
    // The EOF marker can share its coordinate with a content row. The request only
    // carries the coordinate, so neither of the two ambiguous rows is actionable.
    let (selected, hunk) = matching.next().ok_or_else(selection_changed)?;
    if matching.next().is_some() {
        return Err(selection_changed());
    }
    let [file] = files.as_slice() else {
        return Err(fail("cannot unstage a line from a staged file type change"));
    };
    if !matches!(
        entry.mode,
        FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK
    ) {
        return Err(fail("unstaging a line requires an indexed blob"));
    }

    let hunk = file
        .structured
        .hunks
        .get(hunk)
        .ok_or_else(selection_changed)?;
    let mut updated = read_blob(repo, &entry.oid)?;
    match (selected.line_type, position.old_lineno, position.new_lineno) {
        (DiffLineType::Add, None, Some(new)) => {
            let start = selected_row(new, hunk.new_start, hunk.new_lines)?;
            let range = row_bytes(&updated, start, 1).ok_or_else(selection_changed)?;
            drop(updated.drain(range));
        }
        (DiffLineType::Delete, Some(old), None) => {
            let start = selected_row(old, hunk.old_start, hunk.old_lines)?;
            // Locate the insertion boundary using the new-side cursor of the shown hunk.
            // Replacements have deletions before additions; the new rows stay staged.
            let insertion = deletion_boundary(hunk, start).ok_or_else(selection_changed)?;
            let head = read_blob(repo, &file.entry.old_oid)?;
            let old = row_bytes(&head, start, 1)
                .and_then(|range| head.get(range))
                .ok_or_else(selection_changed)?;
            let at = row_bytes(&updated, insertion, 0).ok_or_else(selection_changed)?;
            // Copy raw blob bytes, not the rendered text, and don't normalize other rows.
            drop(updated.splice(at, old.iter().copied()));
        }
        _ => return Err(selection_changed()),
    }

    write_replacement(repo, entry, &updated)
}

/// The caller holds the index lock and has checked the exact path and HEAD against Status.
/// Return no entry only if the selected hunk removes an entire staged addition.
pub(in crate::repository::worktree) fn reverse_hunk(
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
            return Err(fail(
                "unstage the whole file to undo a staged file type change",
            ));
        }
    };
    let hunk = selected_hunk(&shown, PartialSelection::Hunk(hash))?;
    let hunk = file
        .structured
        .hunks
        .get(hunk)
        .ok_or_else(selection_changed)?;

    let change = &file.entry;
    if ![change.old_mode, change.new_mode].into_iter().all(|mode| {
        matches!(
            mode,
            FileMode::ABSENT | FileMode::REGULAR | FileMode::EXECUTABLE | FileMode::SYMLINK
        )
    }) {
        return Err(fail(
            "unstaging a hunk requires blob content; unstage the whole file instead",
        ));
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
    let old = old.get(old_range).ok_or_else(selection_changed)?;
    drop(new.splice(new_range, old.iter().copied()));
    write_replacement(repo, entry, &new).map(Some)
}

fn checked_staged_diff(
    repo: &Repository,
    index: &Index,
    tree: Option<&ObjectId>,
    path: &[u8],
    snapshot: u64,
) -> RepositoryResult<(Vec<TreeDiffStructured>, FileDiff)> {
    let files = diff::tree::staged_structured(repo, index, tree, path)?;
    let shown = diff::tree::staged_display(&files)?;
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

fn deletion_boundary(hunk: &StructuredHunk, old: usize) -> Option<usize> {
    let number = old.checked_add(1)?;
    let deletion = hunk
        .lines
        .iter()
        .position(|line| line.kind == StructuredLineKind::Del && line.old == Some(number))?;
    let preceding_new = hunk
        .lines
        .get(..deletion)?
        .iter()
        .filter(|line| line.new.is_some())
        .count();
    let range = hunk_range(hunk.new_start, hunk.new_lines)?;
    range
        .start
        .checked_add(preceding_new)
        .filter(|&at| at <= range.end)
}

fn selected_row(number: u32, start: usize, count: usize) -> RepositoryResult<usize> {
    let row = usize::try_from(number)
        .ok()
        .and_then(|number| number.checked_sub(1))
        .ok_or_else(selection_changed)?;
    let range = hunk_range(start, count).ok_or_else(selection_changed)?;
    if !range.contains(&row) {
        return Err(selection_changed());
    }
    Ok(row)
}

fn hunk_bytes(bytes: &[u8], start: usize, count: usize) -> RepositoryResult<Range<usize>> {
    hunk_range(start, count)
        .and_then(|range| row_bytes(bytes, range.start, count))
        .ok_or_else(selection_changed)
}

fn row_bytes(bytes: &[u8], start: usize, count: usize) -> Option<Range<usize>> {
    let mut rows = bytes.split_inclusive(|&byte| byte == b'\n');
    let start = (0..start).try_fold(0_usize, |offset, _| offset.checked_add(rows.next()?.len()))?;
    let end = (0..count).try_fold(start, |offset, _| offset.checked_add(rows.next()?.len()))?;
    Some(start..end)
}

fn read_blob(repo: &Repository, oid: &ObjectId) -> RepositoryResult<Vec<u8>> {
    let object = repo
        .odb()
        .read(oid)
        .context(RepositoryError::Operation("reading staged diff blob"))?;
    if object.kind != ObjectKind::Blob {
        return Err(fail("staged diff object is not a blob"));
    }
    Ok(object.data)
}

#[cfg(test)]
mod tests {
    use super::{row_bytes, selected_row};
    use crate::repository::{RepositoryError, error::STATUS_SELECTION_CHANGED};

    #[test]
    fn byte_ranges_preserve_raw_rows_and_only_allow_empty_spans_at_valid_boundaries() {
        let bytes = b"\xff\r\nrest";
        assert_eq!(row_bytes(bytes, 0, 1), Some(0..3));
        assert_eq!(row_bytes(bytes, 1, 1), Some(3..7));
        assert_eq!(row_bytes(bytes, 2, 0), Some(7..7));
        assert_eq!(row_bytes(bytes, 3, 0), None);
        assert_eq!(row_bytes(bytes, 1, 2), None);
    }

    #[test]
    fn an_unstage_line_must_be_inside_the_selected_hunk() {
        assert_eq!(selected_row(3, 2, 2).ok(), Some(2));
        for row in [0, 1, 4] {
            assert!(selected_row(row, 2, 2).is_err_and(|error| matches!(
                error.current_context(),
                RepositoryError::Operation(STATUS_SELECTION_CHANGED)
            )));
        }
    }
}
