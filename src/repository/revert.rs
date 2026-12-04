use crate::repository::error::fail;
use std::path::Path;

use grit_lib::{
    config::ident_resolve::{IdentRole, resolve_signature_with},
    ident::Signature,
    objects::ObjectId,
    porcelain::{
        replay::ReplayDirection,
        replay_sequence::{ReplaySequenceRequest, SequenceOutcome},
    },
    progress::{CancelToken, NullProgress},
    repo::Repository,
    state::HeadState,
};
use rootcause::prelude::ResultExt;

use super::{RepositoryError, RepositoryResult, discovery::discover, signing::signing_repository};

/// Starting a revert; finishing a conflicted or empty one is left to Git.
pub(crate) enum RevertCommand {
    PreviewPrepare { source: String },
    Approve(u64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum RevertStatus {
    #[default]
    None,
    /// Git's revert state is present, whoever started it.
    InProgress,
}

pub(crate) const REVERT_IN_PROGRESS: &str =
    "A revert is in progress. Finish it with git revert --continue or --abort.";

pub(crate) enum RevertEvent {
    Preview(RepositoryResult<RevertPreview>),
    Finished(RepositoryResult<RevertStatus>),
}

pub(crate) struct RevertPreview {
    pub(crate) id: u64,
    pub(crate) title: &'static str,
    pub(crate) prompt: String,
}

#[derive(Default)]
pub(in crate::repository) struct RevertWorker {
    serial: u64,
    approval: Option<(u64, Approval)>,
}

/// The HEAD and commit a revert preview was confirmed against.
struct Approval {
    head: HeadState,
    source: ObjectId,
}

impl RevertWorker {
    pub(in crate::repository) fn handle(
        &mut self,
        root: &Path,
        command: RevertCommand,
    ) -> RevertEvent {
        match command {
            RevertCommand::PreviewPrepare { source } => {
                RevertEvent::Preview(self.preview_start(root, &source))
            }
            RevertCommand::Approve(id) => match self.approval.take() {
                Some((saved, Approval { head, source })) if saved == id => {
                    RevertEvent::Finished(start(root, &head, source))
                }
                _ => RevertEvent::Finished(Err(fail("revert approval expired; select it again"))),
            },
        }
    }

    fn preview_start(&mut self, root: &Path, source: &str) -> RepositoryResult<RevertPreview> {
        const OPERATION: &str = "reading revert target";
        self.approval = None;
        let repo = discover(root).context(RepositoryError::Operation(OPERATION))?;
        if repo.git_dir().join("REVERT_HEAD").exists() {
            return Err(fail(REVERT_IN_PROGRESS));
        }
        let oid = ObjectId::from_hex(source).context(RepositoryError::Operation(OPERATION))?;
        let commit = repo
            .objects()
            .read_commit(&oid)
            .context(RepositoryError::Operation(OPERATION))?;
        if commit.parents.len() > 1 {
            return Err(fail("reverting merge commits requires mainline selection"));
        }
        let head = repo
            .references()
            .head()
            .context(RepositoryError::Operation(OPERATION))?;
        let tip = head
            .oid()
            .ok_or_else(|| fail("revert requires an existing HEAD"))?
            .to_hex();
        let branch = head.branch_name().unwrap_or("detached HEAD");
        let prompt = format!(
            "Revert {} on {branch} ({})?\nA clean revert creates a commit immediately.",
            &source[..8],
            &tip[..8]
        );
        self.serial = self.serial.wrapping_add(1);
        self.approval = Some((self.serial, Approval { head, source: oid }));
        Ok(RevertPreview {
            id: self.serial,
            title: "Revert commit",
            prompt,
        })
    }
}

fn start(root: &Path, head: &HeadState, source: ObjectId) -> RepositoryResult<RevertStatus> {
    const OPERATION: &str = "reverting selected commit";
    let repo = discover(root).context(RepositoryError::Operation(OPERATION))?;
    let (committer, signing) = replay_identity(&repo)?;
    let repo = signing.as_ref().unwrap_or(&repo);
    if repo
        .references()
        .head()
        .context(RepositoryError::Operation(OPERATION))?
        != *head
    {
        return Err(fail("HEAD changed; select the revert again"));
    }
    let request = ReplaySequenceRequest::new(vec![source], ReplayDirection::Revert, committer);
    let outcome = repo
        .merge()
        .start_sequence(&request, &mut NullProgress, &CancelToken::never())
        .context(RepositoryError::Operation(OPERATION))?;
    match outcome {
        SequenceOutcome::Completed { .. } => Ok(RevertStatus::None),
        SequenceOutcome::Conflicts { .. } => Ok(RevertStatus::InProgress),
        SequenceOutcome::Empty { .. } => Err(fail(
            "Revert is empty. Finish it with git revert --skip or --abort.",
        )),
        _ => Err(fail("Grit returned an unexpected revert result")),
    }
}

fn replay_identity(repo: &Repository) -> RepositoryResult<(Signature, Option<Repository>)> {
    const OPERATION: &str = "reading revert identity";
    let config = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation(OPERATION))?;
    let committer = resolve_signature_with(
        repo.environment(),
        &config,
        IdentRole::Committer,
        repo.identity_now(),
    )
    .context(RepositoryError::Operation(OPERATION))?;
    Ok((committer, signing_repository(repo, &config)?))
}
