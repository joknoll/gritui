use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use grit_lib::{
    diff::{DiffEntry, DiffStatus},
    index::{
        Index, IndexEntry, IndexLoadOptions, MODE_EXECUTABLE, MODE_GITLINK, MODE_REGULAR,
        MODE_SYMLINK, MODE_TREE, SparseIndexLoad, sparse_checkout::SparseCheckout,
    },
    objects::{ObjectId, TreeEntry},
    path_validate::{EntryMode, PathValidationKind, ProtectOptions, validate_path},
    porcelain::status::StatusModel,
    repo_relpath::storage_bytes,
    state::HeadState,
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discover};

#[derive(Clone, Copy)]
pub(in crate::repository) enum FileIndexAction {
    Unstage,
    StageDeletion,
}

pub(in crate::repository) struct FileEditTargets {
    generation: u64,
    head: HeadState,
    head_tree: Option<ObjectId>,
    staged: HashMap<String, Option<FileState>>,
    deletions: HashMap<String, Option<FileState>>,
}

// The distinction between a selected deletion (no index entry) and an unavailable
// selection matters when restoring a HEAD entry.
enum Target {
    Exact(Option<FileState>),
    Unavailable,
}

#[derive(PartialEq, Eq)]
struct FileState {
    oid: ObjectId,
    mode: u32,
    intent_to_add: bool,
}

impl From<&IndexEntry> for FileState {
    fn from(entry: &IndexEntry) -> Self {
        Self {
            oid: entry.oid,
            mode: entry.mode,
            intent_to_add: entry.intent_to_add(),
        }
    }
}

impl FileEditTargets {
    pub(in crate::repository) fn new(generation: u64, model: &StatusModel) -> Self {
        let conflicts: HashSet<&str> = model.conflicts.iter().map(String::as_str).collect();
        let collect = |rows: &[DiffEntry], action| {
            let mut targets = HashMap::new();
            for row in rows {
                // As with the legacy file action, select only the rename destination.
                let path = row.path();
                targets
                    .entry(path)
                    .and_modify(|target| *target = Target::Unavailable)
                    .or_insert_with(|| {
                        if row.status == DiffStatus::Unmerged
                            || conflicts.contains(path)
                            || (matches!(action, FileIndexAction::StageDeletion)
                                && row.status != DiffStatus::Deleted)
                        {
                            Target::Unavailable
                        } else {
                            let entry = model.index.get(&storage_bytes(path), 0);
                            match entry {
                                Some(entry) => Target::Exact(Some(FileState::from(entry))),
                                None if row.status == DiffStatus::Deleted => Target::Exact(None),
                                None => Target::Unavailable,
                            }
                        }
                    });
            }
            targets
                .into_iter()
                .filter_map(|(path, target)| match target {
                    Target::Exact(expected) => Some((path.to_owned(), expected)),
                    Target::Unavailable => None,
                })
                .collect()
        };
        Self {
            generation,
            head: model.head.clone(),
            head_tree: model.head_tree,
            staged: collect(&model.staged, FileIndexAction::Unstage),
            deletions: collect(&model.unstaged, FileIndexAction::StageDeletion),
        }
    }

    pub(in crate::repository) fn apply(
        &self,
        root: &Path,
        generation: u64,
        path: &str,
        action: FileIndexAction,
    ) -> RepositoryResult<()> {
        self.apply_exact(root, generation, path, action)
            .attach_with(|| path.to_owned())
    }

    fn apply_exact(
        &self,
        root: &Path,
        generation: u64,
        path: &str,
        action: FileIndexAction,
    ) -> RepositoryResult<()> {
        if generation != self.generation {
            return Err(selection_changed("status generation no longer matches"));
        }
        let targets = match action {
            FileIndexAction::Unstage => &self.staged,
            FileIndexAction::StageDeletion => &self.deletions,
        };
        let Some(expected) = targets.get(path) else {
            return Err(selection_changed(
                "not a distinct, non-conflicted status path",
            ));
        };
        let path = storage_bytes(path);
        let repo = discover(root).context(RepositoryError::Operation("opening file repository"))?;
        let index_file = repo.index();
        let mut lock = index_file
            .begin_update()
            .context(RepositoryError::Operation("locking index for file edit"))?;
        // Read the current index only after locking, so unrelated newer edits survive.
        let mut index = index_file
            .load(&IndexLoadOptions::default().with_sparse(SparseIndexLoad::Preserve))
            .context(RepositoryError::Operation("loading locked index"))?;
        let current = exact_entry(&index, &path)?;
        if current.map(FileState::from).as_ref() != expected.as_ref() {
            return Err(selection_changed("the selected index entry changed"));
        }
        let config = repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation(
                "reading file edit configuration",
            ))?;
        let protect = ProtectOptions::from_config(&config);
        check_path(&path, MODE_REGULAR, protect)?;

