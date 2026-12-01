use std::path::Path;

use grit_lib::{
    command_runner::hooks::PostOperationHooks,
    config::{ConfigScope, ConfigWriteOptions, environment::RepositoryOptions},
    error::{ConfigError, Error as GritError, RefError},
    objects::ObjectId,
    porcelain::branch::{
        BranchCreateOptions, BranchDeleteOptions, BranchRenameOptions, StartPoint, TrackMode,
    },
    progress::{CancelToken, NullProgress},
    refs::{
        commit_ref_update_on_store,
        store::{Expected, RefName, RefStoreError, RefUpdate, RefUpdateFlags},
    },
    repo::Repository,
};
use rootcause::{Report, prelude::ResultExt};

use super::{
    CheckoutSelection, RepositoryError, RepositoryResult,
    discovery::{discover, discover_with_options},
    history::commit_subject_pretty,
};

pub(super) fn list(root: &Path) -> RepositoryResult<Vec<super::BranchEntry>> {
    use grit_lib::{refs::check_ref_format::RefNameRef, state::HeadState};

    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let refs = repo.references();
    let head = refs
        .head()
        .context(RepositoryError::Operation("reading branch HEAD"))?;
    let mut entries = Vec::new();
    for (prefix, is_local) in [("refs/heads/", true), ("refs/remotes/", false)] {
        for (reference, oid) in refs
            .list(prefix)
            .context(RepositoryError::Operation("listing branch refs"))
            .attach(prefix)?
        {
            let Some(name) = reference.as_str().strip_prefix(prefix) else {
                continue;
            };
            // Like the old branch list, skip refs that do not resolve to a readable commit.
            let Ok(oid) = repo.revwalk().peel_to_commit(oid) else {
                continue;
            };
            let Ok(commit) = repo.objects().read_commit(&oid) else {
                continue;
            };
            let is_head = is_local
                && matches!(&head, HeadState::Branch { refname, .. } if refname == reference.as_str());
            let upstream = is_local
                .then(|| repo.branches().upstream_tracking_full_ref(name))
                .flatten()
                .filter(|upstream| {
                    RefNameRef::new(upstream).is_ok_and(|name| refs.resolve(name).is_ok())
                });
            entries.push(super::BranchEntry {
                name: name.to_owned(),
                reference: reference.into(),
                id: oid.to_string(),
                subject: commit_subject_pretty(&commit.message),
                is_local,
                is_head,
                upstream,
            });
        }
    }
    Ok(entries)
}

pub(in crate::repository) fn checkout(
    root: &Path,
    selection: &CheckoutSelection,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let tip = selection
        .observed_tip
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading selected branch tip"))
        .attach_with(|| selection.observed_tip.clone())?;
    checkout_exact(&repo, &selection.reference, tip)
        .context(RepositoryError::Operation("checking out branch"))
        .attach_with(|| format!("{} ({}) at {tip}", selection.name, selection.reference))
}

fn checkout_exact(
    repo: &Repository,
    reference: &str,
    tip: ObjectId,
) -> grit_lib::error::Result<()> {
    // TODO(grit): Drop the vendored guard when upstream holds the approved raw
    // branch ref and its observed tip through checkout publication.
    repo.checkout().switch_existing_guarded(
        reference,
        tip,
        PostOperationHooks::Skip,
        &mut NullProgress,
        &CancelToken::never(),
    )
}

pub(in crate::repository) fn soft_reset(
    root: &Path,
    branch: &str,
    observed_tip: &str,
    target: &str,
) -> RepositoryResult<()> {
    reset(root, branch, observed_tip, target, Reset::Soft)
}

pub(in crate::repository) fn mixed_reset(
    root: &Path,
    branch: &str,
    observed_tip: &str,
    target: &str,
) -> RepositoryResult<()> {
    reset(root, branch, observed_tip, target, Reset::Mixed)
}

#[derive(Clone, Copy)]
enum Reset {
    Soft,
    Mixed,
}

fn reset(
    root: &Path,
    branch: &str,
    observed_tip: &str,
    target: &str,
    mode: Reset,
) -> RepositoryResult<()> {
    let mut options = RepositoryOptions::from_process();
    if matches!(mode, Reset::Mixed) {
        // Missing commits or trees must fail before publication, not fetch objects.
        options.environment = options.environment.with_var("GRIT_NO_LAZY_FETCH", "1");
    }
    let repo = discover_with_options(root, &options)
        .context(RepositoryError::Operation("opening reset repository"))?;
    let observed_tip = observed_tip
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading observed branch tip"))
        .attach_with(|| observed_tip.to_owned())?;
    let target = target
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading reset target"))
        .attach_with(|| target.to_owned())?;
    // TODO(grit): Drop the vendored guard when upstream reset can hold the
    // approved raw HEAD and branch tip through publication without clearing operation state.
    let checkout = repo.checkout();
    let (result, operation) = match mode {
        Reset::Soft => (
            checkout.soft_reset_guarded(branch, observed_tip, target),
            "soft resetting branch",
        ),
        Reset::Mixed => (
            checkout.mixed_reset_guarded(branch, observed_tip, target),
            "mixed reset",
        ),
    };
    result
        .context(RepositoryError::Operation(operation))
        .attach_with(|| format!("{branch} from {observed_tip} to {target}"))
}

