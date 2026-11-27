use super::{CommitId, RepoPath};
use crate::{error::Result, sync::repository::repo};
use scopetime::scope_time;

///
pub fn revert_commit(
	repo_path: &RepoPath,
	commit: CommitId,
) -> Result<()> {
	scope_time!("revert");

	let repo = repo(repo_path)?;

	let commit = repo.find_commit(commit.into())?;

	repo.revert(&commit, None)?;

	Ok(())
}

///
pub fn commit_revert(
	repo_path: &RepoPath,
	msg: &str,
) -> Result<CommitId> {
	scope_time!("commit_revert");

	let id = crate::sync::commit(repo_path, msg)?;

	repo(repo_path)?.cleanup_state()?;

	Ok(id)
}