        match action {
            FileIndexAction::Unstage => {
                let head = repo
                    .references()
                    .head()
                    .context(RepositoryError::Operation("reading HEAD under index lock"))?;
                if matches!(head, HeadState::Invalid) || head != self.head {
                    return Err(selection_changed("HEAD changed or is invalid"));
                }
                // Do not resolve a new tree from a ref after validating the status snapshot.
                let leaf = match self.head_tree {
                    Some(tree) => repo
                        .odb()
                        .tree_entry_at_path(&tree, &path)
                        .context(RepositoryError::Operation("looking up exact HEAD path"))?
                        .filter(|entry| entry.mode != MODE_TREE),
                    None if head.is_unborn() => None,
                    None => return Err(selection_changed("status did not record a HEAD tree")),
                };
                if let Some(leaf) = leaf {
                    check_path(&path, leaf.mode, protect)?;
                    if index
                        .entries()
                        .iter()
                        .any(|entry| is_below(&entry.path, &path) || is_below(&path, &entry.path))
                    {
                        return Err(operation(
                            "restoring this file would collide with another index path",
                        ));
                    }
                    let skip_worktree = match current {
                        Some(entry) => entry.skip_worktree(),
                        None => SparseCheckout::from_config(repo.git_dir(), &config)
                            .context(RepositoryError::Operation("reading sparse checkout rules"))?
                            .is_some_and(|sparse| !sparse.includes_index_path(&path)),
                    };
                    let entry = from_head(path.into_owned(), &leaf, skip_worktree)?;
                    if skip_worktree {
                        index.version = index.version.max(3);
                    }
                    index.add_or_replace(entry);
                } else if !index.remove(&path) {
                    return Err(selection_changed(
                        "there is no exact staged entry to remove",
                    ));
                }
            }
            FileIndexAction::StageDeletion => {
                let Some(entry) = current else {
                    return Err(selection_changed("the selected deletion is not tracked"));
                };
                if entry.skip_worktree() || entry.assume_unchanged() {
                    return Err(selection_changed(
                        "the index now excludes this path from worktree checks",
                    ));
                }
                #[cfg(not(unix))]
                std::str::from_utf8(&path).context(RepositoryError::Operation(
                    "cannot probe a non-UTF-8 worktree path",
                ))?;
                #[cfg(windows)]
                if path.contains(&b'\\') || path.contains(&b':') {
                    return Err(operation(
                        "the index path does not name one exact Windows path",
                    ));
                }
                let changes = repo
                    .diff()
                    .index_to_worktree_path(&mut index, &path)
                    .context(RepositoryError::Operation(
                        "rechecking the selected deletion",
                    ))?;
                if !matches!(changes.as_slice(), [change] if change.status == DiffStatus::Deleted && storage_bytes(change.path()) == path)
                {
                    return Err(selection_changed("the worktree path is no longer deleted"));
                }
                index.remove(&path);
            }
        }
        index_file
            .commit_update_without_hook(&mut lock, &mut index)
            .context(RepositoryError::Operation("writing index after file edit"))
    }
}

fn exact_entry<'a>(index: &'a Index, path: &[u8]) -> RepositoryResult<Option<&'a IndexEntry>> {
    let mut found = None;
    for entry in index.entries() {
        if entry.is_sparse_directory_placeholder() {
            let dir = entry.path.strip_suffix(b"/").unwrap_or(&entry.path);
            if dir == path || is_below(path, dir) {
                return Err(operation(
                    "selected path is covered by a sparse index directory",
                ));
            }
        }
        if entry.path == path {
            if entry.stage() != 0 || found.is_some() {
                return Err(selection_changed(
                    "the selected index path is unmerged or ambiguous",
                ));
            }
            found = Some(entry);
        }
    }
    Ok(found)
}

fn is_below(path: &[u8], dir: &[u8]) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|tail| tail.starts_with(b"/"))
}

fn check_path(path: &[u8], mode: u32, protect: ProtectOptions) -> RepositoryResult<()> {
    validate_path(
        path,
        EntryMode::new(mode),
        protect,
        PathValidationKind::Worktree,
    )
    .context(RepositoryError::Operation("validating exact index path"))
}

fn from_head(
    path: Vec<u8>,
    entry: &TreeEntry,
    skip_worktree: bool,
) -> RepositoryResult<IndexEntry> {
    if !matches!(
        entry.mode,
        MODE_REGULAR | MODE_EXECUTABLE | MODE_SYMLINK | MODE_GITLINK
    ) {
        return Err(operation("cannot restore an unsupported HEAD file mode"));
    }
    // The worktree may hold different content: don't attach its cached stat data.
    let mut restored = IndexEntry {
        ctime_sec: 0,
        ctime_nsec: 0,
        mtime_sec: 0,
        mtime_nsec: 0,
        dev: 0,
        ino: 0,
        mode: entry.mode,
        uid: 0,
        gid: 0,
        size: 0,
        oid: entry.oid,
        flags: u16::try_from(path.len()).unwrap_or(u16::MAX).min(0x0fff),
        flags_extended: None,
        path,
        base_index_pos: 0,
    };
    restored.set_skip_worktree(skip_worktree);
    Ok(restored)
}

fn operation(message: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(message))
}

fn selection_changed(reason: &'static str) -> Report<RepositoryError> {
    Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged).attach(reason)
}
