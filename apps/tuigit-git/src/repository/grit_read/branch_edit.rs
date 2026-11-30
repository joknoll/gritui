use std::path::Path;

use grit_lib::{
    objects::ObjectId,
    porcelain::branch::{BranchCreateOptions, BranchDeleteOptions, StartPoint, TrackMode},
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discover};

pub(in crate::repository) fn create(
    root: &Path,
    name: String,
    target: String,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening branch repository"))?;
    let oid = target
        .parse::<ObjectId>()
        .context(RepositoryError::Operation("reading branch start commit"))
        .attach_with(|| target.clone())?;
    let context = format!("{name} at {target}");
    repo.branches()
        .create(&BranchCreateOptions {
            name,
            start: Some(StartPoint { oid, label: target }),
            force: false,
            track: TrackMode::Never,
            dry_run: false,
        })
        .context(RepositoryError::Operation("creating branch"))
        .attach_with(|| context)?;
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
