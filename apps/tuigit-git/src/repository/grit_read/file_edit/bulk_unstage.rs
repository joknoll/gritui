use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
};

use grit_lib::{
    config::ConfigSet,
    diff::DiffStatus,
    index::{
        Index, IndexEntry, IndexLoadOptions, SparseIndexLoad, sparse_checkout::SparseCheckout,
    },
    objects::FileMode,
    path_validate::ProtectOptions,
    porcelain::status::StatusModel,
    repo_relpath::storage_bytes,
};
use rootcause::prelude::ResultExt;

use super::{
    FileEditTargets, FileState, RepositoryError, RepositoryResult, check_path, discover, from_head,
    is_below, operation, selection_changed,
};
use crate::repository::UnstageScope;

pub(super) struct BulkUnstageTargets {
    by_path: HashMap<Vec<u8>, StagedPath>,
}

#[derive(PartialEq, Eq)]
enum StagedPath {
    Present {
        file: FileState,
        skip_worktree: bool,
        assume_unchanged: bool,
    },
    Deleted,
    Unavailable,
}

impl From<Option<&IndexEntry>> for StagedPath {
    fn from(entry: Option<&IndexEntry>) -> Self {
        match entry {
            Some(entry) => Self::Present {
                file: FileState::from(entry),
                skip_worktree: entry.skip_worktree(),
                assume_unchanged: entry.assume_unchanged(),
            },
            None => Self::Deleted,
        }
    }
}

impl BulkUnstageTargets {
    pub(super) fn from_status(model: &StatusModel, conflicts: &HashSet<&str>) -> Self {
        let sparse = sparse_directories(&model.index);
        let mut targets = HashMap::new();
        for row in &model.staged {
            if row.status == DiffStatus::Unmerged {
                continue;
            }
            // A rename hides a staged deletion. A copy does not delete its source.
            let rename_source = if row.status == DiffStatus::Renamed {
                row.old_path.as_deref().map(|path| (path, false))
            } else {
                None
            };
            for (stored_path, present) in [(row.path(), row.status != DiffStatus::Deleted)]
                .into_iter()
                .chain(rename_source)
            {
                if conflicts.contains(stored_path) {
                    continue;
                }
                let path = storage_bytes(stored_path);
                let entry = model.index.get(&path, 0);
                let target =
                    if present == entry.is_some() && !inside_sparse_directory(&path, &sparse) {
                        StagedPath::from(entry)
                    } else {
                        StagedPath::Unavailable
                    };
                targets
                    .entry(path.into_owned())
                    .and_modify(|target| *target = StagedPath::Unavailable)
                    .or_insert(target);
            }
        }
        Self { by_path: targets }
    }
}

impl FileEditTargets {
    pub(in crate::repository) fn unstage_bulk(
        &self,
        root: &Path,
        generation: u64,
        scope: &UnstageScope,
    ) -> RepositoryResult<()> {
        self.unstage_scope(root, generation, scope)
            .attach_with(|| scope.label().to_owned())
    }

    fn unstage_scope(
        &self,
        root: &Path,
        generation: u64,
        scope: &UnstageScope,
    ) -> RepositoryResult<()> {
        if generation != self.generation {
            return Err(selection_changed("status generation no longer matches"));
        }
        let directory = match scope {
            UnstageScope::AllStaged => None,
            UnstageScope::Directory { stored_prefix } => Some(storage_bytes(stored_prefix)),
        };
        let selected: HashMap<&[u8], &StagedPath> = self
            .bulk_unstage
            .by_path
            .iter()
            .filter(|(path, _)| directory.as_deref().is_none_or(|dir| is_below(path, dir)))
            .map(|(path, expected)| (path.as_slice(), expected))
            .collect();
        if selected.is_empty() {
            return Err(selection_changed(
                "no staged Status paths in the selected scope",
            ));
        }

        let repo = discover(root).context(RepositoryError::Operation("opening file repository"))?;
        let index_file = repo.index();
        let mut lock = index_file
            .begin_update()
            .context(RepositoryError::Operation("locking index for bulk unstage"))?;
        // Reload after locking. Rows staged outside this snapshot are retained, even inside
        // the selected directory. Never expand sparse placeholders to manufacture targets.
        let mut index = index_file
            .load(
                &IndexLoadOptions::default()
                    .with_sparse(SparseIndexLoad::Preserve)
                    .without_shared_index_freshening(),
            )
            .context(RepositoryError::Operation("loading locked index"))?;
        let tree = self.checked_head_tree(&repo)?;
        let config = repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation(
                "reading file edit configuration",
            ))?;
        let placeholders = sparse_directories(&index);
        if !placeholders.is_empty() {
            check_sparse_index_enabled(&config)?;
        }
        let protect = ProtectOptions::from_config(&config);
        let sparse = SparseCheckout::from_config(repo.git_dir(), &config)
            .context(RepositoryError::Operation("reading sparse checkout rules"))?;
        let mut current = HashMap::new();
        let mut retained = BTreeSet::new();
        for entry in index.entries() {
            let path = entry.path.as_slice();
            if entry.is_sparse_directory_placeholder() {
                retained.insert(path.strip_suffix(b"/").unwrap_or(path));
            } else if selected.contains_key(path) {
                if entry.stage() != 0 || current.insert(path, entry).is_some() {
                    return Err(selection_changed(
                        "a selected index path is unmerged or ambiguous",
                    ));
                }
            } else {
                retained.insert(path);
            }
        }

