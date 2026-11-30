use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::Path,
};

use grit_lib::{
    config::ConfigSet,
    diff::DiffStatus,
    index::{
        Index, IndexEntry, IndexLoadOptions, SparseIndexLoad, sparse_checkout::SparseCheckout,
        worktree_path_from_index_rel,
    },
    objects::{FileMode, ObjectId},
    path_validate::{PathValidationKind, ProtectOptions, validate_path},
    porcelain::{
        restore::DiscardSnapshot,
        staging::stage_exact_worktree_file,
        status::{StatusModel, UntrackedMode},
    },
    repo::Repository,
    repo_relpath::{directory_marker_stored, display, storage_bytes, storage_string},
    worktree::ignore::IgnoreMatcher,
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discover, status_untracked_mode};
use crate::repository::BulkScope;

pub(in crate::repository) struct BulkStageTargets {
    generation: u64,
    untracked_mode: UntrackedMode,
    paths: BTreeMap<Vec<u8>, Target>,
    // These are the only directories whose children were enumerated at capture time.
    collapsed: BTreeMap<Vec<u8>, Result<(), String>>,
}

enum Target {
    Exact {
        index: [Option<IndexState>; 4],
        change: Change,
    },
    Blocked(&'static str),
}

#[derive(Clone, Copy)]
enum Change {
    Contents(Option<FileMode>),
    Deletion,
}

#[derive(PartialEq, Eq)]
struct IndexState {
    oid: ObjectId,
    mode: FileMode,
    skip_worktree: bool,
    assume_unchanged: bool,
    intent_to_add: bool,
}

impl From<&IndexEntry> for IndexState {
    fn from(entry: &IndexEntry) -> Self {
        Self {
            oid: entry.oid,
            mode: entry.mode,
            skip_worktree: entry.skip_worktree(),
            assume_unchanged: entry.assume_unchanged(),
            intent_to_add: entry.intent_to_add(),
        }
    }
}

// TODO(grit): Remove once the untracked walker encodes the trailing slash for raw directories.
// Move the text slash inside the encoding before interpreting the marker or its prefix.
pub(super) fn normalize_directory_markers(paths: &mut [String]) {
    for path in paths {
        if let Some(parent) = path.strip_suffix('/') {
            *path = directory_marker_stored(parent);
        }
    }
}

impl BulkStageTargets {
    pub(super) fn capture(
        generation: u64,
        repo: &Repository,
        model: &mut StatusModel,
        config: &ConfigSet,
        untracked_mode: UntrackedMode,
    ) -> Self {
        let mut paths = BTreeMap::new();
        for row in &model.unstaged {
            let change = match row.status {
                DiffStatus::Deleted => Change::Deletion,
                DiffStatus::Modified
                | DiffStatus::TypeChanged
                | DiffStatus::Added
                | DiffStatus::Renamed
                | DiffStatus::Copied => {
                    Change::Contents((row.new_mode != FileMode::ABSENT).then_some(row.new_mode))
                }
                _ => continue,
            };
            let path = storage_bytes(row.path()).into_owned();
            let index = snapshot(&model.index, &path);
            insert_target(&mut paths, path, Target::Exact { index, change });
            // Pairing hides the deletion side of a rename, but not of a copy.
            if row.status == DiffStatus::Renamed
                && let Some(old) = row.old_path.as_deref()
            {
                let path = storage_bytes(old).into_owned();
                let index = snapshot(&model.index, &path);
                insert_target(
                    &mut paths,
                    path,
                    Target::Exact {
                        index,
                        change: Change::Deletion,
                    },
                );
            }
        }
        for path in &model.conflicts {
            let path = storage_bytes(path).into_owned();
            let target = repo
                .work_tree()
                .and_then(|root| DiscardSnapshot::capture(root, &path, config).ok())
                .map_or(
                    Target::Blocked("cannot verify the selected conflict leaf"),
                    |leaf| Target::Exact {
                        index: snapshot(&model.index, &path),
                        change: if leaf.is_present() {
                            Change::Contents(None)
                        } else {
                            Change::Deletion
                        },
                    },
                );
            paths.insert(path, target);
        }
        for path in &model.skipped_clean_filter_paths {
            paths
                .entry(storage_bytes(path).into_owned())
                .or_insert(Target::Blocked(
                    "status could not verify the file's clean conversion",
                ));
        }

        let mut collapsed = BTreeMap::new();
        if untracked_mode != UntrackedMode::No {
            let mut ignores = IgnoreMatcher::from_repository(repo);
            for path in &model.untracked {
                let raw = storage_bytes(path);
                if let Some(dir) = raw.strip_suffix(b"/") {
                    let expanded = expand_directory(repo, &mut model.index, config, dir, path);
                    let result = expanded.map(|children| {
                        for child in children {
                            capture_untracked(
                                repo,
                                &model.index,
                                config,
                                ignores.as_mut().ok(),
                                &mut paths,
                                child,
                            );
                        }
                    });
                    collapsed.insert(dir.to_vec(), result.map_err(|err| err.to_string()));
                } else {
                    capture_untracked(
                        repo,
                        &model.index,
                        config,
                        ignores.as_mut().ok(),
                        &mut paths,
                        raw.into_owned(),
                    );
                }
            }
        }
        Self {
            generation,
            untracked_mode,
            paths,
            collapsed,
        }
    }

