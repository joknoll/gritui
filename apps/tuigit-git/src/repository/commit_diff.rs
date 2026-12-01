use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::Path,
};

use grit_lib::{
    diff::{
        DiffEntry, DiffOptions, DiffStatus, DiffTarget, RenameDetection, TreeDiffOptions,
        TreeDiffStructured,
        structured::{StructuredHunk, StructuredLineKind, format_hunk_range},
    },
    index::{Index, IndexEntry, IndexLoadOptions},
    objects::{FileMode, ObjectId},
    repo::Repository,
    repo_relpath::{storage_bytes, storage_string},
    worktree::pathspec::{Pathspec, PathspecGlobalFlags},
};
use rootcause::prelude::ResultExt;

use super::{RepositoryError, RepositoryResult, discovery::discover};
use crate::repository::{DiffLine, DiffLinePosition, DiffLineType, FileDiff, HistoryFile, Hunk};

pub(in crate::repository) fn staged(root: &Path, path: &str) -> RepositoryResult<FileDiff> {
    let repo =
        discover(root).context(RepositoryError::Operation("opening staged diff repository"))?;
    let index = repo
        .index()
        .load(&IndexLoadOptions::default().without_shared_index_freshening())
        .context(RepositoryError::Operation("reading staged diff index"))?;
    let head = repo
        .references()
        .head()
        .and_then(|head| head.tree(repo.odb()))
        .context(RepositoryError::Operation("reading staged diff base tree"))?;
    let files = staged_structured(&repo, &index, head.as_ref(), &storage_bytes(path))?;
    staged_display(&files)
}

pub(super) fn staged_structured(
    repo: &Repository,
    index: &Index,
    tree: Option<&ObjectId>,
    path: &[u8],
) -> RepositoryResult<Vec<TreeDiffStructured>> {
    let diff = repo.diff();
    // A rename destination is displayed as an addition, as in the legacy single-path diff.
    let Some(entry) = staged_entry(repo, index, tree, path)? else {
        return Ok(Vec::new());
    };
    // The legacy single-file diff displays type changes as a deletion and an addition.
    let entries = if entry.status == DiffStatus::TypeChanged {
        let mut deleted = entry.clone();
        deleted.status = DiffStatus::Deleted;
        deleted.new_path = None;
        deleted.new_mode = FileMode::ABSENT;
        deleted.new_oid = ObjectId::zero();
        let mut added = entry;
        added.status = DiffStatus::Added;
        added.old_path = None;
        added.old_mode = FileMode::ABSENT;
        added.old_oid = ObjectId::zero();
        vec![deleted, added]
    } else {
        vec![entry]
    };
    diff.structured(entries, &diff_options())
        .context(RepositoryError::Operation("loading staged diff"))
}

// Project just the selected byte path into the app's single-file diff, not a pathspec.
fn staged_entry(
    repo: &Repository,
    index: &Index,
    tree: Option<&ObjectId>,
    path: &[u8],
) -> RepositoryResult<Option<DiffEntry>> {
    const TYPE_BITS: u32 = 0o170_000;

    let indexed = index.get(path, 0);
    if indexed.is_some_and(IndexEntry::intent_to_add)
        || (1..=3).any(|stage| index.get(path, stage).is_some())
    {
        return Ok(None);
    }
    let committed = tree
        .map(|tree| repo.odb().tree_entry_at_path(tree, path))
        .transpose()
        .context(RepositoryError::Operation("looking up staged file"))?
        .flatten()
        .filter(|entry| entry.mode != FileMode::TREE);
    let (old_oid, old_mode) = committed.map_or((ObjectId::zero(), FileMode::ABSENT), |entry| {
        (entry.oid, entry.mode)
    });
    let (new_oid, new_mode) = indexed.map_or((ObjectId::zero(), FileMode::ABSENT), |entry| {
        (entry.oid, entry.mode)
    });
    if old_oid == new_oid && old_mode == new_mode {
        return Ok(None);
    }
    let status = match (old_mode, new_mode) {
        (FileMode::ABSENT, _) => DiffStatus::Added,
        (_, FileMode::ABSENT) => DiffStatus::Deleted,
        _ if old_mode.bits() & TYPE_BITS != new_mode.bits() & TYPE_BITS => DiffStatus::TypeChanged,
        _ => DiffStatus::Modified,
    };
    let stored = storage_string(path);
    Ok(Some(DiffEntry::new(
        status,
        (!old_mode.is_absent()).then(|| stored.clone()),
        (!new_mode.is_absent()).then_some(stored),
        old_mode,
        new_mode,
        old_oid,
        new_oid,
    )))
}

pub(super) fn staged_display(files: &[TreeDiffStructured]) -> RepositoryResult<FileDiff> {
    let mut out = FileDiff::default();
    for file in files {
        append_file(
            &mut out,
            file.old_size,
            file.new_size,
            &file.structured.hunks,
        )?;
    }
    Ok(out)
}

