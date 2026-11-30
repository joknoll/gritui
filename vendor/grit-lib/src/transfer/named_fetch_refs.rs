//! Ref publication only. The caller owns configuration, selection, transport completion,
//! object installation and any `FETCH_HEAD` publication.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;

use crate::config::ConfigSet;
use crate::error::Error;
use crate::objects::{CommitRef, HashAlgo, ObjectId, ObjectKind};
use crate::refs::store::{
    Expected, PreparedRefTransaction, RawRef, RefName, RefStorageFormat, RefStore, RefStoreError,
    RefTransaction, RefUpdate as StoreUpdate, RefUpdateFlags,
};
use crate::repo::Repository;

use super::{RefUpdate, UpdateMode};

pub(crate) struct NamedFetchRefPlan<'a> {
    pub(crate) remote: &'a str,
    /// The same repository configuration snapshot used to plan the named fetch.
    pub(crate) config: &'a ConfigSet,
    pub(crate) force_branches: bool,
    pub(crate) selected: &'a [NamedFetchSelection<'a>],
    pub(crate) prune: &'a [NamedFetchPrune<'a>],
}

pub(crate) struct NamedFetchSelection<'a> {
    /// A selected `refs/heads/*` or `refs/tags/*` from the complete authoritative listing.
    pub(crate) source: &'a str,
    /// Exact advertised id, not a peeled tag target.
    pub(crate) oid: ObjectId,
    /// Snapshot of the derived destination's raw direct id or absence. A symbolic
    /// destination is not representable: refuse it when taking the snapshot.
    pub(crate) expected_old: Option<ObjectId>,
}