    pub(in crate::repository) fn is_collapsed(&self, path: &str) -> bool {
        self.collapsed.contains_key(storage_bytes(path).as_ref())
    }

    pub(in crate::repository) fn apply(
        &self,
        root: &Path,
        generation: u64,
        scope: &BulkScope,
    ) -> RepositoryResult<()> {
        self.apply_scope(root, generation, scope)
            .attach_with(|| scope.label().to_owned())
    }

    fn apply_scope(&self, root: &Path, generation: u64, scope: &BulkScope) -> RepositoryResult<()> {
        if generation != self.generation {
            return Err(stale("status generation no longer matches"));
        }
        let dir = match scope {
            BulkScope::All => None,
            BulkScope::Directory(path) => Some(storage_bytes(path)),
        };
        let in_scope = |path: &[u8]| dir.as_deref().is_none_or(|dir| is_below(path, dir));
        let roots: Vec<_> = self
            .collapsed
            .iter()
            .filter(|(path, _)| dir.as_deref() == Some(path.as_slice()) || in_scope(path))
            .collect();
        for (path, result) in &roots {
            if let Err(detail) = result {
                return Err(operation("cannot expand selected untracked directory")
                    .attach(detail.clone())
                    .attach(shown(path)));
            }
        }
        let selected: BTreeMap<_, _> = self
            .paths
            .iter()
            .filter(|(path, _)| in_scope(path))
            .map(|(path, target)| (path.as_slice(), target))
            .collect();
        if selected.is_empty() {
            return Err(stale("no worktree files in the selected scope"));
        }

        let repo =
            discover(root).context(RepositoryError::Operation("opening bulk stage repository"))?;
        let worktree = repo
            .work_tree()
            .ok_or_else(|| operation("bulk stage requires a worktree"))?;
        let index_file = repo.index();
        let mut lock = index_file
            .begin_update()
            .context(RepositoryError::Operation("locking index for bulk stage"))?;
        let mut index = index_file
            .load(
                &IndexLoadOptions::default()
                    .with_sparse(SparseIndexLoad::Preserve)
                    .without_shared_index_freshening(),
            )
            .context(RepositoryError::Operation("loading locked index"))?;
        let config = repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation(
                "reading bulk stage configuration",
            ))?;
        if status_untracked_mode(&config)? != self.untracked_mode {
            return Err(stale("the untracked file display mode changed"));
        }
        let sparse = SparseCheckout::from_config(repo.git_dir(), &config)
            .context(RepositoryError::Operation("reading sparse checkout rules"))?;
        if index.sparse_directories {
            if sparse.is_none() {
                return Err(operation(
                    "cannot preserve sparse index without sparse checkout rules",
                ));
            }
            // Match the publisher's sparse flags so it cannot clear the existing sdir extension.
            for key in ["core.sparseCheckout", "index.sparse"] {
                if config
                    .get(key)
                    .context(RepositoryError::Operation(
                        "reading sparse-index configuration",
                    ))?
                    .as_deref()
                    != Some("true")
                {
                    return Err(operation(
                        "bulk stage cannot preserve sparse directories with sparse index disabled",
                    ));
                }
            }
        }

