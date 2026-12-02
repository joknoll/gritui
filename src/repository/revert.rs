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
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discovery::discover, reword::signing_repository};

pub enum RevertCommand {
    PreviewPrepare { source: String },
    PreviewAbort { operation: u64 },
    Approve(u64),
    Continue { operation: u64 },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RevertStatus {
    #[default]
    None,
    Owned(u64),
    Unmanaged,
}

pub const UNMANAGED_REVERT: &str =
    "Revert started outside this session. Use git revert --continue or --abort.";

pub enum RevertEvent {
    Preview(RepositoryResult<RevertPreview>),
    Finished(RepositoryResult<RevertStatus>),
    Aborted(RepositoryResult<()>),
}

pub struct RevertPreview {
    pub id: u64,
    pub title: &'static str,
    pub prompt: String,
}

#[derive(Default)]
pub(in crate::repository) struct RevertWorker {
    serial: u64,
    approval: Option<(u64, Approval)>,
    active: Option<ActiveRevert>,
}

struct ActiveRevert {
    id: u64,
    source: ObjectId,
}

enum Approval {
    Start { head: HeadState, source: ObjectId },
    Abort(u64),
}

impl RevertWorker {
    pub(in crate::repository) fn active(&self) -> bool {
        self.active.is_some()
    }

    pub(in crate::repository) fn status(
        &mut self,
        repo: &Repository,
        in_progress: bool,
    ) -> RevertStatus {
        if let Some(active) = &self.active
            && has_source(repo, active.source)
        {
            return RevertStatus::Owned(active.id);
        }
        self.active = None;
        if in_progress {
            RevertStatus::Unmanaged
        } else {
            RevertStatus::None
        }
    }

    pub(in crate::repository) fn handle(
        &mut self,
        root: &Path,
        command: RevertCommand,
    ) -> RevertEvent {
        match command {
            RevertCommand::PreviewPrepare { source } => {
                RevertEvent::Preview(self.preview_start(root, &source))
            }
            RevertCommand::PreviewAbort { operation } => {
                self.approval = None;
                RevertEvent::Preview(self.preview_abort(root, operation))
            }
            RevertCommand::Continue { operation } => {
                self.approval = None;
                RevertEvent::Finished(self.continue_revert(root, operation))
            }
            RevertCommand::Approve(id) => match self.approval.take() {
                Some((saved, Approval::Start { head, source })) if saved == id => {
                    RevertEvent::Finished(self.start(root, id, &head, source))
                }
                Some((saved, Approval::Abort(operation))) if saved == id => {
                    RevertEvent::Aborted(self.abort(root, operation))
                }
                _ => RevertEvent::Finished(Err(error("revert approval expired; select it again"))),
            },
        }
    }

    fn preview_start(&mut self, root: &Path, source: &str) -> RepositoryResult<RevertPreview> {
        self.approval = None;
        let operation = || RepositoryError::Operation("reading revert target");
        let repo = discover(root).context(operation())?;
        if self.active() {
            return Err(error("finish or abort the active revert first"));
        }
        if repo.git_dir().join("REVERT_HEAD").exists() {
            return Err(error(UNMANAGED_REVERT));
        }
        let oid = ObjectId::from_hex(source).context(operation())?;
        let commit = repo.objects().read_commit(&oid).context(operation())?;
        if commit.parents.len() > 1 {
            return Err(error("reverting merge commits requires mainline selection"));
        }
        let head = repo.references().head().context(operation())?;
        let tip = head
            .oid()
            .ok_or_else(|| error("revert requires an existing HEAD"))?
            .to_hex();
        let branch = head.branch_name().unwrap_or("detached HEAD");
        let prompt = format!(
            "Revert {} on {branch} ({})?\nA clean revert creates a commit immediately.",
            &source[..8],
            &tip[..8]
        );
        Ok(self.remember(
            Approval::Start { head, source: oid },
            "Revert commit",
            prompt,
        ))
    }

