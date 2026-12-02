use std::path::Path;

use crossbeam_channel::Sender;
use grit_lib::{
    progress::{CancelToken, NullProgress},
    remote::transfer::FetchAllOptions,
};
use rootcause::prelude::ResultExt;

use super::http::ReadOnlyHttp;
use crate::repository::{Completion, RepositoryError, RepositoryResult, discovery::discover};

pub(in crate::repository) fn run(
    root: &Path,
    completions: &Sender<Completion>,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening fetch repository"))?;
    let results = repo
        .remotes()
        .fetch_all(
            &FetchAllOptions::default(),
            &mut NullProgress,
            &CancelToken::never(),
            Some(&ReadOnlyHttp(repo.environment())),
        )
        .context(RepositoryError::Operation("fetching configured remotes"))?;
    let mut first_error = None;
    for (name, result) in results {
        match result
            .context(RepositoryError::Operation("fetching remote"))
            .attach_with(|| name.clone())
        {
            Ok(outcome) => {
                let _ = completions.try_send(Completion::OperationOutput(
                    format!("{name}: {} ref results\n", outcome.updates.len()).into_bytes(),
                ));
            }
            Err(error) => {
                let _ = completions.try_send(Completion::OperationOutput(
                    format!("{}\n", crate::errors::concise(&error)).into_bytes(),
                ));
                first_error.get_or_insert(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}
