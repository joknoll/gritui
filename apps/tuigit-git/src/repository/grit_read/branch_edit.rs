use std::path::Path;

use grit_lib::{
    objects::ObjectId,
    porcelain::branch::{
        BranchCreateOptions, BranchDeleteOptions, BranchRenameOptions, StartPoint, TrackMode,
    },
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discover};

pub(in crate::repository) fn create(
    root: &Path,
    name: &str,
    target: &str,
    upstream: Option<&str>,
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
    repo.branches()
        .create(
            &BranchCreateOptions::at_head(name)
                .with_start(Some(StartPoint::new(oid, label)))
                .with_track(track),
        )
        .context(RepositoryError::Operation("creating branch"))
        .attach_with(|| format!("{name} at {target}"))?;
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

pub(in crate::repository) fn delete(root: &Path, reference: &str) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let name = reference.strip_prefix("refs/heads/").ok_or_else(|| {
        Report::<RepositoryError>::new(RepositoryError::Operation("can only delete local branches"))
            .attach(reference.to_owned())
    })?;
    repo.branches()
        .delete(name, &BranchDeleteOptions::default())
        .context(RepositoryError::Operation("deleting branch"))
        .attach_with(|| reference.to_owned())?;
    Ok(())
}
