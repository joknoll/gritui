//! Guarded named fetch planning shared by local copy and a future strict wire driver.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;

use crate::config::ConfigSet;
use crate::environment::RepositoryOptions;
use crate::error::{Error, Result as GritResult};
use crate::objects::ObjectId;
use crate::progress::{CancelToken, ProgressSink};
use crate::refs::store::{
    Expected, RawRef, RefName, RefNameRef, RefStorageFormat, RefStore, RefStoreError,
};
use crate::repo::Repository;

pub(crate) use super::named_fetch_refs::NamedFetchRefError;
use super::named_fetch_refs::{
    check_file_parents, check_repository, checked_name, invalid_name, publish_named_fetch_refs,
    reserved_head, selected_destination, NamedFetchPrune, NamedFetchRefPlan, NamedFetchSelection,
};
use super::{
    copy_objects_for_local_fetch, FetchOptions, FetchOutcome, PackBuildOptions, RefUpdate,
};

type Result<T> = std::result::Result<T, NamedFetchRefError>;

/// One remote's scope, proven against the whole config snapshot (not just the enabled remotes).
/// The caller binds this to the actual endpoint selected from that snapshot.
#[derive(Clone)]
pub(crate) struct NamedFetchScope {
    config: Arc<ConfigSet>,
    remote: String,
    prefix: String,
    mapping: String,
    force_branches: bool,
}

impl NamedFetchScope {
    /// Require one actual configured (not synthesized) canonical branch mapping.
    pub(crate) fn new(config: Arc<ConfigSet>, remote: &str) -> Result<Self> {
        let prefix = format!("refs/remotes/{remote}/");
        if !remote.is_ascii()
            || !crate::remote::is_valid_remote_name(remote)
            || remote.split('/').any(reserved_head)
        {
            return Err(invalid_name("remote name", remote));
        }
        checked_name(&format!("{prefix}HEAD"), "remote name")?;
        let urls = config.values_all(&format!("remote.{remote}.url"));
        if !matches!(urls.as_slice(), [url] if !url.trim().is_empty()) {
            return Err(NamedFetchRefError::Unsupported(
                "missing or ambiguous named fetch URL",
            ));
        }
        let canonical = format!("refs/heads/*:{prefix}*");
        let mappings = config.values_all(&format!("remote.{remote}.fetch"));
        let [mapping] = mappings.as_slice() else {
            return Err(NamedFetchRefError::Unsupported(
                "noncanonical configured fetch mapping",
            ));
        };
        let (body, force_branches) = mapping
            .strip_prefix('+')
            .map_or((mapping.as_str(), false), |body| (body, true));
        if body != canonical {
            return Err(NamedFetchRefError::Unsupported(
                "noncanonical configured fetch mapping",
            ));
        }
        check_exclusive_scope(&config, remote, &prefix)?;
        Ok(Self {
            config,
            remote: remote.to_owned(),
            prefix,
            mapping: mapping.clone(),
            force_branches,
        })
    }

    pub(crate) fn mapping(&self) -> &str {
        &self.mapping
    }

    /// Run before transport/ingest. `select` also checks this for callers that already have a
    /// listing. Guarded mode always selects all tags, independent of native tag options.
    pub(crate) fn validate(&self, repo: &Repository, opts: &FetchOptions) -> Result<()> {
        if opts.dry_run
            || opts.initial_remote_fetch
            || opts.clone_reflog.is_some()
            || opts.link_source_objects
            || opts.force
            || opts.has_deepen_request()
            || opts.filter.is_some()
            || opts.auto_filter
            || opts.mark_received_pack_promisor
            || opts.pack_spool_only
            || opts.promisor_object_fetch
            || !opts.object_wants.is_empty()
        {
            return Err(NamedFetchRefError::Unsupported("these fetch options"));
        }
        if opts
            .remote_name
            .as_ref()
            .is_some_and(|name| name != &self.remote)
            || !opts.negative_refspecs.is_empty()
            || ![&opts.refspecs, &opts.configured_refspecs]
                .into_iter()
                .all(|specs| specs.is_empty() || specs.as_slice() == [self.mapping.as_str()])
        {
            return Err(NamedFetchRefError::Unsupported(
                "overridden named fetch mapping",
            ));
        }
        check_repository(repo, &self.config, &self.remote)?;
        check_checkout_heads(repo)
    }

