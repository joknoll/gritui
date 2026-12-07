use std::borrow::Cow;

use crate::repository::error::fail;
use crossbeam_channel::Sender;
use grit_lib::{
    progress::{CancelToken, NullProgress},
    remote::{
        push_plan::{PushRequest, open_push_destination},
        push_report::{PushRefResult, PushRefStatus},
        transfer::PushOptions,
    },
};
use rootcause::prelude::ResultExt;

use super::{http::ReadOnlyHttp, report_progress};
use crate::repository::{Completion, RepositoryError, RepositoryResult, SessionTarget};

pub(in crate::repository) fn run(
    target: &SessionTarget,
    completions: &Sender<Completion>,
) -> RepositoryResult<()> {
    const OPERATION: &str = "pushing to the configured remote";
    let repo = target
        .open()
        .context(RepositoryError::Operation(OPERATION))?;
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation(OPERATION))?;
    let http = ReadOnlyHttp(repo.environment());
    let remotes = repo.remotes();
    let context = remotes
        .push_plan_context(None, Some(&http))
        .context(RepositoryError::Operation(OPERATION))?;
    let plan = remotes
        .resolve_push(&PushRequest::default(), &context)
        .context(RepositoryError::Operation(OPERATION))?;
    let remote = open_push_destination(&config, &plan.remote)
        .context(RepositoryError::Operation(OPERATION))?;
    let mut options = PushOptions::default();
    options.push_options = config
        .get_all_raw("push.pushOption")
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    let outcome = remotes
        .push(
            &remote,
            &plan.specs,
            options,
            &mut NullProgress,
            &CancelToken::never(),
            Some(&http),
        )
        .context(RepositoryError::Operation(OPERATION))?;
    let mut rejection = None;
    for result in &outcome.results {
        let status = status_text(result);
        let message = format!("{}: {status}", result.remote_ref);
        report_progress(completions, &message);
        if result.status.is_error() {
            rejection.get_or_insert(message);
        }
    }
    if let Some(message) = rejection {
        return Err(fail("push rejected").attach(message));
    }
    if config
        .get_bool("push.autoSetupRemote")
        .context(RepositoryError::Operation(OPERATION))?
        .unwrap_or(false)
    {
        remotes
            .set_upstream_after_push(&plan.remote, &plan.specs, &outcome.results)
            .context(RepositoryError::Operation(
                "push completed, but setting upstream failed",
            ))?;
    }
    Ok(())
}

fn status_text(result: &PushRefResult) -> Cow<'_, str> {
    let status = &result.status;
    if *status == PushRefStatus::UpToDate {
        return "up to date".into();
    }
    if *status == PushRefStatus::Ok {
        if result.deletion {
            return "deleted".into();
        }
        return "updated".into();
    }
    if *status == PushRefStatus::RejectNonFastForward {
        return "non-fast-forward".into();
    }
    if *status == PushRefStatus::RejectFetchFirst {
        return "fetch first".into();
    }
    // For other statuses, keep the remote's explanation when available.
    if let Some(message) = &result.message {
        return Cow::Borrowed(message);
    }
    Cow::Owned(format!("{status:?}"))
}
