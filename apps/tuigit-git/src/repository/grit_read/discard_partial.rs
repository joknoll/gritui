use std::sync::Arc;

use asyncgit::FileDiff;
use grit_lib::{
    diff::structured::{StructuredHunk, StructuredLineKind},
    index::{Index, IndexLock},
    objects::{FileMode, ObjectId, ObjectKind},
    porcelain::restore::{DiscardSnapshot, DiscardText},
    repo::Repository,
    repo_relpath::storage_bytes,
};
use rootcause::{Report, prelude::ResultExt};

use super::{
    PartialSelection, RepositoryError, RepositoryResult,
    worktree_diff::{self, WorktreePatch, selected_hunk},
};
use crate::repository::status_diff_snapshot;

#[derive(Clone, Debug)]
pub(crate) struct DiscardApproval {
    pub(crate) generation: u64,
    pub(crate) snapshot: Arc<DiscardDiffSnapshot>,
}

#[derive(Debug)]
pub(crate) struct DiscardDiffSnapshot {
    leaf: DiscardSnapshot,
    diff: DiffFingerprint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiffFingerprint {
    display: u64,
    index: (ObjectId, FileMode),
    worktree_mode: FileMode,
    raw: ObjectId,
    clean: ObjectId,
    checkout: ObjectId,
}

impl WorktreePatch {
    pub(super) fn capture(
        &self,
        repo: &Repository,
        index: &Index,
        path: &[u8],
        shown: &FileDiff,
        leaf: DiscardSnapshot,
    ) -> RepositoryResult<Arc<DiscardDiffSnapshot>> {
        let text = DiscardText::read(repo, index, path, &leaf)
            .context(RepositoryError::Operation("reading exact discard sides"))?;
        let diff = self.fingerprint(repo, shown, &text)?;
        Ok(Arc::new(DiscardDiffSnapshot { leaf, diff }))
    }

    fn fingerprint(
        &self,
        repo: &Repository,
        shown: &FileDiff,
        text: &DiscardText<'_>,
    ) -> RepositoryResult<DiffFingerprint> {
        let (raw, clean) = text.worktree_sides();
        let (checkout, indexed) = text.index_sides();
        if indexed != self.change.old_bytes.data || clean != self.change.new_bytes.data {
            return Err(selection_changed());
        }
        let hash = |bytes| {
            repo.odb()
                .hash(ObjectKind::Blob, bytes)
                .context(RepositoryError::Operation("hashing exact discard side"))
        };
        Ok(DiffFingerprint {
            display: status_diff_snapshot(shown),
            index: (self.change.old_oid, self.change.old_mode),
            worktree_mode: self.change.new_mode,
            raw: hash(raw)?,
            clean: hash(clean)?,
            checkout: hash(checkout)?,
        })
    }
}

/// Reverse the selected coordinates of the exact displayed diff under the caller's index lock.
pub(super) fn reverse(
    repo: &Repository,
    index: Index,
    lock: &IndexLock,
    stored_path: &str,
    selection: PartialSelection,
    approved: &DiscardDiffSnapshot,
    status: &DiscardSnapshot,
) -> RepositoryResult<()> {
    if !approved.leaf.same_present_leaf(status) {
        return Err(selection_changed());
    }
    let raw_path = storage_bytes(stored_path);
    // Validate the selected name and its parent chain before re-reading the displayed diff.
    let text = DiscardText::read(repo, &index, &raw_path, &approved.leaf)
        .context(RepositoryError::Operation("checking exact discard sides"))?;
    let (shown, patch) = worktree_diff::load_from_index(repo, stored_path, index)?;
    let patch = patch.ok_or_else(selection_changed)?;
    if patch.fingerprint(repo, &shown, &text)? != approved.diff {
        return Err(selection_changed());
    }
    let hunk = selected_hunk(&shown, selection)?;
    let hunk = patch.hunks.get(hunk).ok_or_else(selection_changed)?;
    let (raw, clean) = reverse_bytes(&text, hunk, selection)?;
    text.publish(repo, lock, &raw, &clean)
        .context(RepositoryError::Operation(
            "publishing partial worktree discard",
        ))
}

struct Row<'a> {
    raw: &'a [u8],
    clean: &'a [u8],
}