    /// Consume every direct branch and tag from one complete authoritative listing, not a
    /// refspec match, a wants subset, peeled carriers, or an incomplete protocol response.
    /// The driver uses this plan for wants and publishes the *same* plan, even when it wants no
    /// objects. `listing` is normalized by the driver only after validating framing and entries.
    pub(crate) fn select<'a>(
        &'a self,
        repo: &'a Repository,
        opts: &FetchOptions,
        listing: impl IntoIterator<Item = (String, ObjectId)>,
    ) -> Result<GuardedNamedFetch<'a>> {
        self.validate(repo, opts)?;
        let store = repo.ref_store_without_transaction_hooks();
        let mut selected = BTreeMap::new();
        let mut destinations = HashSet::new();
        for (source, oid) in listing {
            let dest = selected_destination(&self.prefix, &source)?;
            if oid.is_zero() || oid.algo() != repo.odb().hash_algo() {
                return Err(NamedFetchRefError::InvalidOid { name: dest, oid });
            }
            check_file_slot(repo, &store, &dest)?;
            let expected_old = match store.read_raw(&dest).map_err(validate_error)? {
                Some(RawRef::Direct(oid)) => Some(oid),
                None => None,
                Some(actual @ RawRef::Symbolic(_)) => {
                    return Err(NamedFetchRefError::SymbolicDestination { name: dest, actual });
                }
            };
            if selected.insert(source, (oid, expected_old)).is_some() {
                return Err(NamedFetchRefError::DuplicateSelection(dest));
            }
            destinations.insert(dest);
        }
        let mut prune = Vec::new();
        if opts.prune {
            for (name, value) in raw_listing(repo, &store, &[&self.prefix])? {
                let Some(suffix) = name.strip_prefix(&self.prefix) else {
                    continue;
                };
                if reserved_head(suffix) {
                    continue;
                }
                if let RawRef::Direct(expected_old) = value {
                    let dest = checked_name(&name, "prune destination")?;
                    if destinations.contains(&dest) {
                        continue;
                    }
                    check_file_slot(repo, &store, &dest)?;
                    let actual = store.read_raw(&dest).map_err(validate_error)?;
                    if actual != Some(RawRef::Direct(expected_old)) {
                        return Err(validate_error(RefStoreError::ExpectedMismatch {
                            name,
                            expected: Expected::Oid(expected_old),
                            actual,
                        }));
                    }
                    prune.push((dest, expected_old));
                }
            }
        }
        Ok(GuardedNamedFetch {
            repo,
            scope: self,
            selected,
            prune,
        })
    }
}

fn check_exclusive_scope(config: &ConfigSet, remote: &str, prefix: &str) -> Result<()> {
    for entry in config.entries() {
        let Some((other, property)) = entry
            .key
            .strip_prefix("remote.")
            .and_then(|k| k.rsplit_once('.'))
        else {
            continue;
        };
        if other == remote {
            continue;
        }
        // Include implicit canonical destinations and remotes without URLs or skipFetchAll.
        // Do not guess at Unicode normalization when proving ownership across remotes.
        if !other.is_ascii() || scope_overlaps(prefix, &format!("refs/remotes/{other}/*")) {
            return Err(NamedFetchRefError::ScopeOverlap(other.to_owned()));
        }
        if property != "fetch" {
            continue;
        }
        let spec = crate::refspec::parse_fetch_refspec(entry.value.as_deref().unwrap_or(""))
            .map_err(|_| NamedFetchRefError::Unsupported("malformed competing fetch mapping"))?;
        if let Some(dst) = spec
            .dst
            .as_deref()
            .filter(|dst| !dst.is_empty() && !spec.negative)
        {
            // Do not guess where a shorthand or filesystem-dependent spelling lands.
            if !dst.starts_with("refs/") || !dst.is_ascii() {
                return Err(NamedFetchRefError::Unsupported(
                    "ambiguous competing fetch destination",
                ));
            }
            if scope_overlaps(prefix, dst) {
                return Err(NamedFetchRefError::ScopeOverlap(other.to_owned()));
            }
        }
    }
    Ok(())
}

fn scope_overlaps(prefix: &str, dst: &str) -> bool {
    // For a wildcard only its fixed prefix is needed: matching it is grounds to refuse even
    // if the suffix would make the actual intersection empty. Also refuse D/F and case aliases.
    let (fixed, is_glob) = dst
        .split_once('*')
        .map_or((dst, false), |(fixed, _)| (fixed, true));
    let dir = prefix.trim_end_matches('/');
    let fixed_lower = fixed.to_ascii_lowercase();
    let prefix_lower = prefix.to_ascii_lowercase();
    let dir_lower = dir.to_ascii_lowercase();
    if is_glob && dir_lower.starts_with(&fixed_lower) {
        return true;
    }
    if fixed_lower == dir_lower
        || fixed_lower.starts_with(&prefix_lower)
        || prefix_lower
            .strip_prefix(&fixed_lower)
            .is_some_and(|rest| rest.starts_with('/'))
    {
        return true;
    }
    let complete = if is_glob {
        fixed.rsplit_once('/').map_or("", |(dir, _)| dir)
    } else {
        fixed
    };
    dir.split('/')
        .zip(complete.split('/'))
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .any(|(a, b)| a != b)
}

