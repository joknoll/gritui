use super::{CommitId, RepoPath};
use crate::{error::Result, sync::repository::repo};

pub(super) fn get_stashes(repo_path: &RepoPath) -> Result<Vec<CommitId>> {
    let mut repo = repo(repo_path)?;
    let mut list = Vec::new();
    repo.stash_foreach(|_index, _msg, id| {
        list.push((*id).into());
        true
    })?;

    Ok(list)
}
