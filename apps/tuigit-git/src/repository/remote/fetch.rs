use std::path::Path;

use crossbeam_channel::Sender;
use grit_lib::progress::{CancelToken, NullProgress};
use rootcause::{Report, prelude::ResultExt};

use super::http::ReadOnlyHttp;
use crate::repository::{Completion, RepositoryError, RepositoryResult, discovery::discover};

pub(in crate::repository) fn run(
    root: &Path,
    completions: &Sender<Completion>,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening fetch repository"))?;
    let count = repo
        .remotes()
        .fetch_guarded_named_all(
            &mut NullProgress,
            &CancelToken::never(),
            &ReadOnlyHttp(repo.environment()),
        )
        .map_err(|error| Report::new(RepositoryError::Fetch(error)))?;
    let _ = completions.try_send(Completion::OperationOutput(
        format!("Updated {count} refs\n").into_bytes(),
    ));
    Ok(())
}
