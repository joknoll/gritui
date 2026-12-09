use crate::repository::error::fail;
use grit_lib::{
    objects::ObjectId,
    porcelain::{CommitError, commit::CommitRequest},
    progress::{CancelToken, NullProgress},
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, SessionTarget, signing::signing_repository};

/// A new commit, or an amend of the HEAD the editor was opened on.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CommitKind {
    Normal,
    Amend(ObjectId),
}

/// The editor starts with Git's pending message, or with HEAD's message for an amend.
pub(in crate::repository) fn prepare(
    session: &SessionTarget,
    amend: bool,
) -> RepositoryResult<(CommitKind, String)> {
    let repo = session
        .open()
        .context(RepositoryError::Operation("opening commit repository"))?;
    if !amend {
        let message = repo
            .commits()
            .pending_message()
            .context(RepositoryError::Operation("reading pending commit message"))?
            .unwrap_or_default();
        return Ok((CommitKind::Normal, message));
    }
    let oid = repo
        .head_commit()
        .context(RepositoryError::Operation("reading amend HEAD"))?;
    let commit = repo
        .objects()
        .read_commit(&oid)
        .context(RepositoryError::Operation("reading amend message"))?;
    let message = String::from_utf8_lossy(
        commit
            .raw_message
            .as_deref()
            .unwrap_or(commit.message.as_bytes()),
    );
    Ok((CommitKind::Amend(oid), message.trim().to_owned()))
}

pub(in crate::repository) fn submit(
    session: &SessionTarget,
    kind: CommitKind,
    message: &str,
) -> RepositoryResult<()> {
    let repo = session
        .open()
        .context(RepositoryError::Operation("opening commit repository"))?;
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation("reading commit configuration"))?;
    let signing = signing_repository(session, &repo, &config)?;
    let repo = signing.as_ref().unwrap_or(&repo);
    let mut request = CommitRequest::new(message);
    request.amend = matches!(kind, CommitKind::Amend(_));
    if let CommitKind::Amend(expected) = kind
        && repo
            .head_commit()
            .context(RepositoryError::Operation("checking amend HEAD"))?
            != expected
    {
        return Err(fail("HEAD changed; reopen the amend editor"));
    }
    repo.commits()
        .create_staged(&request, &mut NullProgress, &CancelToken::never())
        .map_err(record_error)?;
    Ok(())
}

fn record_error(err: grit_lib::error::Error) -> Report<RepositoryError> {
    if let grit_lib::error::Error::Hook(hook) = &err
        && let Some(output) = hook.output().filter(|output| !output.is_empty())
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let context = RepositoryError::CommitHook(format!("{stdout}{stderr}").trim().to_owned());
        return Report::<grit_lib::error::Error>::new(err).context(context);
    }
    let signing_detail =
        if let grit_lib::error::Error::Commit(CommitError::Signing {
            program, stderr, ..
        }) = &err
        {
            Some(format!("{program}: {stderr}"))
        } else {
            None
        };
    let report = Report::<grit_lib::error::Error>::new(err)
        .context(RepositoryError::Operation("recording staged commit"));
    if let Some(detail) = signing_detail {
        report.attach(detail)
    } else {
        report
    }
}