    fn start(
        &mut self,
        root: &Path,
        id: u64,
        head: &HeadState,
        source: ObjectId,
    ) -> RepositoryResult<RevertStatus> {
        let operation = || RepositoryError::Operation("reverting selected commit");
        let repo = discover(root).context(operation())?;
        let (committer, signing) = replay_identity(&repo)?;
        let repo = signing.as_ref().unwrap_or(&repo);
        if repo.references().head().context(operation())? != *head {
            return Err(error("HEAD changed; select the revert again"));
        }
        let request = ReplaySequenceRequest::new(vec![source], ReplayDirection::Revert, committer);
        let outcome = repo
            .merge()
            .start_sequence(&request, &mut NullProgress, &CancelToken::never())
            .context(operation())?;
        if matches!(
            outcome,
            SequenceOutcome::Conflicts { .. } | SequenceOutcome::Empty { .. }
        ) {
            self.active = Some(ActiveRevert { id, source });
        }
        self.finished(id, &outcome)
    }

    fn continue_revert(&mut self, root: &Path, id: u64) -> RepositoryResult<RevertStatus> {
        let operation = || RepositoryError::Operation("continuing revert");
        let repo = discover(root).context(operation())?;
        let (committer, signing) = replay_identity(&repo)?;
        let repo = signing.as_ref().unwrap_or(&repo);
        self.active_revert(repo, id)?;
        let outcome = repo
            .merge()
            .continue_sequence(&committer, &mut NullProgress, &CancelToken::never())
            .context(operation())?;
        self.finished(id, &outcome)
    }

    fn preview_abort(&mut self, root: &Path, id: u64) -> RepositoryResult<RevertPreview> {
        let repo =
            discover(root).context(RepositoryError::Operation("checking revert in progress"))?;
        self.active_revert(&repo, id)?;
        Ok(self.remember(
            Approval::Abort(id),
            "Abort revert",
            "Abort this revert and discard changes to its files?".into(),
        ))
    }

    fn abort(&mut self, root: &Path, id: u64) -> RepositoryResult<()> {
        let operation = || RepositoryError::Operation("aborting revert");
        let repo = discover(root).context(operation())?;
        self.active_revert(&repo, id)?;
        repo.merge().abort_sequence().context(operation())?;
        self.active = None;
        Ok(())
    }

    fn active_revert(&self, repo: &Repository, id: u64) -> RepositoryResult<()> {
        self.active.as_ref().filter(|active| active.id == id && has_source(repo, active.source))
            .map(|_| ())
            .ok_or_else(|| error("revert operation expired; only this session's active revert can be continued or aborted"))
    }

    fn finished(&mut self, id: u64, outcome: &SequenceOutcome) -> RepositoryResult<RevertStatus> {
        match outcome {
            SequenceOutcome::Completed { .. } => {
                self.active = None;
                Ok(RevertStatus::None)
            }
            SequenceOutcome::Conflicts { .. } => Ok(RevertStatus::Owned(id)),
            SequenceOutcome::Empty { .. } => {
                Err(error("Revert is empty. Abort it or finish it with git."))
            }
            _ => Err(error("Grit returned an unexpected revert result")),
        }
    }

    fn remember(
        &mut self,
        approval: Approval,
        title: &'static str,
        prompt: String,
    ) -> RevertPreview {
        self.serial = self.serial.wrapping_add(1);
        self.approval = Some((self.serial, approval));
        RevertPreview {
            id: self.serial,
            title,
            prompt,
        }
    }
}

fn replay_identity(repo: &Repository) -> RepositoryResult<(Signature, Option<Repository>)> {
    let operation = || RepositoryError::Operation("reading revert identity");
    let config = repo.config().snapshot().context(operation())?;
    let committer = resolve_signature_with(
        repo.environment(),
        &config,
        IdentRole::Committer,
        repo.identity_now(),
    )
    .context(operation())?;
    Ok((committer, signing_repository(repo, &config)?))
}

fn has_source(repo: &Repository, source: ObjectId) -> bool {
    std::fs::read_to_string(repo.git_dir().join("REVERT_HEAD"))
        .is_ok_and(|value| value.trim() == source.to_hex())
}

fn error(text: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(text))
}
