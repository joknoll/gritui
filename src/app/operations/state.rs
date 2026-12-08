use crate::app::text::TextBuffer;
use crate::repository::{CommitKind, Mutation, OperationKind, RevertStatus, WriteReceipt};
use std::{collections::VecDeque, time::Instant};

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

    pub(in crate::app::operations) const fn writing(&self) -> bool {
        matches!(self, Self::Running(_) | Self::Reverting)
    }

    pub(in crate::app::operations) const fn running(&self) -> bool {
        self.writing() || matches!(self, Self::PreparingCommit)
    }

    pub(in crate::app) fn failure(&self) -> Option<&str> {
        match self {
            Self::Finished {
                outcome: Err(error),
                ..
            } => Some(error),
            Self::PreparingCommit
            | Self::Running(_)
            | Self::Reverting
            | Self::LogOnlyCommit
            | Self::Finished {
                outcome: Ok(()), ..
            } => None,
        }
    }
}

pub(in crate::app) struct CommitEditor {
    pub(in crate::app) kind: CommitKind,
    pub(in crate::app) message: TextBuffer,
}

/// A draft can stay open under another foreground layer or be explicitly hidden.
#[derive(Default)]
pub(in crate::app) enum CommitDraft {
    #[default]
    Empty,
    Open(CommitEditor),
    Hidden(CommitEditor),
}

impl CommitDraft {
    pub(in crate::app) const fn exists(&self) -> bool {
        !matches!(self, Self::Empty)
    }

    pub(in crate::app) const fn open_editor(&self) -> Option<&CommitEditor> {
        let Self::Open(editor) = self else {
            return None;
        };
        Some(editor)
    }

    pub(in crate::app) const fn open_editor_mut(&mut self) -> Option<&mut CommitEditor> {
        let Self::Open(editor) = self else {
            return None;
        };
        Some(editor)
    }

    pub(in crate::app) fn hide(&mut self) {
        if let Self::Open(_) = self
            && let Self::Open(editor) = std::mem::take(self)
        {
            *self = Self::Hidden(editor);
        }
    }

    pub(super) fn reopen(&mut self) {
        if let Self::Hidden(_) = self
            && let Self::Hidden(editor) = std::mem::take(self)
        {
            *self = Self::Open(editor);
        }
    }

    #[cfg(test)]
    pub(in crate::app) const fn editor(&self) -> Option<&CommitEditor> {
        match self {
            Self::Open(editor) | Self::Hidden(editor) => Some(editor),
            Self::Empty => None,
        }
    }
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
    Reword {
        preview: u64,
    },
    CreateBranch {
        name: String,
        target: String,
    },
    /// Run `ti init` for the Tickets board.
    InitTickets,
}

impl ConfirmAction {
    pub(in crate::app::operations) const fn is_revert(&self) -> bool {
        matches!(self, Self::ApproveRevert(_))
    }
}
/// Repository mutations: the commit editor, remote output and revert progress.
///
/// Mutations and rewords are FIFO. A long-running write owns its separate operation phase.
#[derive(Default)]
pub(in crate::app) struct OperationsState {
    queued_writes: VecDeque<WriteReceipt>,
    last_write: WriteReceipt,
    pub(in crate::app) revert: RevertStatus,
    pub(in crate::app) revert_preview_pending: bool,
    pub(super) reword_revision: u64,
    pub(super) pending_reword: Option<u64>,
    pub(in crate::app) commit_draft: CommitDraft,
    pub(in crate::app) current: Option<OperationState>,
}

impl OperationsState {
    pub(super) fn next_write(&self) -> Option<WriteReceipt> {
        self.last_write.next()
    }

    pub(super) fn admit_write(&mut self, receipt: WriteReceipt) {
        self.last_write = receipt;
        self.queued_writes.push_back(receipt);
    }

    pub(in crate::app) fn finish_write(&mut self, receipt: WriteReceipt) -> bool {
        if self.queued_writes.front() != Some(&receipt) {
            return false;
        }
        self.queued_writes.pop_front().is_some()
    }

    pub(in crate::app) fn has_queued_writes(&self) -> bool {
        !self.queued_writes.is_empty()
    }

    #[cfg(test)]
    pub(in crate::app::operations) fn queued_write_count(&self) -> usize {
        self.queued_writes.len()
    }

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
        self.has_queued_writes()
            || self
                .current
                .as_ref()
                .is_some_and(|operation| operation.phase.writing())
    }

    /// An accepted repository change, or a revert step that can lead to one, is unanswered.
    pub(in crate::app) fn changing(&self) -> bool {
        self.has_queued_writes() || self.revert_preview_pending || self.running()
    }
}
