use rootcause::Report;

use crossbeam_channel::Sender;
use grit_lib::{
    progress::{CancelToken, NullProgress},
    remote::transfer::FetchAllOptions,
};
use rootcause::prelude::ResultExt;

use super::{http::ReadOnlyHttp, report_progress};
use crate::repository::{Completion, RepositoryError, RepositoryResult, SessionTarget};

pub(in crate::repository) fn run(
    target: &SessionTarget,
    completions: &Sender<Completion>,
) -> RepositoryResult<()> {
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening fetch repository"))?;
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
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                report_progress(completions, format_args!("fetching remote: {error}"));
                let error = Report::<grit_lib::error::Error>::new(error)
                    .context(RepositoryError::Operation("fetching remote"))
                    .attach(name);
                first_error.get_or_insert(error);
                continue;
            }
        };
        report_progress(
            completions,
            format_args!("{name}: {} ref results", outcome.updates.len()),
        );
    }
    first_error.map_or(Ok(()), Err)
}
