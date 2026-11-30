//! Single-revert preparation and revert-specific sequence helpers.
//!
//! Single-commit revert replay (three-way merge with swapped sides, checkout,
//! commit, and ref update) is implemented in [`crate::porcelain::replay`]
//! ([`crate::porcelain::replay::ReplayDirection::Revert`]). Shared merge-strategy helpers live in
//! [`crate::porcelain::cherry_pick`]; range revert ordering and the default
//! revert message template live here.
//!
//! # What this module owns
//!
//! - [`commits_to_revert`] — expand revert revision arguments into the commits
//!   to revert, in the order they are applied.
//! - [`revision_range_apply_order`] — order the commits of a revert revision set
//!   (`<include> --not <exclude>`) tip-first, the order `git revert` replays a
//!   range in.
//! - `merge_commit_message_for_revert` — build the `Revert "..."` /
//!   `Reapply "..."` subject and the `This reverts commit ...` body for the
//!   revert commit message (plain or `--reference` form).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::diff::diff_trees;
use crate::index::{Index, IndexEntry, IndexLock, IndexParseContext};

use crate::commit_pretty::format_reference_line;
use crate::error::{Error, Result};
use crate::lockfile::{LockFile, LockWait};
use crate::merge_file::ConflictStyle;
use crate::merge_trees::{
    materialized_merge_result_tree, merge_trees_three_way, DirectoryRenameMode,
    TheirsConflictLabel, TreeMergeConflictPresentation, TreeMergeOutput,
};
use crate::objects::{CommitData, FileMode, ObjectId, ObjectKind};
use crate::operation::{conflicts_from_tree_merge, tree_merge_has_conflicts, Conflict};
use crate::porcelain::checkout::smudge_bytes_for_worktree_path;
use crate::porcelain::merge_error::MergeError;
use crate::porcelain::status::StatusOptions;
use crate::progress::{poll_cancel, CancelToken, ProgressSink};
use crate::refs::store::{Expected, PreparedRefTransaction, RefName, RefTransaction, RefUpdate};
use crate::repo::{Repository, RepositoryError};
use crate::repo_relpath::{storage_bytes, storage_string};
use crate::rev_list::{resolve_revision_specs_to_commits, rev_list, OrderingMode, RevListOptions};
use crate::rev_parse::resolve_revision_as_commit;
use crate::revwalk::parse_rev_walk_tokens;
use crate::state::{detect_in_progress, resolve_head_for_repository, HeadState};
use crate::worktree::WorktreeError;
use crate::worktree_rules::WorktreeRules;
use crate::write_tree::{write_tree_update_index, WriteTreeFlags};

mod worktree;
use worktree::{apply_files, disk_file, DiskFile, WriteFile};

/// Outcome of preparing a single revert, without committing it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PrepareRevertOutcome {
    /// The inverse is staged (possibly empty) and ready for the commit editor.
    Prepared {
        /// Default editor message, without a trailing newline.
        message: String,
    },
    /// The index has conflict stages. Resolve and stage the paths before committing.
    Conflicts {
        /// Conflicted paths and kinds.
        conflicts: Vec<Conflict>,
    },
}

