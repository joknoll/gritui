use std::{ops::ControlFlow, path::Path};

use grit_lib::{
    config::{
        ConfigScope, ConfigWriteOptions, ident_resolve::resolve_loose_committer_identity_with,
    },
    error::{ConfigError, Error as GritError, RefError},
    ident::parse_signature,
    objects::ObjectId,
    porcelain::{
        branch::{
            BranchCreateOptions, BranchDeleteOptions, BranchError, BranchRenameOptions, StartPoint,
            TrackMode,
        },
        reset::{ResetMode, ResetOptions},
        switch::{SwitchMode, SwitchOptions},
    },
    progress::{CancelToken, NullProgress},
    refs::{
        commit_ref_update_on_store,
        store::{Expected, RawRef, RefName, RefStoreError, RefUpdate, RefUpdateFlags},
    },
    repo::Repository,
    state::HeadState,
};
use rootcause::{Report, prelude::ResultExt};

use super::{
    RepositoryError, RepositoryResult, SessionTarget, error::fail, log::commit_subject_pretty,
};

pub(crate) struct BranchEntry {
    pub(crate) name: String,
    pub(crate) reference: String,
    pub(crate) id: String,
    pub(crate) subject: String,
    pub(crate) is_local: bool,
    pub(crate) is_head: bool,
    pub(crate) upstream: Option<String>,
}

fn open(session: &SessionTarget) -> RepositoryResult<Repository> {
    session
        .open()
        .context(RepositoryError::Operation("opening branch repository"))
}

pub(super) fn list(session: &SessionTarget) -> RepositoryResult<Vec<BranchEntry>> {
    use grit_lib::{refs::check_ref_format::RefNameRef, state::HeadState};

    let repo = open(session)?;
    let refs = repo.references();
    let head = refs
        .head()
        .context(RepositoryError::Operation("reading branch HEAD"))?;
    let mut entries = Vec::new();
    for (prefix, is_local) in [("refs/heads/", true), ("refs/remotes/", false)] {
        repo.ref_store()
            .for_each_ref(prefix, &mut |entry| {
                // Symbolic refs such as origin/HEAD are aliases, not checkout targets.
                let RawRef::Direct(oid) = entry.value else {
                    return ControlFlow::Continue(());
                };
                let reference = entry.name.as_str();
                let Some(name) = reference.strip_prefix(prefix) else {
                    return ControlFlow::Continue(());
                };
                let Ok(oid) = repo.revwalk().peel_to_commit(oid) else {
                    return ControlFlow::Continue(());
                };
                let Ok(commit) = repo.objects().read_commit(&oid) else {
                    return ControlFlow::Continue(());
                };
                let is_head = is_local
                    && matches!(&head, HeadState::Branch { refname, .. } if refname == reference);
                let upstream = is_local
                    .then(|| repo.branches().upstream_tracking_full_ref(name))
                    .flatten()
                    .filter(|upstream| {
                        RefNameRef::new(upstream).is_ok_and(|name| refs.resolve(name).is_ok())
                    });
                entries.push(BranchEntry {
                    name: name.to_owned(),
                    reference: reference.to_owned(),
                    id: oid.to_string(),
                    subject: commit_subject_pretty(&commit.message),
                    is_local,
                    is_head,
                    upstream,
                });
                ControlFlow::Continue(())
            })
            .context(RepositoryError::Operation("listing branch refs"))
            .attach(prefix)?;
    }
    Ok(entries)
}

pub(in crate::repository) fn checkout(
    session: &SessionTarget,
    reference: &str,
) -> RepositoryResult<()> {
    checkout_exact(&open(session)?, reference)
}

/// Switches to local branch at its current tip, like `git switch`.
fn checkout_exact(repo: &Repository, reference: &str) -> RepositoryResult<()> {
    const OPERATION: &str = "switching branch";
    let Some(branch) = reference.strip_prefix("refs/heads/") else {
        return Err(fail("checkout requires a local branch"));
    };
    let name = RefName::new(reference).context(RepositoryError::Operation(OPERATION))?;
    let Some(RawRef::Direct(tip)) = repo
        .ref_store()
        .read_raw(&name)
        .context(RepositoryError::Operation(OPERATION))?
    else {
        return Err(
            fail("checkout requires a branch that points directly at a commit")
                .attach(reference.to_owned()),
        );
    };
    let switched = repo.checkout().switch(
        &SwitchOptions::new(SwitchMode::Existing {
            branch: branch.to_owned(),
            oid: tip,
        }),
        &mut NullProgress,
        &CancelToken::never(),
    );
    if let Err(GritError::Branch(BranchError::CheckedOut { worktree, .. })) = &switched {
        let name = Path::new(worktree)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(worktree);
        return Err(fail("already checked out in worktree").attach(name.to_owned()));
    }
    switched.context(RepositoryError::Operation(OPERATION))?;
    Ok(())
}

