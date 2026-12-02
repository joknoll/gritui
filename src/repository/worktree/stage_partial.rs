use grit_lib::{
    diff::structured::{StructuredHunk, StructuredLineKind},
    index::{Index, IndexEntry},
    objects::ObjectKind,
    repo::Repository,
};
use rootcause::prelude::ResultExt;

use super::{
    scan::PartialSelection,
    worktree_diff::{self, WorktreePatch, hunk_start, next_row, selected_hunk},
};
use crate::repository::{
    FileDiff, RepositoryError, RepositoryResult,
    error::{fail, selection_changed},
    status_diff_snapshot,
};

/// The displayed diff and both repository-form byte sides used to build it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageSnapshot {
    display: u64,
    index_oid: grit_lib::objects::ObjectId,
    index_mode: grit_lib::objects::FileMode,
    worktree_oid: grit_lib::objects::ObjectId,
    worktree_mode: grit_lib::objects::FileMode,
}

impl WorktreePatch {
    pub(super) fn snapshot(
        &self,
        repo: &Repository,
        shown: &FileDiff,
    ) -> RepositoryResult<StageSnapshot> {
        let change = &self.change;
        let worktree_oid = repo
            .odb()
            .hash(ObjectKind::Blob, &change.new_bytes.data)
            .context(RepositoryError::Operation(
                "hashing exact worktree diff bytes",
            ))?;
        Ok(StageSnapshot {
            display: status_diff_snapshot(shown),
            index_oid: change.old_oid,
            index_mode: change.old_mode,
            worktree_oid,
            worktree_mode: change.new_mode,
        })
    }
}

/// The caller has locked and checked the selected index entry against Status.
pub(super) fn forward(
    repo: &Repository,
    index: &Index,
    entry: &IndexEntry,
    stored_path: &str,
    selection: PartialSelection,
    snapshot: StageSnapshot,
) -> RepositoryResult<IndexEntry> {
    // The diff scan may update stat data in memory. Publish only the selected entry,
    // never that scan's copy of the index.
    let (shown, patch) = worktree_diff::load_from_index(repo, stored_path, index.clone())?;
    let patch = patch.ok_or_else(selection_changed)?;
    if patch.snapshot(repo, &shown)? != snapshot {
        return Err(selection_changed());
    }
    let hunk = selected_hunk(&shown, selection)?;
    let bytes = selected_bytes(
        &patch.change.old_bytes.data,
        &patch.change.new_bytes.data,
        patch.hunks.get(hunk).ok_or_else(selection_changed)?,
        selection,
    )?;
    let oid = repo
        .odb()
        .write(ObjectKind::Blob, &bytes)
        .context(RepositoryError::Operation("writing partially staged blob"))?;
    // Only the blob changes. Don't claim that its contents match any cached stat data.
    Ok(IndexEntry::new(entry.path.clone(), oid, entry.mode))
}

fn selected_bytes(
    old: &[u8],
    new: &[u8],
    hunk: &StructuredHunk,
    selection: PartialSelection,
) -> RepositoryResult<Vec<u8>> {
    // Use exact byte slices, including CRLF/invalid UTF-8/EOF, not the rendered text.
    let old: Vec<_> = old.split_inclusive(|&byte| byte == b'\n').collect();
    let new: Vec<_> = new.split_inclusive(|&byte| byte == b'\n').collect();
    let mut old_pos = hunk_start(hunk.old_start, hunk.old_lines).ok_or_else(selection_changed)?;
    let mut new_pos = hunk_start(hunk.new_start, hunk.new_lines).ok_or_else(selection_changed)?;
    let (old_start, new_start) = (old_pos, new_pos);
    let mut out = old.get(..old_pos).ok_or_else(selection_changed)?.to_vec();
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
                let a = *next_row(&old, &mut old_pos, line.old)?;
                let b = *next_row(&new, &mut new_pos, line.new)?;
                if a != b {
                    return Err(selection_changed());
                }
                out.push(a);
            }
            StructuredLineKind::Del => {
                let row = *next_row(&old, &mut old_pos, line.old)?;
                if !selected {
                    out.push(row);
                }
                applied |= selected;
            }
            StructuredLineKind::Add => {
                let row = *next_row(&new, &mut new_pos, line.new)?;
                if selected {
                    out.push(row);
                }
                applied |= selected;
            }
        }
    }
    if !applied || old_pos - old_start != hunk.old_lines || new_pos - new_start != hunk.new_lines {
        return Err(selection_changed());
    }
    out.extend_from_slice(old.get(old_pos..).ok_or_else(selection_changed)?);
    if out
        .iter()
        .take(out.len().saturating_sub(1))
        .any(|row| !row.ends_with(b"\n"))
    {
        return Err(fail(
            "partial staging would join an unterminated line to another line",
        ));
    }
    Ok(out.concat())
}