pub(crate) fn prepare_revert(
    repo: &Repository,
    oid: ObjectId,
    expected_head: &HeadState,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<(PreparedRevert, PrepareRevertOutcome)> {
    let root = repo.work_tree().ok_or(RepositoryError::RequiresWorkTree)?;
    let git_dir = repo.git_dir();
    let _markers_lock = lock_markers(git_dir)?;
    let mut index_lock = repo.lock_index()?;
    ensure_no_revert_blocker(git_dir, false)?;
    check_head(repo, expected_head)?;
    let config = repo.config().snapshot()?;
    if config.ignore_case() || config.bool_with_default("core.sparseCheckout", false) {
        return Err(refuse(
            "revert requires a case-sensitive, non-sparse worktree",
        ));
    }
    // Unlike replay's tracked-only guard, the editor also refuses unrelated untracked files.
    let status = repo.status().run(
        &StatusOptions::default()
            .with_ahead_behind(false)
            .with_write_index(false),
        progress,
        cancel,
    )?;
    if !status.is_clean() {
        return Err(refuse(
            "revert requires a clean index and worktree (including untracked files)",
        ));
    }

    let source = repo.odb().read_commit(&oid)?;
    let parent_tree = match source.parents.as_slice() {
        [] => repo.odb().empty_tree_oid()?,
        [parent] => repo.odb().commit_tree(parent)?,
        _ => return Err(MergeError::MergeCommit { oid }.into()),
    };
    let head_oid = *expected_head
        .oid()
        .ok_or_else(|| refuse("revert requires an existing HEAD"))?;
    let head_tree = repo.odb().commit_tree(&head_oid)?;
    let mut index = read_index(repo)?;
    if index
        .entries()
        .iter()
        .any(|e| e.skip_worktree() || e.intent_to_add())
        || index_tree(repo, &mut index)? != head_tree
    {
        return Err(refuse("revert requires an index matching HEAD"));
    }
    let subject = revert_subject(
        source
            .raw_message
            .as_deref()
            .unwrap_or(source.message.as_bytes()),
    );
    let hex = oid.to_hex();
    let theirs = format!(
        "parent of {}... {}",
        &hex[..7],
        String::from_utf8_lossy(&subject)
    );
    let style_setting = config.value("merge.conflictStyle");
    let style = match style_setting.as_deref() {
        None | Some("merge") => ConflictStyle::Merge,
        Some("diff3") => ConflictStyle::Diff3,
        Some("zdiff3") => ConflictStyle::ZealousDiff3,
        Some(value) => {
            return Err(WorktreeError::Path {
                detail: format!("unknown style '{value}' given for 'merge.conflictStyle'"),
            }
            .into());
        }
    };
    let presentation = TreeMergeConflictPresentation::default()
        .with_label_theirs(TheirsConflictLabel::Fixed(&theirs))
        .with_label_base("ancestor")
        .with_style(style)
        .with_df_directory_ours_commit(Some(head_oid))
        .with_df_directory_theirs_commit(source.parents.first().copied());
    let merged = merge_trees_three_way(
        repo,
        source.tree,
        head_tree,
        parent_tree,
        Default::default(),
        Default::default(),
        Some("myers"),
        presentation,
        DirectoryRenameMode::Off,
    )?;
    let conflicted = tree_merge_has_conflicts(&merged);
    let materialized = materialized_merge_result_tree(repo.odb(), &merged)?;
    let mut paths = changed_paths(repo, head_tree, materialized)?;
    paths.extend(merged.conflict_content.keys().cloned());
    paths.extend(
        merged
            .index
            .entries()
            .iter()
            .filter(|e| e.stage() != 0)
            .map(|e| e.path.clone()),
    );

    let mut owned_paths = BTreeMap::new();
    let mut writes = BTreeMap::new();
    let rules = WorktreeRules::from_repository(repo, &index)?;
    for path in paths {
        poll_cancel(progress, cancel)?;
        let rel = storage_string(&path);
        super::staging::validate_exact_path(&path, &rel, FileMode::REGULAR, &config)?;
        #[cfg(not(unix))]
        if std::str::from_utf8(&path).is_err() {
            return Err(path_refusal(
                &rel,
                "cannot safely write a non-UTF-8 worktree path",
            ));
        }
        let base = regular_tree_entry(repo, head_tree, &path)?;
        let target = regular_tree_entry(repo, materialized, &path)?;
        let before = disk_file(repo, root, &rel)?;
        if before.as_ref().map(|file| (file.oid, file.mode)) != base
            || index
                .get(&path, 0)
                .is_some_and(IndexEntry::assume_unchanged)
        {
            return Err(path_refusal(
                &rel,
                "local or ignored contents would be overwritten",
            ));
        }
        let output = if let Some((oid, mode)) = target {
            let object = repo.odb().read(&oid)?;
            if object.kind != ObjectKind::Blob {
                return Err(path_refusal(&rel, "expected a regular blob"));
            }
            let bytes =
                smudge_bytes_for_worktree_path(repo, &rules, &rel, mode, &object.data, &oid)?;
            Some(WriteFile {
                bytes,
                mode,
                permissions: before.as_ref().map(|file| file.permissions_for(mode)),
            })
        } else {
            None
        };
        writes.insert(rel, (before.clone(), output));
        owned_paths.insert(
            path.clone(),
            RevertPath {
                before,
                materialized: target.is_some(),
                resolve_undo: index
                    .resolve_undo
                    .as_ref()
                    .and_then(|records| records.get(&path))
                    .cloned(),
            },
        );
    }
    // Only the operation's rows change. In particular, keep the index's other flags and stat data.
    let replacements: Vec<_> = merged
        .index
        .entries()
        .iter()
        .filter(|entry| owned_paths.contains_key(&entry.path))
        .cloned()
        .collect();
    index.remove_paths_and_insert(owned_paths.keys().map(Vec::as_slice), replacements);
    let body = format!("This reverts commit {hex}.");
    let message = format!("Revert \"{}\"\n\n{body}", String::from_utf8_lossy(&subject));
    let disk_message = revert_disk_message(&subject, &body, &merged);
    let store = repo.ref_store_without_transaction_hooks();
    let _head_lock = lock_head(&store, expected_head)?;
    ensure_no_revert_blocker(git_dir, false)?;
    let markers = Markers::install(git_dir, &hex, &disk_message)?;
    let prepared = PreparedRevert {
        git_dir: git_dir.to_owned(),
        root: root.to_owned(),
        head: expected_head.clone(),
        head_tree,
        markers,
        paths: owned_paths,
        message: message.clone(),
    };
    let checkout = apply_files(repo, root, writes, progress, cancel, || {
        prepared.validate(repo)?;
        if prepared.paths.is_empty() {
            return Ok(());
        }
        write_index(repo, &mut index_lock, &mut index)
    });
    if let Err(error) = checkout {
        if !matches!(
            error,
            Error::Worktree(WorktreeError::CheckoutRollbackIncomplete { .. })
        ) {
            prepared.markers.clear(git_dir)?;
        }
        return Err(error);
    }
    let outcome = if conflicted {
        PrepareRevertOutcome::Conflicts {
            conflicts: conflicts_from_tree_merge(&merged),
        }
    } else {
        PrepareRevertOutcome::Prepared { message }
    };
    Ok((prepared, outcome))
}

/// The single revert prepared by this caller, bound to its worktree, HEAD and marker files.
#[derive(Debug)]
pub struct PreparedRevert {
    git_dir: PathBuf,
    root: PathBuf,
    head: HeadState,
    head_tree: ObjectId,
    markers: Markers,
    paths: BTreeMap<Vec<u8>, RevertPath>,
    message: String,
}

#[derive(Debug)]
struct RevertPath {
    before: Option<DiskFile>,
    materialized: bool,
    resolve_undo: Option<crate::resolve_undo::ResolveUndoRecord>,
}

/// The exact staged tree approved by an editor for a prepared revert.
pub struct RevertCommit<'a> {
    pub(crate) operation: &'a PreparedRevert,
    pub(crate) tree: ObjectId,
}

