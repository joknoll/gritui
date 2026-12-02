pub(in crate::app) struct OperationState {
    pub(in crate::app) kind: OperationKind,
    pub(in crate::app) started: Instant,
    pub(in crate::app) output: Vec<u8>,
    pub(in crate::app) drawer_open: bool,
    pub(in crate::app) scroll: u16,
    pub(in crate::app) active: bool,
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
