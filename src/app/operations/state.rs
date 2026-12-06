use crate::repository::{CommitKind, Mutation, OperationKind, RevertStatus};
use std::time::Instant;

pub(in crate::app) struct OperationState {
    pub(in crate::app) phase: OperationPhase,
    pub(in crate::app) started: Instant,
    pub(in crate::app) output: Vec<u8>,
    pub(in crate::app) ansi_escape: bool,
}

pub(in crate::app) enum OperationPhase {
    PreparingCommit,
    Running(OperationKind),
    Reverting,
    /// Preparation and revert report through the editor, log, or a message.
    LogOnlyCommit,
    Finished {
        kind: OperationKind,
        at: Instant,
        outcome: Result<(), String>,
    },
}

impl OperationPhase {
    pub(in crate::app) const fn kind(&self) -> OperationKind {
        match self {
            Self::Running(kind) | Self::Finished { kind, .. } => *kind,
            Self::PreparingCommit | Self::Reverting | Self::LogOnlyCommit => OperationKind::Commit,
        }
    }

    pub(in crate::app) const fn writing(&self) -> bool {
        matches!(self, Self::Running(_) | Self::Reverting)
    }

    pub(in crate::app) const fn running(&self) -> bool {
        self.writing() || matches!(self, Self::PreparingCommit)
    }

    pub(in crate::app) fn failure(&self) -> Option<&str> {
        match self {
            Self::Finished {
                outcome: Err(error),
                ..
            } => Some(error),
            _ => None,
        }
    }
}

pub(in crate::app) struct CommitEditor {
    pub(in crate::app) kind: CommitKind,
    pub(in crate::app) message: String,
    pub(in crate::app) visible: bool,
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
/// Repository mutations: the commit editor, remote output and revert progress.
///
/// `queued_writes` counts accepted mutations and rewords until their completion. The current
/// operation is tracked separately so read-only commit preparation can still keep the editor busy.
#[derive(Default)]
pub(in crate::app) struct OperationsState {
    pub(in crate::app) queued_writes: usize,
    pub(in crate::app) revert: RevertStatus,
    pub(in crate::app) revert_preview_pending: bool,
    pub(super) reword_revision: u64,
    pub(super) pending_reword: Option<u64>,
    pub(in crate::app) commit_editor: Option<CommitEditor>,
    pub(in crate::app) current: Option<OperationState>,
}

impl OperationsState {
    /// An operation is keeping the editor busy.
    pub(in crate::app) fn running(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|operation| operation.phase.running())
    }

    pub(in crate::app) fn revert_pending(&self) -> bool {
        self.revert_preview_pending
            || self
                .current
                .as_ref()
                .is_some_and(|operation| matches!(operation.phase, OperationPhase::Reverting))
    }

    /// The worker accepted a command that writes and has not answered it. Quitting stops the
    /// worker before queued commands run, so only unanswered reads may be abandoned.
    pub(in crate::app) fn writing(&self) -> bool {
        self.queued_writes > 0
            || self
                .current
                .as_ref()
                .is_some_and(|operation| operation.phase.writing())
    }

    /// An accepted repository change, or a revert step that can lead to one, is unanswered.
    pub(in crate::app) fn changing(&self) -> bool {
        self.queued_writes > 0 || self.revert_preview_pending || self.running()
    }
}