impl PreparedRevert {
    /// Check that the selected worktree, HEAD, and operation markers still match.
    pub fn validate(&self, repo: &Repository) -> Result<()> {
        self.validate_head(repo, &resolve_head_for_repository(repo)?)
    }

    pub(crate) fn validate_head(&self, repo: &Repository, head: &HeadState) -> Result<()> {
        if repo.git_dir() != self.git_dir || repo.work_tree() != Some(self.root.as_path()) {
            return Err(refuse("revert belongs to a different worktree"));
        }
        if head != &self.head {
            return Err(refuse("HEAD changed since revert approval"));
        }
        ensure_no_revert_blocker(&self.git_dir, true)?;
        self.markers.verify(&self.git_dir)
    }

    /// Default editor message for this revert (without the conflict list).
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Read the staged tree, refusing remaining conflicts or any unrelated staged changes.
    pub fn staged_tree(&self, repo: &Repository) -> Result<ObjectId> {
        self.validate(repo)?;
        self.checked_tree(repo, &mut read_index(repo)?)
    }

    /// Require the staged tree to match the one seen when the editor opened.
    pub fn commit_expectation(&self, tree: ObjectId) -> RevertCommit<'_> {
        RevertCommit {
            operation: self,
            tree,
        }
    }

    pub(crate) fn checked_tree(&self, repo: &Repository, index: &mut Index) -> Result<ObjectId> {
        if index.has_unmerged_entries() {
            return Err(refuse(
                "resolve and stage all revert conflicts before continuing",
            ));
        }
        if index.entries().iter().any(IndexEntry::intent_to_add) {
            return Err(refuse(
                "finish or unstage intent-to-add entries before continuing",
            ));
        }
        let tree = index_tree(repo, index)?;
        for path in changed_paths(repo, self.head_tree, tree)? {
            if !self.paths.contains_key(&path) {
                return Err(path_refusal(
                    &storage_string(&path),
                    "unstage unrelated changes before continuing",
                ));
            }
            regular_tree_entry(repo, tree, &path)?;
        }
        Ok(tree)
    }

    pub(crate) fn verify_tree(
        &self,
        repo: &Repository,
        index: &mut Index,
        expected: ObjectId,
    ) -> Result<()> {
        if self.checked_tree(repo, index)? != expected {
            return Err(refuse(
                "staged revert changed; close and reopen the editor to review it",
            ));
        }
        Ok(())
    }

    pub(crate) fn clear_markers(&self) -> Result<()> {
        ensure_no_revert_blocker(&self.git_dir, true)?;
        self.markers.clear(&self.git_dir)
    }

    /// Capture the affected worktree files and index rows for explicit abort approval.
    pub fn preview_abort(&self, repo: &Repository) -> Result<RevertAbort> {
        self.validate(repo)?;
        self.abort_snapshot(repo, &read_index(repo)?)
    }

    fn abort_snapshot(&self, repo: &Repository, index: &Index) -> Result<RevertAbort> {
        let mut files = BTreeMap::new();
        for (path, owned) in &self.paths {
            let rel = storage_string(path);
            let current = disk_file(repo, &self.root, &rel)?;
            // Do not discard later untracked obstructions, including ignored ones.
            if current.is_some()
                && (!owned.materialized
                    || !(0..=3).any(|stage| index.get(path, stage).is_some()))
            {
                return Err(path_refusal(
                    &rel,
                    "a later file obstructs abort; move it out of the way",
                ));
            }
            files.insert(rel, current);
        }
        let mut entries = Vec::new();
        for e in index.entries() {
            if self.paths.contains_key(&e.path) {
                if !regular_mode(e.mode)
                    || e.skip_worktree()
                    || e.assume_unchanged()
                    || e.intent_to_add()
                {
                    return Err(path_refusal(
                        &storage_string(&e.path),
                        "unsupported index entry for abort",
                    ));
                }
                entries.push((e.path.clone(), e.stage(), e.mode, e.oid));
            } else if e
                .path
                .iter()
                .enumerate()
                .any(|(i, b)| *b == b'/' && self.paths.contains_key(&e.path[..i]))
            {
                return Err(path_refusal(
                    &storage_string(&e.path),
                    "a later staged path obstructs abort",
                ));
            }
        }
        for path in self.paths.keys() {
            if path.iter().enumerate().any(|(i, b)| {
                *b == b'/' && (0..=3).any(|stage| index.get(&path[..i], stage).is_some())
            }) {
                return Err(path_refusal(
                    &storage_string(path),
                    "a later staged parent obstructs abort",
                ));
            }
        }
        let resolve_undo = index
            .resolve_undo
            .iter()
            .flat_map(|records| records.iter())
            .filter(|(path, _)| self.paths.contains_key(*path))
            .map(|(path, record)| (path.clone(), record.clone()))
            .collect();
        Ok(RevertAbort {
            files,
            entries,
            resolve_undo,
            markers: self.markers.clone(),
        })
    }

    /// Restore only the approved revert paths. Other paths and staged rows are not changed.
    /// An error in the returned option means the abort took effect but marker cleanup failed.
    pub fn abort(
        &self,
        repo: &Repository,
        approved: RevertAbort,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<Option<Error>> {
        let _markers_lock = lock_markers(repo.git_dir())?;
        let mut index_lock = repo.lock_index()?;
        self.validate(repo)?;
        let store = repo.ref_store_without_transaction_hooks();
        let _head_lock = lock_head(&store, &self.head)?;
        let mut index = read_index(repo)?;
        if self.abort_snapshot(repo, &index)? != approved {
            return Err(refuse(
                "revert paths changed after abort preview; confirm again",
            ));
        }
        let mut writes = BTreeMap::new();
        let mut replacements = Vec::new();
        for (path, original) in &self.paths {
            let rel = storage_string(path);
            let current = approved.files[&rel].clone();
            let restore = if let Some(before) = &original.before {
                replacements.push(IndexEntry::new(path.clone(), before.oid, before.mode));
                if current.as_ref() == Some(before) {
                    continue;
                }
                let blob = repo.odb().read(&before.oid)?;
                Some(WriteFile {
                    bytes: blob.data.to_vec(),
                    mode: before.mode,
                    permissions: Some(before.permissions.clone()),
                })
            } else {
                if current.is_none() {
                    continue;
                }
                None
            };
            writes.insert(rel, (current, restore));
        }
        index.remove_paths_and_insert(self.paths.keys().map(Vec::as_slice), replacements);
        for (path, original) in &self.paths {
            index.take_resolve_undo_record(path);
            if let Some(record) = original.resolve_undo.clone() {
                index
                    .resolve_undo
                    .get_or_insert_with(BTreeMap::new)
                    .insert(path.clone(), record);
            }
        }
        apply_files(repo, &self.root, writes, progress, cancel, || {
            self.validate(repo)?;
            if self.paths.is_empty() {
                return Ok(());
            }
            write_index(repo, &mut index_lock, &mut index)
        })?;
        Ok(self.clear_markers().err())
    }
}

