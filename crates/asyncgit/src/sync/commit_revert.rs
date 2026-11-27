use super::{CommitId, RepoPath};
use crate::{error::Result, sync::repository::repo};

pub fn revert_commit(repo_path: &RepoPath, commit: CommitId) -> Result<()> {
    let repo = repo(repo_path)?;

    let commit = repo.find_commit(commit.into())?;

    repo.revert(&commit, None)?;

    Ok(())
}

pub fn commit_revert(repo_path: &RepoPath, msg: &str) -> Result<CommitId> {
    let id = crate::sync::commit(repo_path, msg)?;

    repo(repo_path)?.cleanup_state()?;

    Ok(id)
}