        // The roots constrain expansion, not staging. Do not discover new children at mutation time.
        for (path, _) in roots {
            check_directory(worktree, path, &config).attach_with(|| shown(path))?;
        }
        let mut current = HashMap::new();
        let mut placeholders = HashSet::new();
        for entry in index.entries() {
            let path = entry.path.as_slice();
            if entry.is_sparse_directory_placeholder() {
                placeholders.insert(path.strip_suffix(b"/").unwrap_or(path));
            } else if selected.contains_key(path) {
                let slots = current.entry(path).or_insert([None; 4]);
                if slots[usize::from(entry.stage())].replace(entry).is_some() {
                    return Err(stale("a selected index path is ambiguous").attach(shown(path)));
                }
            }
        }
        let mut ignores = IgnoreMatcher::from_repository(&repo)
            .context(RepositoryError::Operation("reading bulk stage ignores"))?;
        let mut changes = Vec::new();
        for (path, target) in selected {
            let (expected, change) = match target {
                Target::Exact { index, change } => (index, change),
                Target::Blocked(reason) => return Err(operation(reason).attach(shown(path))),
            };
            let entries = current.get(path).copied().unwrap_or([None; 4]);
            let tracked = entries.iter().any(Option::is_some);
            let unmerged = entries[1..].iter().any(Option::is_some);
            if entries[0].is_some() && unmerged {
                return Err(
                    stale("a selected index path is both merged and unmerged").attach(shown(path))
                );
            }
            if placeholders.contains(path)
                || parents(path).any(|p| placeholders.contains(p))
                || sparse
                    .as_ref()
                    .is_some_and(|sparse| !sparse.includes_index_path(path))
            {
                return Err(
                    operation("selected path is outside the sparse checkout").attach(shown(path))
                );
            }
            if &entries.map(|entry| entry.map(IndexState::from)) != expected
                || entries
                    .iter()
                    .flatten()
                    .any(|e| e.skip_worktree() || e.assume_unchanged())
            {
                return Err(
                    stale("a selected index entry changed or excludes worktree checks")
                        .attach(shown(path)),
                );
            }
            if matches!(change, Change::Contents(Some(FileMode::GITLINK)))
                || entries
                    .iter()
                    .flatten()
                    .any(|e| e.mode == FileMode::GITLINK)
            {
                return Err(
                    operation("bulk stage refuses nested repositories and gitlinks")
                        .attach(shown(path)),
                );
            }
            let present = DiscardSnapshot::capture(worktree, path, &config)
                .context(RepositoryError::Operation(
                    "checking exact worktree leaf for bulk stage",
                ))
                .attach_with(|| shown(path))?
                .is_present();
            if present
                && !tracked
                && ignores
                    .is_exact_untracked_leaf_ignored(&repo, &index, path)
                    .context(RepositoryError::Operation(
                        "checking exact bulk stage ignores",
                    ))?
            {
                return Err(stale("a selected untracked path is now ignored").attach(shown(path)));
            }
            match (change, present, tracked) {
                (Change::Contents(_), true, _) | (Change::Deletion, false, true) => {
                    changes.push((path, *change));
                }
                _ => {
                    return Err(stale("selected worktree path changed kind or presence")
                        .attach(shown(path)));
                }
            }
        }

        for (path, change) in changes {
            match change {
                Change::Contents(mode) => stage_exact_worktree_file(&repo, &mut index, path, mode)
                    .context(RepositoryError::Operation(
                        "staging exact bulk file contents",
                    ))
                    .attach_with(|| shown(path))?,
                Change::Deletion => {
                    index.remove(path);
                }
            }
        }
        index_file
            .commit_unified_update_without_hook(&mut lock, &mut index)
            .context(RepositoryError::Operation("writing index after bulk stage"))
    }
}

fn snapshot(index: &Index, path: &[u8]) -> [Option<IndexState>; 4] {
    [0, 1, 2, 3].map(|stage| index.get(path, stage).map(IndexState::from))
}

fn insert_target(paths: &mut BTreeMap<Vec<u8>, Target>, path: Vec<u8>, target: Target) {
    paths
        .entry(path)
        .and_modify(|entry| {
            *entry = Target::Blocked("status contains competing targets for this path");
        })
        .or_insert(target);
}