/// An abort preview valid only while these affected files and index rows match.
#[derive(PartialEq, Eq)]
pub struct RevertAbort {
    files: BTreeMap<String, Option<DiskFile>>,
    entries: Vec<(Vec<u8>, u8, FileMode, ObjectId)>,
    resolve_undo: BTreeMap<Vec<u8>, crate::resolve_undo::ResolveUndoRecord>,
    markers: Markers,
}

impl RevertAbort {
    /// Paths that can be restored or removed by the approved abort.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }
}

fn regular_mode(mode: FileMode) -> bool {
    matches!(mode, FileMode::REGULAR | FileMode::EXECUTABLE)
}

fn regular_tree_entry(
    repo: &Repository,
    tree: ObjectId,
    path: &[u8],
) -> Result<Option<(ObjectId, FileMode)>> {
    repo.odb()
        .tree_entry_at_path(&tree, path)?
        .map(|e| {
            if !regular_mode(e.mode) {
                return Err(path_refusal(
                    &storage_string(path),
                    "revert only supports regular files, without file/directory replacements",
                ));
            }
            Ok((e.oid, e.mode))
        })
        .transpose()
}

fn read_index(repo: &Repository) -> Result<Index> {
    repo.load_index_at_preserving_sparse_with_freshening(
        &repo.index_path_for_env()?,
        IndexParseContext::from_policy(repo.thread_policy()),
        false,
    )
}