/// One destination's raw expectations and the exact advertised tips it is to publish.
/// Owns the listing, and cannot be submitted against a different repository.
pub(crate) struct GuardedNamedFetch<'a> {
    repo: &'a Repository,
    scope: &'a NamedFetchScope,
    selected: BTreeMap<String, (ObjectId, Option<ObjectId>)>,
    prune: Vec<(RefName, ObjectId)>,
}

impl GuardedNamedFetch<'_> {
    /// All selected tip IDs, including already present objects. Negotiate any missing ones
    /// without reselecting refs or using the negotiated wants to decide what to publish.
    pub(crate) fn tips(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.selected.values().map(|(oid, _)| *oid)
    }
}

/// Call only after verified protocol completion (including any service exit) and object
/// installation, or after successful local copy. No refs are applied by the native path.
/// `Ok` contains one `RefUpdate` per selection, including unchanged refs, then prunes.
/// A failure never authorizes `FETCH_HEAD`; a commit failure can have partial effects.
/// Driver owns availability of installed objects, stable config/namespace and checkout HEADs,
/// and cancellation before the later `FETCH_HEAD` commit. No dry run, hooks or reflog additions.
pub(crate) fn publish_guarded_named_fetch(
    plan: GuardedNamedFetch<'_>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<RefUpdate>> {
    let GuardedNamedFetch {
        repo,
        scope,
        selected,
        prune,
    } = plan;
    if cancelled() {
        return Err(NamedFetchRefError::Cancelled);
    }
    validate_config(repo, &scope.config)?;
    check_checkout_heads(repo)?;
    let selected: Vec<_> = selected
        .iter()
        .map(|(source, &(oid, expected_old))| NamedFetchSelection {
            source,
            oid,
            expected_old,
        })
        .collect();
    let prune: Vec<_> = prune
        .iter()
        .map(|(dest, expected_old)| NamedFetchPrune {
            destination: dest.as_str(),
            expected_old: *expected_old,
        })
        .collect();
    publish_named_fetch_refs(
        repo,
        NamedFetchRefPlan {
            remote: &scope.remote,
            config: &scope.config,
            force_branches: scope.force_branches,
            selected: &selected,
            prune: &prune,
        },
        cancelled,
    )
}

