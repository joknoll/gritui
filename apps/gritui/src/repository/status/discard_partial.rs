use std::{fs, io::Write as _, path::PathBuf, sync::Arc};

use grit_lib::{
    diff::structured::{StructuredHunk, StructuredLineKind},
    index::{Index, worktree_path_from_index_rel},
    objects::{FileMode, ObjectId, ObjectKind},
    repo::Repository,
    repo_relpath::storage_bytes,
    worktree::{crlf::convert_to_worktree_eager, worktree_rules::WorktreeRules},
};
use rootcause::{Report, prelude::ResultExt};

use super::{
    PartialSelection, RepositoryError, RepositoryResult,
    worktree_diff::{self, WorktreePatch, selected_hunk, worktree_metadata},
};
use crate::repository::{FileDiff, status_diff_snapshot};

#[derive(Clone, Debug)]
pub(crate) struct DiscardApproval {
    pub(crate) generation: u64,
    pub(crate) snapshot: Arc<DiscardDiffSnapshot>,
}

#[derive(Debug)]
pub(crate) struct DiscardDiffSnapshot(DiffFingerprint);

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
    ) -> RepositoryResult<Arc<DiscardDiffSnapshot>> {
        let text = read_sides(repo, index, path, self)?;
        Ok(Arc::new(DiscardDiffSnapshot(
            self.fingerprint(repo, shown, &text)?,
        )))
    }

    fn fingerprint(
        &self,
        repo: &Repository,
        shown: &FileDiff,
        text: &SelectedText,
    ) -> RepositoryResult<DiffFingerprint> {
        let hash = |bytes| {
            repo.odb()
                .hash(ObjectKind::Blob, bytes)
                .context(RepositoryError::Operation("hashing exact discard side"))
        };
        Ok(DiffFingerprint {
            display: status_diff_snapshot(shown),
            index: (self.change.old_oid, self.change.old_mode),
            worktree_mode: self.change.new_mode,
            raw: hash(&text.raw)?,
            clean: hash(&self.change.new_bytes.data)?,
            checkout: hash(&text.checkout)?,
        })
    }
}

/// Reverse the selected coordinates of the exact displayed diff under the caller's index lock.
pub(super) fn reverse(
    repo: &Repository,
    index: &Index,
    stored_path: &str,
    selection: PartialSelection,
    approved: &DiscardDiffSnapshot,
) -> RepositoryResult<()> {
    let raw_path = storage_bytes(stored_path);
    let (shown, patch) = worktree_diff::load_from_index(repo, stored_path, index.clone())?;
    let patch = patch.ok_or_else(selection_changed)?;
    let text = read_sides(repo, index, &raw_path, &patch)?;
    if patch.fingerprint(repo, &shown, &text)? != approved.0 {
        return Err(selection_changed());
    }
    let hunk = selected_hunk(&shown, selection)?;
    let hunk = patch.hunks.get(hunk).ok_or_else(selection_changed)?;
    let bytes = reverse_bytes(&text, &patch, hunk, selection)?;

    let operation = || RepositoryError::Operation("writing selected worktree lines");
    let parent = text.path.parent().ok_or_else(selection_changed)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).context(operation())?;
    file.write_all(&bytes).context(operation())?;
    file.as_file()
        .set_permissions(text.permissions)
        .context(operation())?;
    file.persist(&text.path).context(operation())?;
    Ok(())
}

struct SelectedText {
    path: PathBuf,
    permissions: fs::Permissions,
    raw: Vec<u8>,
    checkout: Vec<u8>,
}

fn read_sides(
    repo: &Repository,
    index: &Index,
    raw_path: &[u8],
    patch: &WorktreePatch,
) -> RepositoryResult<SelectedText> {
    let operation = || RepositoryError::Operation("reading selected worktree lines");
    let root = repo.work_tree().ok_or_else(selection_changed)?;
    let meta = worktree_metadata(root, raw_path)
        .context(operation())?
        .filter(fs::Metadata::is_file)
        .ok_or_else(selection_changed)?;
    let abs = worktree_path_from_index_rel(root, raw_path);
    let raw = fs::read(&abs).context(operation())?;
    let rel = String::from_utf8_lossy(raw_path);
    let rules = WorktreeRules::from_repository(repo, index).context(operation())?;
    let checkout = convert_to_worktree_eager(
        &patch.change.old_bytes.data,
        &rel,
        rules.conversion(),
        &rules.file_attrs(&rel, false),
        Some(&patch.change.old_oid.to_string()),
        None,
        Some(rules.filter_process()),
    )
    .context(operation())?;
    Ok(SelectedText {
        path: abs,
        permissions: meta.permissions(),
        raw,
        checkout,
    })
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
    text: &SelectedText,
    patch: &WorktreePatch,
    hunk: &StructuredHunk,
    selection: PartialSelection,
) -> RepositoryResult<Vec<u8>> {
    let old = paired_rows((&text.checkout, &patch.change.old_bytes.data))?;
    let new = paired_rows((&text.raw, &patch.change.new_bytes.data))?;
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
    Ok(out
        .into_iter()
        .flat_map(|row| row.raw.iter().copied())
        .collect())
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