fn capture_untracked(
    repo: &Repository,
    index: &Index,
    config: &ConfigSet,
    ignores: Option<&mut IgnoreMatcher>,
    targets: &mut BTreeMap<Vec<u8>, Target>,
    path: Vec<u8>,
) {
    // Status can match ignore rules through a lossy spelling. Consult the raw
    // path for such rows, including ignore files inside a non-UTF-8 directory.
    let target = if std::str::from_utf8(&path).is_err() {
        let check = || -> grit_lib::error::Result<bool> {
            let worktree = repo
                .work_tree()
                .ok_or(grit_lib::repo::RepositoryError::RequiresWorkTree)?;
            DiscardSnapshot::capture(worktree, &path, config)?;
            let ignores = ignores.ok_or_else(|| io::Error::other("could not load ignore rules"))?;
            ignores.is_exact_untracked_leaf_ignored(repo, index, &path)
        };
        match check() {
            Ok(true) => return,
            Ok(false) => Target::Exact {
                index: [None, None, None, None],
                change: Change::Contents(None),
            },
            Err(_) => Target::Blocked("cannot verify the selected raw worktree path"),
        }
    } else {
        Target::Exact {
            index: [None, None, None, None],
            change: Change::Contents(None),
        }
    };
    insert_target(targets, path, target);
}

fn expand_directory(
    repo: &Repository,
    index: &mut Index,
    config: &ConfigSet,
    dir: &[u8],
    marker: &str,
) -> RepositoryResult<Vec<Vec<u8>>> {
    let worktree = repo
        .work_tree()
        .ok_or_else(|| operation("bulk stage requires a worktree"))?;
    check_directory(worktree, dir, config)?;
    let mut expanded = repo
        .status()
        .expand_untracked_for_staging(index, vec![marker.to_owned()], &[])
        .context(RepositoryError::Operation(
            "expanding exact untracked directory",
        ))?;
    normalize_directory_markers(&mut expanded);
    if expanded.is_empty() {
        return Err(stale("the collapsed directory has no visible files"));
    }
    expanded
        .iter()
        .map(|path| {
            let raw = storage_bytes(path);
            if raw.ends_with(b"/") {
                return Err(operation("bulk stage refuses nested repositories").attach(shown(&raw)));
            }
            if !is_below(&raw, dir) {
                return Err(
                    operation("untracked expansion escaped its selected directory")
                        .attach(shown(&raw)),
                );
            }
            Ok(raw.into_owned())
        })
        .collect()
}

fn check_directory(worktree: &Path, dir: &[u8], config: &ConfigSet) -> RepositoryResult<()> {
    let protect = ProtectOptions::from_config(config);
    #[cfg(windows)]
    let protect = ProtectOptions {
        protect_ntfs: true,
        ..protect
    };
    validate_path(
        dir,
        FileMode::REGULAR,
        protect,
        PathValidationKind::Worktree,
    )
    .context(RepositoryError::Operation(
        "validating exact bulk stage directory",
    ))?;
    #[cfg(not(unix))]
    std::str::from_utf8(dir).context(RepositoryError::Operation(
        "cannot probe a non-UTF-8 worktree directory",
    ))?;
    for component in parents(dir).chain([dir]) {
        let absolute = worktree_path_from_index_rel(worktree, component);
        let meta = fs::symlink_metadata(&absolute)
            .context(RepositoryError::Operation("checking bulk stage directory"))?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(operation("bulk stage directory is a reparse point"));
            }
        }
        if !meta.is_dir() {
            return Err(operation("bulk stage directory is not a real directory"));
        }
        match fs::symlink_metadata(absolute.join(".git")) {
            Ok(_) => {
                return Err(
                    operation("bulk stage refuses nested repositories").attach(shown(component))
                );
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => {
                return Err(err).context(RepositoryError::Operation(
                    "checking for a nested repository",
                ));
            }
        }
    }
    Ok(())
}

fn parents(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.iter()
        .enumerate()
        .filter_map(|(i, &byte)| (byte == b'/').then_some(&path[..i]))
}

fn is_below(path: &[u8], dir: &[u8]) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|tail| tail.starts_with(b"/"))
}

fn shown(path: &[u8]) -> String {
    display(&storage_string(path), false)
}

fn operation(message: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(message))
}

fn stale(reason: &'static str) -> Report<RepositoryError> {
    Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged).attach(reason)
}