fn write_index(repo: &Repository, lock: &mut IndexLock, index: &mut Index) -> Result<()> {
    // Keep the old split base and resolve-undo records intact if publication fails.
    repo.odb().flush_for_publish()?;
    repo.flush_unified_index_update(lock, index)?;
    lock.commit_replace_index()
}

fn index_tree(repo: &Repository, index: &mut Index) -> Result<ObjectId> {
    write_tree_update_index(repo.odb(), index, "", WriteTreeFlags::silent())
}

fn changed_paths(repo: &Repository, from: ObjectId, to: ObjectId) -> Result<BTreeSet<Vec<u8>>> {
    Ok(diff_trees(repo.odb(), Some(&from), Some(&to), "")?
        .into_iter()
        .flat_map(|entry| entry.old_path.into_iter().chain(entry.new_path))
        .map(|path| storage_bytes(&path).into_owned())
        .collect())
}

// Keep HEAD and its branch tip stable through worktree/index publication. This is a
// verification-only transaction: dropping it releases the locks without refs or reflog writes.
fn lock_head<'a>(
    store: &'a dyn crate::refs::store::RefStore,
    head: &HeadState,
) -> Result<Box<dyn PreparedRefTransaction + Send + 'a>> {
    let name = RefName::from_trusted("HEAD");
    let txn = match head {
        HeadState::Branch {
            refname,
            oid: Some(oid),
            ..
        } => {
            let branch = RefName::from_trusted(refname);
            RefTransaction::new()
                .update(RefUpdate::verify_raw(
                    name,
                    Expected::Symref(branch.clone()),
                ))?
                .update(RefUpdate::verify_raw(branch, Expected::Oid(*oid)))?
        }
        HeadState::Detached { oid } => {
            RefTransaction::new().update(RefUpdate::verify_raw(name, Expected::Oid(*oid)))?
        }
        _ => return Err(refuse("revert requires an existing HEAD")),
    };
    Ok(store.prepare_for(txn, LockWait::Immediately)?)
}