pub(in crate::repository) fn create(
    root: &Path,
    name: &str,
    target: &str,
    upstream: Option<&str>,
    checkout: bool,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let oid = target
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading branch start commit"))
        .attach_with(|| target.to_owned())?;
    let (label, track) = match upstream {
        Some(reference) if reference.starts_with("refs/remotes/") => (reference, TrackMode::Always),
        Some(reference) => {
            return Err(Report::<RepositoryError>::new(RepositoryError::Operation(
                "tracking requires a remote branch",
            ))
            .attach(reference.to_owned()));
        }
        None => (target, TrackMode::Never),
    };
    let created = repo
        .branches()
        .create(
            &BranchCreateOptions::at_head(name)
                .with_start(Some(StartPoint::new(oid, label)))
                .with_track(track),
        )
        .context(RepositoryError::Operation("creating branch"))
        .attach_with(|| format!("{name} at {target}"))?;
    // Creation is separate. A failed checkout must not remove the branch.
    if checkout {
        checkout_exact(&repo, &format!("refs/heads/{}", created.name), created.oid)
            .context(RepositoryError::Operation(
                "branch created, but checkout failed",
            ))
            .attach_with(|| created.name)?;
    }
    Ok(())
}

pub(in crate::repository) fn rename(
    root: &Path,
    reference: &str,
    name: &str,
) -> RepositoryResult<()> {
    let old = reference.strip_prefix("refs/heads/").ok_or_else(|| {
        Report::<RepositoryError>::new(RepositoryError::Operation("can only rename local branches"))
            .attach(reference.to_owned())
    })?;
    if old == name {
        return Err(Report::<RepositoryError>::new(RepositoryError::Operation(
            "a local branch with that name already exists",
        ))
        .attach(reference.to_owned()));
    }
    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    repo.branches()
        .rename(&BranchRenameOptions::new(old, name))
        .context(RepositoryError::Operation("renaming branch"))
        .attach_with(|| format!("{reference} to {name}"))?;
    Ok(())
}

pub(in crate::repository) fn delete(
    root: &Path,
    reference: &str,
    observed_tip: &str,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let name = reference.strip_prefix("refs/heads/").ok_or_else(|| {
        Report::<RepositoryError>::new(RepositoryError::Operation("can only delete local branches"))
            .attach(reference.to_owned())
    })?;
    let tip = observed_tip
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading selected branch tip"))
        .attach_with(|| observed_tip.to_owned())?;
    // Reuse Grit's merge and worktree checks, but don't let the dry run authorize
    // a later delete by name. The transaction must enforce the displayed tip itself.
    let checked = repo
        .branches()
        .delete(name, &BranchDeleteOptions::default().with_dry_run(true))
        .context(RepositoryError::Operation("checking branch deletion"))
        .attach_with(|| reference.to_owned())?;
    let changed = || {
        RepositoryError::Operation(
            "branch no longer points directly at the selected commit; select it again",
        )
    };
    if checked.oid != tip {
        return Err(
            Report::<RepositoryError>::new(changed()).attach(format!("{reference} at {tip}"))
        );
    }

    let ref_name = RefName::new(reference)
        .context(RepositoryError::Operation("reading selected branch ref"))?;
    let store = repo.references().store();
    let update = RefUpdate::new(ref_name.clone(), None)
        .with_expected(Expected::Oid(tip))
        .with_flags(RefUpdateFlags::default().with_no_deref(true));
    let deletion = commit_ref_update_on_store(store, update);
    let context = if matches!(
        &deletion,
        Err(GritError::Ref(RefError::Store(
            RefStoreError::ExpectedMismatch { .. }
        )))
    ) {
        changed()
    } else {
        RepositoryError::Operation("deleting branch")
    };
    deletion
        .context(context)
        .attach_with(|| reference.to_owned())?;

    // Keep the normal branch cleanup; these writes are not part of the ref transaction.
    store
        .delete_reflog(ref_name.as_ref())
        .context(RepositoryError::Operation(
            "branch deleted, but clearing its reflog failed",
        ))?;
    match repo.config().remove_section(
        ConfigScope::Local,
        &format!("branch.{name}"),
        &ConfigWriteOptions::default(),
    ) {
        Ok(_) | Err(GritError::Config(ConfigError::SectionNotFound { .. })) => Ok(()),
        Err(error) => Err(error).context(RepositoryError::Operation(
            "branch deleted, but clearing its config failed",
        )),
    }
}