pub(super) fn fetch_guarded_named_local(
    local: &Repository,
    remote_git_dir: &Path,
    opts: &FetchOptions,
    scope: &NamedFetchScope,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> GritResult<FetchOutcome> {
    // Opening a reftable store can create a missing directory. Refuse an incomplete
    // source layout rather than treating it as an authoritative empty listing.
    if crate::ref_storage::RefStorageFormat::detect(remote_git_dir)?
        == crate::ref_storage::RefStorageFormat::Reftable
    {
        let common = crate::refs::common_dir(remote_git_dir);
        require_reftable_listing(common.as_deref().unwrap_or(remote_git_dir))?;
    }
    let source = Repository::open(remote_git_dir, &RepositoryOptions::empty())?;
    let source_config = source.config().snapshot()?;
    check_repository(&source, &source_config, &scope.remote)?;
    if !crate::hide_refs::hide_ref_patterns_uploadpack(&source_config).is_empty() {
        return Err(NamedFetchRefError::Unsupported("hidden source refs in local fetch").into());
    }
    if source.odb().hash_algo() != local.odb().hash_algo() {
        return Err(NamedFetchRefError::Unsupported("mixed object formats").into());
    }
    let listing = raw_listing(&source, source.ref_store(), &["refs/heads/", "refs/tags/"])?
        .into_iter()
        .map(|(name, value)| match value {
            RawRef::Direct(oid) => Ok((name, oid)),
            RawRef::Symbolic(_) => Err(NamedFetchRefError::Unsupported(
                "symbolic advertised branch or tag",
            )),
        })
        .collect::<Result<Vec<_>>>()?;
    let plan = scope.select(local, opts, listing)?;
    crate::progress::poll_cancel(progress, cancel)?;
    let wants: Vec<_> = local.odb().missing_oids(plan.tips())?.into_iter().collect();
    let transfer = if wants.is_empty() {
        Default::default()
    } else {
        let pack = PackBuildOptions::for_local_copy(Some(&source_config));
        copy_objects_for_local_fetch(
            local.git_dir(),
            source.odb(),
            local.odb(),
            &wants,
            &[],
            &HashSet::new(),
            &HashSet::new(),
            true,
            &pack,
            opts,
            progress,
            cancel,
            false,
        )?
        .1
    };
    let updates = publish_guarded_named_fetch(plan, || cancel.poll().is_err())?;
    Ok(FetchOutcome {
        updates,
        transfer,
        ..FetchOutcome::default()
    })
}

/// Check for changes to the merged policy before publishing. Config files are
/// not held locked across transport or ref publication.
pub(crate) fn validate_config(repo: &Repository, expected: &ConfigSet) -> Result<()> {
    repo.reload_config().map_err(validate_error)?;
    let current = repo.config().snapshot().map_err(validate_error)?;
    let values = |a: &ConfigSet| a.entries().len();
    if values(expected) != values(&current)
        || expected
            .entries()
            .iter()
            .zip(current.entries())
            .any(|(a, b)| {
                a.key != b.key || a.value != b.value || a.scope != b.scope || a.file != b.file
            })
    {
        return Err(NamedFetchRefError::Unsupported(
            "configuration changed during fetch",
        ));
    }
    Ok(())
}

fn check_file_slot(repo: &Repository, store: &dyn RefStore, name: &RefName) -> Result<()> {
    if store.format() == RefStorageFormat::Files {
        let root = repo.common_git_dir();
        check_file_parents(root, None, name)?;
        if let Some(meta) = optional_metadata(&root.join(name.as_str()))? {
            if !meta.is_file() && !meta.is_symlink() {
                return Err(NamedFetchRefError::UnsafeFilePath(name.clone()));
            }
        }
    }
    Ok(())
}

fn check_checkout_heads(repo: &Repository) -> Result<()> {
    let check = |git_dir: &Path, store: &dyn RefStore| -> Result<()> {
        if store.format() == RefStorageFormat::Files {
            let meta = fs::symlink_metadata(git_dir.join("HEAD")).map_err(validate_error)?;
            if !meta.is_file() {
                return Err(NamedFetchRefError::Unsupported("non-regular checkout HEAD"));
            }
        }
        match store
            .read_raw(RefNameRef::from_trusted("HEAD"))
            .map_err(validate_error)?
        {
            Some(RawRef::Direct(_)) => Ok(()),
            Some(RawRef::Symbolic(target)) if target.starts_with("refs/heads/") => {
                let name = checked_name(&target, "checkout branch")?;
                check_file_slot(repo, store, &name)?;
                if let Some(RawRef::Symbolic(_)) = store.read_raw(&name).map_err(validate_error)? {
                    return Err(NamedFetchRefError::Unsupported("symbolic checkout branch"));
                }
                Ok(())
            }
            _ => Err(NamedFetchRefError::Unsupported("nonstandard checkout HEAD")),
        }
    };
    let common = repo.common_git_dir();
    let own = repo.git_dir();
    check(own, repo.ref_store())?;
    if common != own {
        check(
            common,
            &*crate::refs::store::open_ref_store(common).map_err(validate_error)?,
        )?;
    }
    let worktrees = common.join("worktrees");
    let Some(meta) = optional_metadata(&worktrees)? else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Err(NamedFetchRefError::Unsupported(
            "non-directory worktree registry",
        ));
    }
    for entry in fs::read_dir(worktrees).map_err(validate_error)? {
        let entry = entry.map_err(validate_error)?;
        let path = entry.path();
        let kind = entry.file_type().map_err(validate_error)?;
        if kind.is_symlink() {
            return Err(NamedFetchRefError::Unsupported(
                "symbolic worktree admin directory",
            ));
        }
        if kind.is_dir() && path != own {
            check(
                &path,
                &*crate::refs::store::open_ref_store(&path).map_err(validate_error)?,
            )?;
        }
    }
    Ok(())
}