fn paired_rows<'a>((raw, clean): (&'a [u8], &'a [u8])) -> RepositoryResult<Vec<Row<'a>>> {
    let mut raw = raw.split_inclusive(|&byte| byte == b'\n');
    let rows = clean
        .split_inclusive(|&byte| byte == b'\n')
        .map(|clean| {
            let raw = raw.next().ok_or_else(unsafe_rows)?;
            let only_crlf = raw
                .strip_suffix(b"\r\n")
                .zip(clean.strip_suffix(b"\n"))
                .is_some_and(|(a, b)| a == b);
            if raw != clean && !only_crlf {
                return Err(unsafe_rows());
            }
            Ok(Row { raw, clean })
        })
        .collect::<RepositoryResult<Vec<_>>>()?;
    if raw.next().is_some() {
        return Err(unsafe_rows());
    }
    Ok(rows)
}

fn reverse_bytes(
    text: &DiscardText<'_>,
    hunk: &StructuredHunk,
    selection: PartialSelection,
) -> RepositoryResult<(Vec<u8>, Vec<u8>)> {
    let old = paired_rows(text.index_sides())?;
    let new = paired_rows(text.worktree_sides())?;
    let range_start = |start: usize, count| {
        // A zero-length range starts after the named line, not at it.
        start
            .checked_sub(usize::from(count != 0))
            .ok_or_else(selection_changed)
    };
    let old_start = range_start(hunk.old_start, hunk.old_lines)?;
    let new_start = range_start(hunk.new_start, hunk.new_lines)?;
    let (mut old_pos, mut new_pos) = (old_start, new_start);
    let mut out: Vec<_> = new
        .get(..new_start)
        .ok_or_else(selection_changed)?
        .iter()
        .collect();
    let mut applied = false;
    for line in &hunk.lines {
        let selected = match selection {
            PartialSelection::Hunk(_) => true,
            PartialSelection::Line(position) => {
                line.old == position.old_lineno.map(|n| n as usize)
                    && line.new == position.new_lineno.map(|n| n as usize)
            }
        };
        match line.kind {
            StructuredLineKind::Context => {
                let a = next_row(&old, &mut old_pos, line.old)?;
                let b = next_row(&new, &mut new_pos, line.new)?;
                if a.clean != b.clean {
                    return Err(unsafe_rows());
                }
                // The clean context matches, but the live bytes may have different EOL.
                out.push(b);
            }
            StructuredLineKind::Del => {
                let row = next_row(&old, &mut old_pos, line.old)?;
                if selected {
                    out.push(row);
                }
                applied |= selected;
            }
            StructuredLineKind::Add => {
                let row = next_row(&new, &mut new_pos, line.new)?;
                if !selected {
                    out.push(row);
                }
                applied |= selected;
            }
        }
    }
    if !applied || old_pos - old_start != hunk.old_lines || new_pos - new_start != hunk.new_lines {
        return Err(selection_changed());
    }
    out.extend(new.get(new_pos..).ok_or_else(selection_changed)?);
    if out
        .iter()
        .take(out.len().saturating_sub(1))
        .any(|row| !row.raw.ends_with(b"\n"))
    {
        return Err(Report::new(RepositoryError::Operation(
            "partial discard would join an unterminated line to another line",
        )));
    }
    let (mut raw, mut clean) = (Vec::new(), Vec::new());
    for row in out {
        raw.extend_from_slice(row.raw);
        clean.extend_from_slice(row.clean);
    }
    Ok((raw, clean))
}

fn next_row<'a, 'b>(
    rows: &'a [Row<'b>],
    pos: &mut usize,
    number: Option<usize>,
) -> RepositoryResult<&'a Row<'b>> {
    if number != pos.checked_add(1) {
        return Err(selection_changed());
    }
    let row = rows.get(*pos).ok_or_else(selection_changed)?;
    *pos += 1;
    Ok(row)
}

fn unsafe_rows() -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(
        "partial discard cannot map the displayed rows to exact worktree bytes",
    ))
}

fn selection_changed() -> Report<RepositoryError> {
    Report::new(RepositoryError::StatusSelectionChanged)
}