fn check_head(repo: &Repository, expected: &HeadState) -> Result<()> {
    if &resolve_head_for_repository(repo)? != expected {
        return Err(refuse(
            "HEAD changed since revert approval; revert was not applied",
        ));
    }
    Ok(())
}

fn refuse(detail: &str) -> Error {
    WorktreeError::Path {
        detail: detail.into(),
    }
    .into()
}

fn path_refusal(path: &str, detail: &str) -> Error {
    refuse(&format!(
        "{detail}: {}",
        crate::repo_relpath::display(path, true)
    ))
}

fn missing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn lock_markers(git_dir: &Path) -> Result<[LockFile; 2]> {
    Ok([
        LockFile::acquire(&git_dir.join("REVERT_HEAD.lock"), LockWait::Immediately)?,
        LockFile::acquire(&git_dir.join("MERGE_MSG.lock"), LockWait::Immediately)?,
    ])
}

/// Refuse to open or submit an ordinary edited commit when a revert or sequencer owns HEAD.
pub fn guard_plain_edited_commit(repo: &Repository) -> Result<()> {
    let git_dir = repo.git_dir();
    if !missing(&git_dir.join("REVERT_HEAD"))? || !missing(&git_dir.join("sequencer"))? {
        return Err(refuse(
            "finish the active revert or sequencer operation before committing",
        ));
    }
    Ok(())
}