/// The normal files listing skips malformed/unreadable loose entries. That cannot prove
/// absence for prune. Scan relevant loose paths strictly over one validated packed snapshot.
/// As for the native listing, this isn't an atomic snapshot against source writers.
fn raw_listing(
    repo: &Repository,
    store: &dyn RefStore,
    prefixes: &[&str],
) -> Result<BTreeMap<String, RawRef>> {
    let mut listing = BTreeMap::new();
    if store.format() == RefStorageFormat::Reftable {
        require_reftable_listing(repo.common_git_dir())?;
        store
            .for_each_ref("refs/", &mut |entry| {
                if prefixes
                    .iter()
                    .any(|prefix| entry.name.as_str().starts_with(prefix))
                {
                    listing.insert(entry.name.as_str().to_owned(), entry.value.clone());
                }
                ControlFlow::Continue(())
            })
            .map_err(validate_error)?;
        return Ok(listing);
    }
    let root = repo.common_git_dir();
    let packed = root.join("packed-refs");
    if let Some(meta) = optional_metadata(&packed)? {
        if !meta.is_file() {
            return Err(NamedFetchRefError::Unsupported("non-regular packed-refs"));
        }
        let data = fs::read(&packed).map_err(validate_error)?;
        let rows = crate::refs::parse_packed_refs_to_map(&packed, &data).map_err(validate_error)?;
        let records = data
            .split(|&byte| byte == b'\n')
            .filter(|line| !matches!(line.first(), None | Some(b'#' | b'^')))
            .count();
        if records != rows.len() {
            return Err(NamedFetchRefError::Unsupported(
                "duplicate packed ref names",
            ));
        }
        listing.extend(rows.into_iter().filter_map(|(name, oid)| {
            prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix))
                .then_some((name, RawRef::Direct(oid)))
        }));
    }
    for prefix in prefixes {
        let sentinel = checked_name(&format!("{prefix}HEAD"), "listing prefix")?;
        check_file_parents(root, None, &sentinel)?;
        let relative = prefix.trim_end_matches('/');
        let path = root.join(relative);
        if optional_metadata(&path)?.is_some() {
            list_loose(root, relative, &mut listing)?;
        }
    }
    Ok(listing)
}

fn list_loose(root: &Path, dir: &str, listing: &mut BTreeMap<String, RawRef>) -> Result<()> {
    for entry in fs::read_dir(root.join(dir)).map_err(validate_error)? {
        let entry = entry.map_err(validate_error)?;
        let path = entry.path();
        let part = entry
            .file_name()
            .into_string()
            .map_err(|_| NamedFetchRefError::Unsupported("non-UTF-8 loose ref name"))?;
        let kind = entry.file_type().map_err(validate_error)?;
        if kind.is_file() && part.ends_with(".lock") {
            continue;
        }
        let name = format!("{dir}/{part}");
        let checked = checked_name(&name, "loose ref path")?;
        if kind.is_dir() {
            list_loose(root, &name, listing)?;
            continue;
        }
        let value = if kind.is_file() {
            let text = fs::read_to_string(path).map_err(validate_error)?;
            let line = text.strip_suffix('\n').unwrap_or(&text);
            if let Some(target) = line.strip_prefix("ref: ") {
                RawRef::Symbolic(target.to_owned())
            } else {
                let oid = line
                    .parse::<ObjectId>()
                    .map_err(|_| NamedFetchRefError::MalformedLooseRef(checked))?;
                RawRef::Direct(oid)
            }
        } else if kind.is_symlink() {
            // Legacy symrefs are not followed. They may be skipped in a prune snapshot,
            // but will cause selection to fail when part of an advertised source listing.
            let target = fs::read_link(path).map_err(validate_error)?;
            RawRef::Symbolic(target.to_string_lossy().into_owned())
        } else {
            return Err(NamedFetchRefError::UnsafeFilePath(checked));
        };
        listing.insert(name, value);
    }
    Ok(())
}

fn require_reftable_listing(root: &Path) -> Result<()> {
    let tables = root.join("reftable");
    if !optional_metadata(&tables)?.is_some_and(|meta| meta.is_dir())
        || !optional_metadata(&tables.join("tables.list"))?.is_some_and(|meta| meta.is_file())
    {
        return Err(NamedFetchRefError::Unsupported(
            "incomplete reftable layout",
        ));
    }
    Ok(())
}

fn optional_metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(validate_error(err)),
    }
}

fn validate_error(error: impl Into<Error>) -> NamedFetchRefError {
    NamedFetchRefError::Validate(Box::new(error.into()))
}

impl From<NamedFetchRefError> for Error {
    fn from(error: NamedFetchRefError) -> Self {
        // Preserve the typed refusal and any partial effects through the existing Error API.
        // Later orchestration can downcast the Backend payload without parsing diagnostics.
        match error {
            NamedFetchRefError::Cancelled => Self::Cancelled,
            error => RefStoreError::backend(error).into(),
        }
    }
}
