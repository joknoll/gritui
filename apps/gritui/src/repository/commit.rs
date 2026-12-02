use std::path::Path;

use grit_lib::{
    objects::ObjectId,
    porcelain::{CommitError, commit::CommitRequest},
    progress::{CancelToken, NullProgress},
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discovery::discover, reword::signing_repository};

pub(in crate::repository) struct PreparedCommit {
    pub(in crate::repository) expected_amend: Option<ObjectId>,
    pub(in crate::repository) message: String,
}

pub(in crate::repository) fn prepare(root: &Path, amend: bool) -> RepositoryResult<PreparedCommit> {
    let repo = discover(root).context(RepositoryError::Operation("opening commit repository"))?;
    if !amend {
        return Ok(PreparedCommit {
            expected_amend: None,
            message: repo
                .commits()
                .pending_message()
                .context(RepositoryError::Operation("reading pending commit message"))?
                .unwrap_or_default(),
        });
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
    Ok(PreparedCommit {
        expected_amend: Some(oid),
        message: message.trim().to_owned(),
    })
}

pub(in crate::repository) fn submit(
    root: &Path,
    expected_amend: Option<ObjectId>,
    message: &str,
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening commit repository"))?;
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation("reading commit configuration"))?;
    let signing = signing_repository(&repo, &config)?;
    let repo = signing.as_ref().unwrap_or(&repo);
    let mut request = CommitRequest::new(message);
    request.amend = expected_amend.is_some();
    if let Some(expected) = expected_amend
        && repo
            .head_commit()
            .context(RepositoryError::Operation("checking amend HEAD"))?
            != expected
    {
        return Err(Report::new(RepositoryError::Operation(
            "HEAD changed; reopen the amend editor",
        )));
    }
    repo.commits()
        .create_staged(&request, &mut NullProgress, &CancelToken::never())
        .map_err(record_error)?;
    Ok(())
}

fn record_error(err: grit_lib::error::Error) -> Report<RepositoryError> {
    let context = match &err {
        grit_lib::error::Error::Hook(hook) => {
            hook.output().filter(|output| !output.is_empty()).map_or(
                RepositoryError::Operation("recording staged commit"),
                |output| {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    RepositoryError::CommitHook(format!("{stdout}{stderr}").trim().to_owned())
                },
            )
        }
        _ => RepositoryError::Operation("recording staged commit"),
    };
    let signing_detail = match &err {
        grit_lib::error::Error::Commit(CommitError::Signing {
            program, stderr, ..
        }) => Some(format!("{program}: {stderr}")),
        _ => None,
    };
    let report = Report::<grit_lib::error::Error>::new(err).context(context);
    if let Some(detail) = signing_detail {
        report.attach(detail)
    } else {
        report
    }
}