/// Resets History offers; both keep working files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResetKind {
    /// Keep index, so changes stay staged.
    Soft,
    /// Replace index with target tree.
    Mixed,
}

pub(in crate::repository) fn reset(
    session: &SessionTarget,
    branch: &str,
    observed_tip: &str,
    target: &str,
    kind: ResetKind,
) -> RepositoryResult<()> {
    const OPERATION: &str = "resetting current branch";
    let mode = match kind {
        ResetKind::Soft => ResetMode::Soft,
        ResetKind::Mixed => ResetMode::Mixed,
    };
    let repo = session
        .open()
        .context(RepositoryError::Operation(OPERATION))?;
    let observed_tip = observed_tip
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading observed branch tip"))
        .attach_with(|| observed_tip.to_owned())?;
    let target = target
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading reset target"))
        .attach_with(|| target.to_owned())?;
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation(OPERATION))?;
    let identity =
        resolve_loose_committer_identity_with(repo.environment(), &config, repo.identity_now());
    let identity = parse_signature(&identity)
        .ok_or_else(|| fail("invalid reflog identity"))
        .context(RepositoryError::Operation(OPERATION))?;
    let head = repo
        .references()
        .head()
        .context(RepositoryError::Operation(OPERATION))?;
    if !matches!(head, HeadState::Branch { refname, oid, .. } if refname == branch && oid == Some(observed_tip))
    {
        return Err(
            fail(OPERATION).attach("current branch or tip changed; select the target again")
        );
    }
    if target == observed_tip
        || !repo
            .revwalk()
            .is_ancestor(target, observed_tip)
            .context(RepositoryError::Operation(OPERATION))?
    {
        return Err(
            fail(OPERATION).attach("reset target must be an earlier commit on the current branch")
        );
    }
    let options = ResetOptions::new(target, mode, identity, format!("reset: moving to {target}"));
    repo.checkout()
        .reset(&options, &mut NullProgress, &CancelToken::never())
        .context(RepositoryError::Operation(OPERATION))
        .attach_with(|| format!("{branch} from {observed_tip} to {target}"))?;
    Ok(())
}

pub(in crate::repository) fn create(
    session: &SessionTarget,
    name: &str,
    target: &str,
    upstream: Option<&str>,
    checkout: bool,
) -> RepositoryResult<()> {
    let repo = open(session)?;
    let oid = target
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading branch start commit"))
        .attach_with(|| target.to_owned())?;
    let (label, track) = match upstream {
        Some(reference) if reference.starts_with("refs/remotes/") => (reference, TrackMode::Always),
        Some(reference) => {
            return Err(fail("tracking requires a remote branch").attach(reference.to_owned()));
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
    // Creation is separate. Failed checkout must not remove branch.
    if checkout {
        checkout_exact(&repo, &format!("refs/heads/{}", created.name))
            .context(RepositoryError::Operation(
                "branch created, but checkout failed",
            ))
            .attach_with(|| created.name)?;
    }
    Ok(())
}

pub(in crate::repository) fn rename(
    session: &SessionTarget,
    reference: &str,
    name: &str,
) -> RepositoryResult<()> {
    let old = reference
        .strip_prefix("refs/heads/")
        .ok_or_else(|| fail("can only rename local branches").attach(reference.to_owned()))?;
    let repo = open(session)?;
    repo.branches()
        .rename(&BranchRenameOptions::new(old, name))
        .context(RepositoryError::Operation("renaming branch"))
        .attach_with(|| format!("{reference} to {name}"))?;
    Ok(())
}

pub(in crate::repository) fn delete(
    session: &SessionTarget,
    reference: &str,
    observed_tip: &str,
) -> RepositoryResult<()> {
    let repo = open(session)?;
    let name = reference
        .strip_prefix("refs/heads/")
        .ok_or_else(|| fail("can only delete local branches").attach(reference.to_owned()))?;
    let tip = observed_tip
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading selected branch tip"))
        .attach_with(|| observed_tip.to_owned())?;
    // Reuse Grit's merge and worktree checks, but don't let dry run authorize later
    // delete by name. Transaction must enforce displayed tip itself.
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

    // Keep normal branch cleanup; these writes are not part of ref transaction.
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