pub(in crate::repository) fn changed_files(
    repo: &Repository,
    old_tree: Option<&[u8]>,
    new_tree: &[u8],
) -> RepositoryResult<Vec<HistoryFile>> {
    let old = old_tree
        .map(ObjectId::from_bytes)
        .transpose()
        .context(RepositoryError::Operation("reading history parent tree id"))?;
    let new = ObjectId::from_bytes(new_tree)
        .context(RepositoryError::Operation("reading history tree id"))?;
    let diff = repo
        .diff()
        .tree_to_tree(old.as_ref(), Some(&new), &TreeDiffOptions::default())
        .context(RepositoryError::Operation("listing changed history files"))?;
    let mut files = Vec::with_capacity(diff.entries.len());
    for entry in diff.entries {
        let path = String::from_utf8_lossy(&storage_bytes(entry.path())).into_owned();
        if entry.status == DiffStatus::TypeChanged {
            // The existing unpaired history list represents type changes as delete/add.
            files.push(HistoryFile {
                path: path.clone(),
                status: 'D',
            });
            files.push(HistoryFile { path, status: 'A' });
            continue;
        }
        let status = match entry.status {
            DiffStatus::Added => 'A',
            DiffStatus::Deleted => 'D',
            DiffStatus::Renamed => 'R',
            _ => 'M',
        };
        files.push(HistoryFile { path, status });
    }
    Ok(files)
}

pub(in crate::repository) fn load(root: &Path, id: &str, path: &str) -> RepositoryResult<FileDiff> {
    let repo =
        discover(root).context(RepositoryError::Operation("opening commit diff repository"))?;
    let id = id
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading commit id"))?;
    // Grit pathspecs and diff entries use storage form, including for literal names
    // that would otherwise be decoded as a non-UTF-8 path.
    let stored_path = storage_string(path.as_bytes());
    let pathspec = Pathspec::scoped(
        [format!(":(top,literal){stored_path}")],
        PathspecGlobalFlags::default(),
    );
    let options = diff_options();
    let diff = repo.diff();
    let mut files = diff
        .files(&DiffTarget::Commit(id), &pathspec, &options)
        .context(RepositoryError::Operation("loading commit diff"))?;
    let stashes = repo
        .stash()
        .list()
        .context(RepositoryError::Operation("reading stash refs"))?;
    if stashes.iter().any(|entry| entry.oid == id) {
        let commit = repo
            .objects()
            .read_commit(&id)
            .context(RepositoryError::Operation("reading stash commit"))?;
        if let Some(&untracked) = commit.parents.get(2) {
            files.extend(
                diff.files(&DiffTarget::Commit(untracked), &pathspec, &options)
                    .context(RepositoryError::Operation("loading stash untracked diff"))?,
            );
        }
    }

    let mut out = FileDiff::default();
    for file in files.into_iter().filter(|file| file.path == stored_path) {
        append_file(&mut out, file.old_size, file.new_size, &file.hunks)?;
    }
    Ok(out)
}

pub(super) fn diff_options() -> DiffOptions {
    DiffOptions::default()
        .with_renames(RenameDetection::Off)
        .with_indent_heuristic(false)
        .with_word_level_inline(false)
}

pub(super) fn append_file(
    out: &mut FileDiff,
    old_size: u64,
    new_size: u64,
    hunks: &[StructuredHunk],
) -> RepositoryResult<()> {
    out.sizes = (old_size, new_size);
    out.size_delta = i64::try_from(new_size)
        .unwrap_or(i64::MAX)
        .saturating_sub(i64::try_from(old_size).unwrap_or(i64::MAX));
    for hunk in hunks {
        let hunk = display_hunk(hunk)?;
        out.lines += hunk.lines.len();
        out.hunks.push(hunk);
    }
    Ok(())
}

fn display_hunk(hunk: &StructuredHunk) -> RepositoryResult<Hunk> {
    let number = |value: usize| {
        u32::try_from(value).context(RepositoryError::Operation("reading diff coordinates"))
    };
    // Review anchors use the existing hash of the four unified hunk coordinates.
    let mut hasher = DefaultHasher::new();
    (
        number(hunk.old_start)?,
        number(hunk.old_lines)?,
        number(hunk.new_start)?,
        number(hunk.new_lines)?,
    )
        .hash(&mut hasher);
    let mut header = format!(
        "@@ -{} +{} @@",
        format_hunk_range(hunk.old_start, hunk.old_lines),
        format_hunk_range(hunk.new_start, hunk.new_lines)
    );
    if let Some(context) = &hunk.context {
        header.push(' ');
        header.push_str(context);
    }
    let mut lines = vec![DiffLine {
        line_type: DiffLineType::Header,
        content: header.into(),
        ..DiffLine::default()
    }];
    for line in &hunk.lines {
        let line_type = match line.kind {
            StructuredLineKind::Context => DiffLineType::None,
            StructuredLineKind::Add => DiffLineType::Add,
            StructuredLineKind::Del => DiffLineType::Delete,
        };
        let text: String = line
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect();
        let position = DiffLinePosition {
            old_lineno: line.old.map(number).transpose()?,
            new_lineno: line.new.map(number).transpose()?,
        };
        lines.push(DiffLine {
            line_type,
            content: text.trim_matches(['\r', '\n']).into(),
            position,
        });
        if line.no_newline_at_eof {
            // The legacy display labels the newline change, not the preceding
            // content change. Keep its position so review anchors are unchanged.
            let line_type = match line.kind {
                StructuredLineKind::Context => DiffLineType::None,
                StructuredLineKind::Add => DiffLineType::Delete,
                StructuredLineKind::Del => DiffLineType::Add,
            };
            lines.push(DiffLine {
                line_type,
                content: "\\ No newline at end of file".into(),
                position,
            });
        }
    }
    Ok(Hunk {
        header_hash: hasher.finish(),
        lines,
    })
}
