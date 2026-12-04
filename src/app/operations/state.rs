use crate::repository::RevertStatus;
pub(in crate::app) struct OperationState {
    pub(in crate::app) kind: OperationKind,
    pub(in crate::app) started: Instant,
    pub(in crate::app) output: Vec<u8>,
    pub(in crate::app) active: bool,
    /// When it ended, for the duration on the activity line.
    pub(in crate::app) finished: Option<Instant>,
    /// The error summary of a failed run.
    pub(in crate::app) failure: Option<String>,
    pub(in crate::app) ansi_escape: bool,
}

pub(in crate::app) struct CommitEditor {
    pub(in crate::app) kind: CommitKind,
    pub(in crate::app) message: String,
}

pub(in crate::app) struct Confirmation {
    pub(in crate::app) title: &'static str,
    pub(in crate::app) prompt: String,
    pub(in crate::app) action: ConfirmAction,
}

pub(in crate::app) enum ConfirmAction {
    Mutation(Mutation),
    ApproveRevert(u64),
    ApprovePush,
    Reword { preview: u64 },
    CreateBranch { name: String, target: String },
}

impl ConfirmAction {
    pub(in crate::app) const fn is_revert(&self) -> bool {
        matches!(self, Self::ApproveRevert(_))
    }
}
use crate::repository::{CommitKind, Mutation, OperationKind};
use std::time::Instant;

/// Repository mutations: the commit editor, confirmations, remote output and revert progress.
///
/// What the worker accepted is tracked by what answers it: `queued_writes` counts `Mutate` and
/// `ApplyReword` commands until their `Completion::Mutation`, `revert_request` covers one
/// `Revert` command, and an active `current` operation covers a commit, fetch or push.
/// `preparing_commit` covers one `PrepareCommit`, which only reads but shows as an active commit
/// so the editor stays read-only and other operations wait until it answers.
#[derive(Default)]
pub(in crate::app) struct OperationsState {
    pub(in crate::app) queued_writes: usize,
    pub(in crate::app) revert: RevertStatus,
    pub(in crate::app) revert_request: bool,
    pub(in crate::app) preparing_commit: bool,
    pub(in crate::app) commit_editor: Option<CommitEditor>,
    pub(in crate::app) commit_editor_hidden: bool,
    pub(in crate::app) confirmation: Option<Confirmation>,
    pub(in crate::app) current: Option<OperationState>,
}

impl OperationsState {
    /// A fetch, push or commit is still running.
    pub(in crate::app) fn running(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|operation| operation.active)
    }

    /// The worker accepted a command that writes and has not answered it. Quitting stops the
    /// worker before queued commands run, so only unanswered reads may be abandoned.
    pub(in crate::app) fn writing(&self) -> bool {
        self.queued_writes > 0 || self.running() && !self.preparing_commit
    }

    /// An accepted repository change, or a revert step that can lead to one, is unanswered.
    pub(in crate::app) fn changing(&self) -> bool {
        self.queued_writes > 0 || self.revert_request || self.running()
    }
}
