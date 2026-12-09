use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::Path,
};

use grit_lib::{
    config::ConfigSet,
    diff::DiffStatus,
    index::{Index, sparse_checkout::SparseCheckout, worktree_path_from_index_rel},
    objects::FileMode,
    path_validate::{PathValidationKind, ProtectOptions, validate_path},
    porcelain::status::{StatusModel, UntrackedMode},
    repo::Repository,
    repo_relpath::{directory_marker_stored, display, storage_bytes, storage_string},
    worktree::ignore::IgnoreMatcher,
};
use rootcause::{Report, markers::Cloneable, prelude::ResultExt};

use super::unstage::check_sparse_index_enabled;
use crate::repository::worktree::{
    index::{
        IndexState, inside_sparse_directory, load_edit_index, sparse_directories, stage_slot,
        status_untracked_mode,
    },
    path::{self, is_below, parents},
};
use crate::repository::{
    PathScope, RepositoryError, RepositoryResult, SessionTarget,
    error::{fail, selection_changed},
};

pub(in crate::repository) struct BulkStageTargets {
    generation: u64,
    untracked_mode: UntrackedMode,
    paths: BTreeMap<Vec<u8>, Target>,
    /// Collapsed untracked directories, only ones whose children were listed at capture.
    /// Failed expansion is reported when directory is staged.
    collapsed: BTreeMap<Vec<u8>, Result<(), Report<RepositoryError, Cloneable>>>,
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

// TODO(grit): Remove once untracked walker encodes trailing slash for raw directories.
// Move text slash inside encoding before interpreting marker or its prefix.
pub(in crate::repository::worktree) fn normalize_directory_markers(paths: &mut [String]) {
    for path in paths {
        if let Some(parent) = path.strip_suffix('/') {
            *path = directory_marker_stored(parent);
        }
    }
}

impl BulkStageTargets {
    pub(in crate::repository::worktree) fn capture(
        generation: u64,
        repo: &Repository,
        model: &mut StatusModel,
        config: &ConfigSet,
        untracked_mode: UntrackedMode,
    ) -> Self {
        let mut paths = BTreeMap::new();
        for row in &model.unstaged {
            let change = if row.status == DiffStatus::Deleted {
                Change::Deletion
            } else if matches!(
                row.status,
                DiffStatus::Modified
                    | DiffStatus::TypeChanged
                    | DiffStatus::Added
                    | DiffStatus::Renamed
                    | DiffStatus::Copied
            ) {
                Change::Contents((row.new_mode != FileMode::ABSENT).then_some(row.new_mode))
            } else {
                // Conflicts are captured separately; unknown statuses are not edit targets.
                continue;
            };
            let path = storage_bytes(row.path()).into_owned();
            let index = snapshot(&model.index, &path);
            insert_target(&mut paths, path, Target::Exact { index, change });
            // Pairing hides deletion side of rename, but not of copy.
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
            let gitlink = path::is_gitlink(&model.index, &path);
            let target = repo
                .work_tree()
                .and_then(|root| path::present(root, &path, config, gitlink).ok())
                .map_or(
                    Target::Blocked("cannot verify the selected conflict leaf"),
                    |present| Target::Exact {
                        index: snapshot(&model.index, &path),
                        change: if present {
                            Change::Contents(None)
                        } else {
                            Change::Deletion
                        },
                    },
                );
            paths.insert(path, target);
        }
        let mut collapsed = BTreeMap::new();
        if untracked_mode != UntrackedMode::No {
            let mut ignores = IgnoreMatcher::from_repository(repo);
            for path in &model.untracked {
                let raw = storage_bytes(path);
                if let Some(dir) = raw.strip_suffix(b"/") {
                    if repo
                        .work_tree()
                        .is_some_and(|worktree| is_repository(worktree, dir))
                    {
                        insert_target(&mut paths, dir.to_vec(), repository_target());
                        continue;
                    }
                    let expanded = expand_directory(repo, &mut model.index, config, dir, path);
                    let result = expanded.map(|children| {
                        for child in children {
                            if let Some(nested) = child.strip_suffix(b"/") {
                                insert_target(&mut paths, nested.to_vec(), repository_target());
                                continue;
                            }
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
                    collapsed.insert(dir.to_vec(), result.map_err(Report::into_cloneable));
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
        session: &SessionTarget,
        generation: u64,
        scope: &PathScope,
    ) -> RepositoryResult<()> {
        self.apply_scope(session, generation, scope)
            .attach_with(|| scope.label().to_owned())
    }

    fn apply_scope(
        &self,
        session: &SessionTarget,
        generation: u64,
        scope: &PathScope,
    ) -> RepositoryResult<()> {
        if generation != self.generation {
            return Err(selection_changed().attach("status generation no longer matches"));
        }
        let dir = scope.directory();
        let in_scope = |path: &[u8]| dir.as_deref().is_none_or(|dir| is_below(path, dir));
        let roots: Vec<_> = self
            .collapsed
            .iter()
            .filter(|(path, _)| dir.as_deref() == Some(path.as_slice()) || in_scope(path))
            .collect();
        for (path, result) in &roots {
            if let Err(cause) = result {
                return Err(cause.clone())
                    .context(RepositoryError::Operation(
                        "cannot expand selected untracked directory",
                    ))
                    .attach(shown(path));
            }
        }
        let selected: BTreeMap<_, _> = self
            .paths
            .iter()
            .filter(|(path, _)| in_scope(path))
            .map(|(path, target)| (path.as_slice(), target))
            .collect();
        if selected.is_empty() {
            return Err(selection_changed().attach("no worktree files in the selected scope"));
        }

        let repo = session
            .open()
            .context(RepositoryError::Operation("opening bulk stage repository"))?;
        let worktree = repo
            .work_tree()
            .ok_or_else(|| fail("bulk stage requires a worktree"))?;
        let index_file = repo.index();
        let mut lock = index_file
            .begin_update()
            .context(RepositoryError::Operation("locking index for bulk stage"))?;
        let mut index = load_edit_index(index_file)?;
        let config = repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation(
                "reading bulk stage configuration",
            ))?;
        if status_untracked_mode(&config)? != self.untracked_mode {
            return Err(selection_changed().attach("the untracked file display mode changed"));
        }
        let sparse = SparseCheckout::from_config(repo.git_dir(), &config)
            .context(RepositoryError::Operation("reading sparse checkout rules"))?;
        if index.sparse_directories {
            if sparse.is_none() {
                return Err(fail(
                    "cannot preserve sparse index without sparse checkout rules",
                ));
            }
            check_sparse_index_enabled(
                &config,
                "bulk stage cannot preserve sparse directories with sparse index disabled",
            )?;
        }

        // Recheck each expanded root, but stage only children listed at capture.
        for (path, _) in roots {
            check_directory(worktree, path, &config).attach_with(|| shown(path))?;
        }
        let mut current = HashMap::new();
        let placeholders = sparse_directories(&index);
        for entry in index.entries() {
            let path = entry.path.as_slice();
            if !entry.is_sparse_directory_placeholder() && selected.contains_key(path) {
                let slots = current.entry(path).or_insert([None; 4]);
                let slot = stage_slot(slots, entry.stage()).attach_with(|| shown(path))?;
                if slot.replace(entry).is_some() {
                    return Err(selection_changed()
                        .attach("a selected index path is ambiguous")
                        .attach(shown(path)));
                }
            }
        }
        let mut ignores = IgnoreMatcher::from_repository(&repo)
            .context(RepositoryError::Operation("reading bulk stage ignores"))?;
        let mut changes = Vec::new();
        for (path, target) in selected {
            let (expected, change) = match target {
                Target::Exact { index, change } => (index, change),
                Target::Blocked(reason) => return Err(fail(reason).attach(shown(path))),
            };
            let entries = current.get(path).copied().unwrap_or([None; 4]);
            let tracked = entries.iter().any(Option::is_some);
            let [merged, base, ours, theirs] = entries;
            if merged.is_some() && [base, ours, theirs].iter().any(Option::is_some) {
                return Err(selection_changed()
                    .attach("a selected index path is both merged and unmerged")
                    .attach(shown(path)));
            }
            if inside_sparse_directory(path, &placeholders)
                || sparse
                    .as_ref()
                    .is_some_and(|sparse| !sparse.includes_index_path(path))
            {
                return Err(
                    fail("selected path is outside the sparse checkout").attach(shown(path))
                );
            }
            if &entries.map(|entry| entry.map(IndexState::from)) != expected
                || entries
                    .iter()
                    .flatten()
                    .any(|e| e.skip_worktree() || e.assume_unchanged())
            {
                return Err(selection_changed()
                    .attach("a selected index entry changed or excludes worktree checks")
                    .attach(shown(path)));
            }
            let gitlink = matches!(change, Change::Contents(Some(FileMode::GITLINK)))
                || entries
                    .iter()
                    .flatten()
                    .any(|e| e.mode == FileMode::GITLINK);
            let present =
                path::present(worktree, path, &config, gitlink).attach_with(|| shown(path))?;
            if present
                && !tracked
                && ignores
                    .is_path_ignored(&repo, Some(&index), &String::from_utf8_lossy(path), false)
                    .context(RepositoryError::Operation(
                        "checking exact bulk stage ignores",
                    ))?
            {
                return Err(selection_changed()
                    .attach("a selected untracked path is now ignored")
                    .attach(shown(path)));
            }
            match (change, present, tracked) {
                (Change::Contents(_), true, _) | (Change::Deletion, false, true) => {
                    changes.push((path, *change));
                }
                _ => {
                    return Err(selection_changed()
                        .attach("selected worktree path changed kind or presence")
                        .attach(shown(path)));
                }
            }
        }

        let mut contents = Vec::new();
        for (path, change) in changes {
            match change {
                Change::Contents(_) => contents.push(path),
                Change::Deletion => {
                    index.remove(path);
                }
            }
        }
        path::stage(&repo, &mut index, &contents)?;
        index_file
            .commit_update(&mut lock, &mut index, false)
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

/// Like `git add`, untracked repository is staged as its checked-out commit.
const fn repository_target() -> Target {
    Target::Exact {
        index: [None, None, None, None],
        change: Change::Contents(Some(FileMode::GITLINK)),
    }
}

fn is_repository(worktree: &Path, dir: &[u8]) -> bool {
    path::metadata_if_present(&worktree_path_from_index_rel(worktree, dir).join(".git"))
        .is_ok_and(|meta| meta.is_some())
}

fn capture_untracked(
    repo: &Repository,
    index: &Index,
    config: &ConfigSet,
    ignores: Option<&mut IgnoreMatcher>,
    targets: &mut BTreeMap<Vec<u8>, Target>,
    path: Vec<u8>,
) {
    // TODO(grit): Use raw path when IgnoreMatcher can distinguish non-UTF-8 names and rules.
    // Index and file edits retain original bytes.
    let target = if std::str::from_utf8(&path).is_err() {
        let check = || -> RepositoryResult<bool> {
            let worktree = repo
                .work_tree()
                .ok_or_else(|| fail("bulk stage requires a worktree"))?;
            path::present(worktree, &path, config, false)?;
            let ignores = ignores.ok_or_else(|| fail("could not load ignore rules"))?;
            ignores
                .is_path_ignored(repo, Some(index), &String::from_utf8_lossy(&path), false)
                .context(RepositoryError::Operation("checking worktree ignores"))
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
        .ok_or_else(|| fail("bulk stage requires a worktree"))?;
    check_directory(worktree, dir, config)?;
    let mut expanded = repo
        .status()
        .expand_untracked_for_staging(index, vec![marker.to_owned()], &[])
        .context(RepositoryError::Operation(
            "expanding exact untracked directory",
        ))?;
    normalize_directory_markers(&mut expanded);
    if expanded.is_empty() {
        return Err(selection_changed().attach("the collapsed directory has no visible files"));
    }
    expanded
        .iter()
        .map(|path| {
            // Nested repository keeps its trailing slash.
            let raw = storage_bytes(path);
            if !is_below(raw.strip_suffix(b"/").unwrap_or(&raw), dir) {
                return Err(
                    fail("untracked expansion escaped its selected directory").attach(shown(&raw))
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
                return Err(fail("bulk stage directory is a reparse point"));
            }
        }
        if !meta.is_dir() {
            return Err(fail("bulk stage directory is not a real directory"));
        }
        match fs::symlink_metadata(absolute.join(".git")) {
            Ok(_) => {
                return Err(fail("bulk stage refuses nested repositories").attach(shown(component)));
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

fn shown(path: &[u8]) -> String {
    display(&storage_string(path), false)
}