        let mut replacements = Vec::new();
        for (&path, &expected) in &selected {
            if inside_sparse_directory(path, &placeholders) {
                return Err(operation(
                    "a selected path is covered by a sparse index directory",
                ));
            }
            let entry = current.get(path).copied();
            if &StagedPath::from(entry) != expected {
                return Err(selection_changed(
                    "a selected index entry changed or was not exact in Status",
                ));
            }
            check_path(path, FileMode::REGULAR, protect)?;
            let leaf = tree
                .map(|tree| repo.odb().tree_entry_at_path(tree, path))
                .transpose()
                .context(RepositoryError::Operation("looking up exact HEAD path"))?
                .flatten()
                .filter(|entry| entry.mode != FileMode::TREE);
            if let Some(leaf) = leaf {
                check_path(path, leaf.mode, protect)?;
                if collides_with_retained_path(path, &retained) {
                    return Err(operation(
                        "restoring a file would collide with an unselected index path",
                    ));
                }
                let mut replacement = from_head(path.to_vec(), &leaf)?;
                replacement.set_skip_worktree(entry.map_or_else(
                    || {
                        sparse
                            .as_ref()
                            .is_some_and(|rules| !rules.includes_index_path(path))
                    },
                    IndexEntry::skip_worktree,
                ));
                replacements.push(replacement);
            } else if entry.is_none() {
                return Err(selection_changed(
                    "there is no exact staged entry to remove",
                ));
            }
        }

        if replacements.iter().any(IndexEntry::skip_worktree) {
            index.version = index.version.max(3);
        }
        index.remove_paths_and_insert(selected.keys().copied(), replacements);
        self.checked_head_tree(&repo)?;
        index_file
            .commit_unified_update_without_hook(&mut lock, &mut index)
            .context(RepositoryError::Operation(
                "writing index after bulk unstage",
            ))
    }
}

fn check_sparse_index_enabled(config: &ConfigSet) -> RepositoryResult<()> {
    // Match the publisher's sparse flags: otherwise it can clear the existing sdir extension.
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
                "bulk unstage cannot preserve sparse directories with sparse index disabled",
            ));
        }
    }
    Ok(())
}

fn sparse_directories(index: &Index) -> HashSet<&[u8]> {
    index
        .entries()
        .iter()
        .filter(|entry| entry.is_sparse_directory_placeholder())
        .map(|entry| entry.path.strip_suffix(b"/").unwrap_or(&entry.path))
        .collect()
}

fn inside_sparse_directory(path: &[u8], directories: &HashSet<&[u8]>) -> bool {
    directories.contains(path) || parents(path).any(|parent| directories.contains(parent))
}

fn collides_with_retained_path(path: &[u8], retained: &BTreeSet<&[u8]>) -> bool {
    let mut prefix = path.to_vec();
    prefix.push(b'/');
    retained.contains(path)
        || parents(path).any(|parent| retained.contains(parent))
        || retained
            .range(prefix.as_slice()..)
            .next()
            .is_some_and(|p| p.starts_with(&prefix))
}

fn parents(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.iter()
        .enumerate()
        .filter_map(|(i, &byte)| (byte == b'/').then_some(&path[..i]))
}