fn ensure_no_revert_blocker(git_dir: &Path, expecting_revert: bool) -> Result<()> {
    use crate::state::InProgressOperation;
    if let Some(operation) = detect_in_progress(git_dir)
        .into_iter()
        .find(|op| !expecting_revert || *op != InProgressOperation::Revert)
    {
        return Err(MergeError::OperationInProgress(operation).into());
    }
    for name in [
        "sequencer",
        "MERGE_HEAD",
        "MERGE_AUTOSTASH",
        "AUTO_MERGE",
        "SQUASH_MSG",
        "CHERRY_PICK_HEAD",
        "rebase-apply",
        "rebase-merge",
    ] {
        if !missing(&git_dir.join(name))? {
            return Err(refuse("another operation or its markers already exist"));
        }
    }
    if !expecting_revert
        && (!missing(&git_dir.join("REVERT_HEAD"))? || !missing(&git_dir.join("MERGE_MSG"))?)
    {
        return Err(refuse("revert would overwrite existing operation markers"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Marker {
    bytes: Vec<u8>,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Marker {
    fn read(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err(refuse("revert marker is not a regular file"));
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let bytes = fs::read(path)?;
        if !super::staging::same_worktree_metadata(&meta, &fs::symlink_metadata(path)?) {
            return Err(refuse("revert marker changed while reading it"));
        }
        Ok(Self {
            bytes,
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        })
    }

    fn install(git_dir: &Path, name: &str, bytes: &[u8]) -> Result<Self> {
        let mut temp = tempfile::NamedTempFile::new_in(git_dir)?;
        temp.write_all(bytes)?;
        let path = git_dir.join(name);
        temp.persist_noclobber(&path).map_err(|e| e.error)?;
        Self::read(&path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Markers {
    head: Marker,
    message: Marker,
}

impl Markers {
    fn install(git_dir: &Path, hex: &str, message: &[u8]) -> Result<Self> {
        let msg = Marker::install(git_dir, "MERGE_MSG", message)?;
        match Marker::install(git_dir, "REVERT_HEAD", format!("{hex}\n").as_bytes()) {
            Ok(head) => Ok(Self { head, message: msg }),
            Err(error) => {
                let path = git_dir.join("MERGE_MSG");
                if Marker::read(&path).is_ok_and(|mark| mark == msg) {
                    fs::remove_file(path)?;
                }
                Err(error)
            }
        }
    }

    fn verify(&self, git_dir: &Path) -> Result<()> {
        if !Marker::read(&git_dir.join("REVERT_HEAD")).is_ok_and(|marker| marker == self.head)
            || !Marker::read(&git_dir.join("MERGE_MSG")).is_ok_and(|marker| marker == self.message)
        {
            return Err(refuse("revert marker identity changed or disappeared"));
        }
        Ok(())
    }

    fn clear(&self, git_dir: &Path) -> Result<()> {
        self.verify(git_dir)?;
        fs::remove_file(git_dir.join("MERGE_MSG"))?;
        let head = git_dir.join("REVERT_HEAD");
        if Marker::read(&head)? != self.head {
            return Err(refuse("REVERT_HEAD changed during cleanup"));
        }
        fs::remove_file(head)?;
        Ok(())
    }
}

fn revert_disk_message(subject: &[u8], body: &str, merged: &TreeMergeOutput) -> Vec<u8> {
    let mut message = b"Revert \"".to_vec();
    message.extend_from_slice(subject);
    message.extend_from_slice(b"\"\n\n");
    message.extend_from_slice(body.as_bytes());
    message.push(b'\n');
    let mut previous = None;
    for entry in merged
        .index
        .entries()
        .iter()
        .filter(|entry| entry.stage() != 0)
    {
        let path = entry.path.as_slice();
        if previous == Some(path) {
            continue;
        }
        if previous.is_none() {
            message.extend_from_slice(b"\n#Conflicts:\n");
        }
        message.extend_from_slice(b"#\t");
        message.extend_from_slice(path);
        message.push(b'\n');
        previous = Some(path);
    }
    message
}

// The legacy template uses the first paragraph, not a Git %s subject: only
// whitespace runs crossing a newline are folded to one space.
fn revert_subject(mut raw: &[u8]) -> Vec<u8> {
    fn whitespace(byte: u8) -> bool {
        matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
    }
    while let Some(rest) = raw.strip_prefix(b"\n") {
        raw = rest;
    }
    let mut subject = Vec::new();
    let mut previous = None;
    for (i, &byte) in raw.iter().take_while(|&&byte| byte != 0).enumerate() {
        if byte == b'\n'
            && raw[i + 1..]
                .iter()
                .find(|&&byte| byte == b'\n' || !whitespace(byte))
                .is_none_or(|&byte| matches!(byte, b'\n' | 0))
        {
            break;
        }
        if whitespace(byte) {
            previous.get_or_insert(i);
        } else {
            if let Some(start) = previous.take() {
                let gap = &raw[start..i];
                if gap.contains(&b'\n') {
                    subject.push(b' ');
                } else {
                    subject.extend_from_slice(gap);
                }
            }
            subject.push(byte);
        }
    }
    subject
}

/// Expand revert revision arguments into the commits to revert, in apply order.
///
/// When any spec uses range syntax (`A..B`, `A...B`, `^X`), all specs together
/// form one revision set (`git rev-list <specs>`), reverted tip-first via
/// [`revision_range_apply_order`]. Otherwise each spec names one commit and the
/// commits are reverted in argument order. An empty `specs` yields no commits.
///
/// # Parameters
///
/// - `repo` — repository the specs are resolved in.
/// - `specs` — revision arguments as given by the user.
///
/// # Returns
///
/// Commit ids in the order the revert sequence applies them.
///
/// # Errors
///
/// Rev-parse errors when a spec does not resolve to a commit (for example a tree-ish),
/// and rev-list or object read errors while walking a range.
pub(crate) fn commits_to_revert(repo: &Repository, specs: &[String]) -> Result<Vec<ObjectId>> {
    let tokens: Vec<&str> = specs.iter().map(String::as_str).collect();
    let parsed = parse_rev_walk_tokens(repo, &tokens)?;
    let include = resolve_revision_specs_to_commits(repo, &parsed.positive)?;
    let exclude = resolve_revision_specs_to_commits(repo, &parsed.negative)?;
    let range_syntax = tokens
        .iter()
        .any(|t| t.contains("..") || t.starts_with('^'))
        || !exclude.is_empty()
        || parsed.symmetric_left.is_some();
    if range_syntax {
        return revision_range_apply_order(repo, &include, &exclude);
    }
    tokens
        .iter()
        .map(|spec| resolve_revision_as_commit(repo, spec))
        .collect()
}

/// Commits reachable from `include` but not from `exclude`, in revert apply order.
///
/// Uses the same revision set as `git rev-list <include> --not <exclude>` with
/// `--topo-order` (tip before ancestors) so skewed committer dates cannot reorder
/// descendants before their parents.
///
/// # Errors
///
/// Propagates rev-list and object read errors.
pub(crate) fn revision_range_apply_order(
    repo: &Repository,
    include: &[ObjectId],
    exclude: &[ObjectId],
) -> Result<Vec<ObjectId>> {
    let positive: Vec<String> = include.iter().map(ObjectId::to_hex).collect();
    let negative: Vec<String> = exclude.iter().map(ObjectId::to_hex).collect();
    let opts = RevListOptions {
        ordering: OrderingMode::Topo,
        ..RevListOptions::default()
    };
    Ok(rev_list(
        repo,
        &positive,
        &negative,
        &opts,
        &mut crate::progress::NullProgress,
        crate::progress::CancelToken::never_ref(),
    )?
    .commits)
}

/// Build the revert commit-message subject and body for `commit`.
///
/// Returns `(title_line, body_suffix)`. The plain form is
/// `Revert "<subject>"` / `This reverts commit <oid>.` (or `Reapply "<subject>"`
/// when reverting a prior `Revert "..."`). The `--reference` form
/// (`use_reference`) emits the `*** SAY WHY ... ***` placeholder title and a
/// `This reverts commit <short> (<subject>, <date>).` body using
/// `format_reference_line` in the commit helper module; `comment_char` is the
/// configured comment character used to prefix the placeholder title.
#[must_use]
pub(crate) fn merge_commit_message_for_revert(
    commit: &CommitData,
    commit_oid: ObjectId,
    use_reference: bool,
    comment_char: char,
    mainline_parent: Option<ObjectId>,
) -> (String, String) {
    let subject_line = commit.message.lines().next().unwrap_or("");
    let oid_full = commit_oid.to_hex();

    if use_reference {
        let title = format!("{comment_char} *** SAY WHY WE ARE REVERTING ON THE TITLE LINE ***");
        let ref_line = format_reference_line(&commit_oid, subject_line, &commit.committer, 7);
        // Trailing blank line matches the template file `git revert --edit` presents
        // (see t3501 "git revert --reference with core.commentChar").
        let body = format!("This reverts commit {ref_line}.\n\n");
        return (title, body);
    }

    let body = if let Some(parent) = mainline_parent {
        format!(
            "This reverts merge commit {oid_full} (mainline parent {parent}).\n",
            parent = parent.to_hex()
        )
    } else {
        format!("This reverts commit {oid_full}.\n")
    };

    if let Some(rest) = subject_line.strip_prefix("Revert \"") {
        if let Some(orig) = rest.strip_suffix('"') {
            if !orig.starts_with("Revert \"") {
                let title = format!("Reapply \"{orig}\"\n");
                return (title, body);
            }
        }
    }

    let title = format!("Revert \"{subject_line}\"\n");
    (title, body)
}

/// Extra body line when reverting a merge with `--mainline` (grit-specific wording).
#[must_use]
pub(crate) fn revert_mainline_extra_body(_reverted: ObjectId, mainline_parent: ObjectId) -> String {
    format!(
        "Mainline parent {} was used when building the revert tree.\n",
        mainline_parent.to_hex()
    )
}
