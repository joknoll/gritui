use super::{CommitId, RepoPath};
use crate::{error::Result, sync::repository::repo};
use scopetime::scope_time;

///
pub(super) fn get_stashes(
	repo_path: &RepoPath,
) -> Result<Vec<CommitId>> {
	scope_time!("get_stashes");

	let mut repo = repo(repo_path)?;
	let mut list = Vec::new();
	repo.stash_foreach(|_index, _msg, id| {
		list.push((*id).into());
		true
	})?;

	Ok(list)
}