pub(crate) struct NamedFetchPrune<'a> {
    /// A direct tracking ref in this remote's exclusive namespace with no selected branch.
    /// Do not submit remote HEAD, symbolic aliases, tags or unobserved values.
    pub(crate) destination: &'a str,
    pub(crate) expected_old: ObjectId,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum NamedFetchRefError {
    #[error("guarded fetch does not support this ref store: {0}")]
    RefStore(RefStorageFormat),
    #[error("guarded fetch does not support {0}")]
    Unsupported(&'static str),
    #[error("guarded fetch received an invalid {role}")]
    InvalidName { role: &'static str, name: String },
    #[error("guarded fetch cannot use the reserved remote HEAD slot")]
    ReservedHead(RefName),
    #[error("guarded fetch tracking namespace overlaps another configured remote")]
    ScopeOverlap(String),
    #[error("guarded fetch cannot update a symbolic destination")]
    SymbolicDestination { name: RefName, actual: RawRef },
    #[error("guarded fetch received a duplicate selected ref")]
    DuplicateSelection(RefName),
    #[error("guarded fetch could not read a loose ref value")]
    MalformedLooseRef(RefName),
    #[error("guarded fetch cannot prune a selected destination")]
    PruneSelected(RefName),
    #[error("guarded fetch received a null or wrong-format object id")]
    InvalidOid { name: RefName, oid: ObjectId },
    #[error("guarded fetch cannot publish colliding ref paths")]
    PathCollision { name: RefName, other: RefName },
    #[error("guarded fetch cannot use a symbolic or non-directory ref path component")]
    UnsafeFilePath(RefName),
    #[error("guarded fetch cannot use a case alias for a ref")]
    CaseAlias(RefName),
    #[error("guarded fetch refused an update: {:?}", .0.mode)]
    Rejected(Box<RefUpdate>),
    #[error("guarded fetch could not validate the plan")]
    Validate(#[source] Box<Error>),
    #[error("guarded fetch could not prepare the ref transaction")]
    Prepare(#[source] Box<RefStoreError>),
    #[error("guarded fetch cancelled before committing refs")]
    Cancelled,
    #[error("guarded fetch commit failed; refs or reflogs may already have changed")]
    Commit {
        /// Known completed writes, not a rollback list. The failing transaction may
        /// also have had effects (including reftable maintenance after publication).
        completed: Vec<RefUpdate>,
        #[source]
        source: Box<RefStoreError>,
    },
}

type Result<T> = std::result::Result<T, NamedFetchRefError>;

struct Edit {
    update: StoreUpdate,
    outcome: RefUpdate,
}

/// Publish one preplanned remote's selected refs and optional prunes. Returned rows
/// include unchanged selections, followed by prunes. Only `Ok` authorizes the caller to
/// use those selected rows in its fetch snapshot. This does not write `FETCH_HEAD`, run
/// hooks, add reflog entries, synthesize remote HEAD, fetch objects or implement dry run.
///
/// Preconditions: the caller checked the actual configured `refs/heads/*` mapping to
/// `refs/remotes/<remote>/*` (force comes only from it), and established exclusive
/// ownership of that scope, including against skipped remotes and case/path aliases.
/// `selected` is the complete, successful selection of branches and tags and all tips
/// have been installed. The caller explicitly authorizes each prune from that listing and
/// a raw local snapshot. Use a standard repository with native stores and ordinary
/// checkout HEADs (detached or resolving only through local branches), no custom
/// object sources or concurrent namespace/configuration changes. Keep the newly installed
/// objects available (no concurrent destructive object maintenance). Do not call for dry
/// run. Locks protect named ref slots against cooperating ref writers, not a whole listing,
/// the object store, or external filesystem edits.
///
/// The files backend only keeps the first write locked from prepare to commit. Use
/// one prepared transaction per write, keeping unchanged destinations in a separate
/// verify-only transaction. Staging all locks fails before committing any write; two
/// files prunes that both need `packed-refs.lock` cannot be staged together and fail
/// at prepare, without falling back to sequential check-and-write. Reftable uses one
/// transaction in its shared stack. Individual files writes are visible as they commit.
/// Neither a successful result nor an error promises atomicity, rollback, or that refs
/// still match the selection after their locks are released. Cancellation is checked
/// before the commit sequence, not between its writes.
pub(crate) fn publish_named_fetch_refs(
    repo: &Repository,
    plan: NamedFetchRefPlan<'_>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<RefUpdate>> {
    if cancelled() {
        return Err(NamedFetchRefError::Cancelled);
    }
    let format = check_repository(repo, plan.config, plan.remote)?;
    let store = repo.ref_store_without_transaction_hooks();
    let edits = repo
        .odb()
        .with_pack_read_context(|| build_edits(repo, plan))?;
    if edits.is_empty() {
        return if cancelled() {
            Err(NamedFetchRefError::Cancelled)
        } else {
            Ok(Vec::new())
        };
    }

    if format == RefStorageFormat::Files {
        publish_files(repo, &store, edits, cancelled)
    } else {
        let txn = transaction(edits.iter().map(|edit| edit.update.clone()))?;
        let prepared = prepare(&store, txn)?;
        if cancelled() {
            return Err(NamedFetchRefError::Cancelled);
        }
        prepared
            .commit()
            .map_err(|source| NamedFetchRefError::Commit {
                completed: Vec::new(),
                source: Box::new(source),
            })?;
        Ok(edits.into_iter().map(|edit| edit.outcome).collect())
    }
}

pub(super) fn check_repository(
    repo: &Repository,
    config: &ConfigSet,
    remote: &str,
) -> Result<RefStorageFormat> {
    let format = repo.ref_store().format();
    if !matches!(format, RefStorageFormat::Files | RefStorageFormat::Reftable) {
        return Err(NamedFetchRefError::RefStore(format));
    }
    if !repo.odb().uses_files_primary() {
        return Err(NamedFetchRefError::Unsupported("custom object stores"));
    }
    if repo.environment().git_namespace.is_some() {
        return Err(NamedFetchRefError::Unsupported("Git namespaces"));
    }
    match fs::symlink_metadata(crate::shallow::shallow_file_path(repo.git_dir())) {
        Ok(_) => return Err(NamedFetchRefError::Unsupported("shallow repositories")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(validate_error(err)),
    }
    if config.value("extensions.partialclone").is_some()
        || !crate::promisor_remote::lazy_fetch_order(config, &[]).is_empty()
        || crate::partial_clone::remote_is_promisor(config, remote)
    {
        return Err(NamedFetchRefError::Unsupported("promisor repositories"));
    }
    if repo
        .environment()
        .git_alternate_object_directories
        .is_some()
    {
        return Err(NamedFetchRefError::Unsupported(
            "environment object alternates",
        ));
    }
    // Pack markers can outlive the configuration that installed them.
    let objects = repo.odb().objects_dir();
    let alternates = crate::pack::read_alternates_recursive(objects).map_err(validate_error)?;
    for dir in std::iter::once(objects).chain(alternates.iter().map(|p| p.as_path())) {
        let pack_dir = match fs::read_dir(dir.join("pack")) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(validate_error(err)),
        };
        for entry in pack_dir {
            if entry
                .map_err(validate_error)?
                .path()
                .extension()
                .is_some_and(|ext| ext == "promisor")
            {
                return Err(NamedFetchRefError::Unsupported("promisor packs"));
            }
        }
    }
    Ok(format)
}

fn build_edits(repo: &Repository, plan: NamedFetchRefPlan<'_>) -> Result<Vec<Edit>> {
    let prefix = format!("refs/remotes/{}/", plan.remote);
    checked_name(&format!("{prefix}HEAD"), "remote name")?;
    let algo = repo.odb().hash_algo();
    let mut tips = HashSet::new();
    let mut edits = Vec::with_capacity(plan.selected.len() + plan.prune.len());
    let mut paths = BTreeMap::new();
    for row in plan.selected {
        let name = selected_destination(&prefix, row.source)?;
        register_path(&mut paths, &name)?;
        tips.insert(name.clone());
        check_oid(algo, &name, row.oid)?;
        if let Some(old) = row.expected_old {
            check_oid(algo, &name, old)?;
        }

        let branch = row.source.starts_with("refs/heads/");
        check_tip(repo, &name, row.oid, branch)?;
        let mode = match row.expected_old {
            None => UpdateMode::New,
            Some(old) if old == row.oid => UpdateMode::UpToDate,
            Some(_) if !branch => UpdateMode::TagUpdateRejected,
            Some(old) => {
                if crate::merge_base::is_ancestor_odb_walk(repo.odb(), old, row.oid)
                    .map_err(validate_error)?
                {
                    UpdateMode::FastForward
                } else if plan.force_branches {
                    UpdateMode::Forced
                } else {
                    UpdateMode::NonFastForwardRejected
                }
            }
        };
        let outcome = RefUpdate {
            remote_ref: row.source.to_owned(),
            local_ref: Some(name.as_str().to_owned()),
            old_oid: row.expected_old,
            new_oid: Some(row.oid),
            mode,
            note: None,
        };
        if mode.is_rejected() {
            return Err(NamedFetchRefError::Rejected(Box::new(outcome)));
        }
        let expected = row.expected_old.map_or(Expected::Missing, Expected::Oid);
        let update = if mode == UpdateMode::UpToDate {
            StoreUpdate::verify_raw(name, expected)
        } else {
            direct_edit(name, Some(row.oid), expected)
        };
        edits.push(Edit { update, outcome });
    }
    for row in plan.prune {
        let name = tracking_destination(&prefix, row.destination)?;
        if tips.contains(&name) {
            return Err(NamedFetchRefError::PruneSelected(name));
        }
        register_path(&mut paths, &name)?;
        check_oid(algo, &name, row.expected_old)?;
        edits.push(Edit {
            update: direct_edit(name, None, Expected::Oid(row.expected_old)),
            outcome: RefUpdate {
                remote_ref: String::new(),
                local_ref: Some(row.destination.to_owned()),
                old_oid: Some(row.expected_old),
                new_oid: None,
                mode: UpdateMode::DeletedMissing,
                note: Some("pruned (gone on remote)".to_owned()),
            },
        });
    }
    // Covers both D/F directions, including prune-and-replace pairs. The backend then
    // checks live neighbors not named in the plan while preparing each creation.
    let mut directory_spellings = BTreeMap::new();
    for (folded, name) in &paths {
        for (at, _) in folded.match_indices('/') {
            let folded_dir = &folded[..at];
            let conflict = paths.get(folded_dir).or_else(|| {
                let other: &RefName = *directory_spellings.entry(folded_dir).or_insert(name);
                (other.as_str()[..at] != name.as_str()[..at]).then_some(other)
            });
            if let Some(other) = conflict {
                return Err(NamedFetchRefError::PathCollision {
                    name: name.clone(),
                    other: other.clone(),
                });
            }
        }
    }
    Ok(edits)
}

fn publish_files(
    repo: &Repository,
    store: &dyn RefStore,
    edits: Vec<Edit>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<RefUpdate>> {
    let files = store
        .as_files()
        .ok_or(NamedFetchRefError::RefStore(RefStorageFormat::Files))?;
    for edit in &edits {
        let name = &edit.update.name;
        check_file_parents(repo.common_git_dir(), None, name)?;
        if edit.outcome.mode == UpdateMode::DeletedMissing {
            check_file_parents(repo.common_git_dir(), Some("logs"), name)?;
        }
    }
    let (unchanged, writes): (Vec<_>, Vec<_>) =
        edits.iter().partition(|edit| edit.update.is_verify_only());
    let guard = if unchanged.is_empty() {
        None
    } else {
        let txn = transaction(unchanged.iter().map(|edit| edit.update.clone()))?;
        Some(prepare(store, txn)?)
    };
    let mut prepared = Vec::with_capacity(writes.len());
    for edit in writes {
        let txn = transaction([edit.update.clone()])?;
        prepared.push((edit, prepare(store, txn)?));
    }
    for edit in &edits {
        let name = &edit.update.name;
        check_file_parents(repo.common_git_dir(), None, name)?;
        if !files
            .guarded_ref_has_exact_spelling(name.as_str())
            .map_err(validate_error)?
        {
            return Err(NamedFetchRefError::CaseAlias(name.clone()));
        }
    }
    if cancelled() {
        return Err(NamedFetchRefError::Cancelled);
    }

    let mut completed = Vec::with_capacity(prepared.len());
    for (edit, batch) in prepared {
        let result = batch.commit().and_then(|()| {
            if edit.outcome.mode == UpdateMode::DeletedMissing {
                // The files backend ignores the result of unlinking a loose ref. Do not
                // report success if absence cannot be verified under a ref lock again.
                let verify = StoreUpdate::verify_raw(edit.update.name.clone(), Expected::Missing);
                store
                    .prepare(RefTransaction::new().update(verify)?)?
                    .abort()?;
            }
            Ok(())
        });
        if let Err(source) = result {
            return Err(NamedFetchRefError::Commit {
                completed,
                source: Box::new(source),
            });
        }
        completed.push(edit.outcome.clone());
    }
    // Drop the verify-only transaction: it owns the unchanged refs' locks, and has
    // no state to commit. The RefStore contract releases locks on drop/abort.
    drop(guard);
    Ok(edits.into_iter().map(|edit| edit.outcome).collect())
}

fn transaction(updates: impl IntoIterator<Item = StoreUpdate>) -> Result<RefTransaction> {
    RefTransaction::from_updates(updates.into_iter().collect()).map_err(prepare_error)
}

fn prepare(
    store: &dyn RefStore,
    txn: RefTransaction,
) -> Result<Box<dyn PreparedRefTransaction + Send + '_>> {
    // No allowing_failures, initial packed import or retry/fallback to unguarded writes.
    store.prepare(txn).map_err(prepare_error)
}

fn direct_edit(name: RefName, new: Option<ObjectId>, expected: Expected) -> StoreUpdate {
    StoreUpdate::new(name, new.map(RawRef::Direct))
        .with_expected(expected)
        .with_flags(RefUpdateFlags::default().with_no_deref(true))
}

pub(super) fn selected_destination(prefix: &str, source: &str) -> Result<RefName> {
    let name = checked_name(source, "selected source")?;
    if let Some(branch) = source.strip_prefix("refs/heads/") {
        tracking_destination(prefix, &format!("{prefix}{branch}"))
    } else if source.starts_with("refs/tags/") {
        Ok(name)
    } else {
        Err(invalid_name("selected source", source))
    }
}

pub(super) fn reserved_head(suffix: &str) -> bool {
    suffix
        .split('/')
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("HEAD"))
}

fn tracking_destination(prefix: &str, name: &str) -> Result<RefName> {
    let Some(suffix) = name
        .strip_prefix(prefix)
        .filter(|suffix| !suffix.is_empty())
    else {
        return Err(invalid_name("tracking destination", name));
    };
    let name = checked_name(name, "tracking destination")?;
    if reserved_head(suffix) {
        return Err(NamedFetchRefError::ReservedHead(name));
    }
    Ok(name)
}

fn register_path(paths: &mut BTreeMap<String, RefName>, name: &RefName) -> Result<()> {
    if let Some(other) = paths.insert(name.as_str().to_ascii_lowercase(), name.clone()) {
        return Err(NamedFetchRefError::PathCollision {
            name: name.clone(),
            other,
        });
    }
    Ok(())
}

pub(super) fn checked_name(name: &str, role: &'static str) -> Result<RefName> {
    crate::refs::store::backend::validate_storable_refname(name)
        .map_err(|_| invalid_name(role, name))?;
    Ok(RefName::from_trusted(name))
}

fn check_oid(algo: HashAlgo, name: &RefName, oid: ObjectId) -> Result<()> {
    if oid.is_zero() || oid.algo() != algo {
        return Err(NamedFetchRefError::InvalidOid {
            name: name.clone(),
            oid,
        });
    }
    Ok(())
}

fn check_tip(repo: &Repository, name: &RefName, oid: ObjectId, branch: bool) -> Result<()> {
    let odb = repo.odb();
    let kind = odb.stored_object_kind(&oid).map_err(validate_error)?;
    let missing = |oid| RefStoreError::MissingObject {
        name: name.as_str().to_owned(),
        oid,
    };
    let error = match kind {
        None => missing(oid),
        Some(_) if !branch => {
            // Validate the entire tag chain without changing the exact ID that we publish.
            let (target, _) = odb.peel_tags(oid).map_err(validate_error)?;
            if odb
                .stored_object_kind(&target)
                .map_err(validate_error)?
                .is_some()
            {
                return Ok(());
            }
            missing(target)
        }
        Some(ObjectKind::Commit) => {
            let object = odb.try_read_once(&oid).map_err(validate_error)?;
            if let Some(object) = object {
                CommitRef::parse(&object.data).map_err(validate_error)?;
                return Ok(());
            }
            missing(oid)
        }
        Some(kind) => RefStoreError::NotACommit {
            name: name.as_str().to_owned(),
            oid,
            kind,
        },
    };
    Err(validate_error(error))
}

pub(super) fn check_file_parents(root: &Path, prefix: Option<&str>, name: &RefName) -> Result<()> {
    let mut path = root.to_path_buf();
    let parents = name.as_str().rsplit_once('/').expect("full ref name").0;
    for part in prefix.into_iter().chain(parents.split('/')) {
        let next = path.join(part);
        match fs::symlink_metadata(&next) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(NamedFetchRefError::UnsafeFilePath(name.clone())),
            Err(err) if err.kind() == io::ErrorKind::NotFound => break,
            Err(err) => return Err(validate_error(err)),
        }
        // A missing leaf must not be created through an existing filesystem alias.
        let mut exact = false;
        for entry in fs::read_dir(&path).map_err(validate_error)? {
            if entry.map_err(validate_error)?.file_name() == part {
                exact = true;
                break;
            }
        }
        if !exact {
            return Err(NamedFetchRefError::CaseAlias(name.clone()));
        }
        path = next;
    }
    Ok(())
}

pub(super) fn invalid_name(role: &'static str, name: &str) -> NamedFetchRefError {
    NamedFetchRefError::InvalidName {
        role,
        name: name.to_owned(),
    }
}

fn validate_error(error: impl Into<Error>) -> NamedFetchRefError {
    NamedFetchRefError::Validate(Box::new(error.into()))
}

fn prepare_error(error: RefStoreError) -> NamedFetchRefError {
    NamedFetchRefError::Prepare(Box::new(error))
}
