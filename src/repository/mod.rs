mod branches;
mod command;
mod commit;
mod comparison;
mod completion;
mod diff;
mod discovery;
mod error;
pub(crate) mod files;
mod log;
pub(crate) mod path;
mod remote;
mod revert;
mod reword;
mod signing;
mod tickets;
mod watch;
mod worker;
mod worktree;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use branches::{BranchEntry, CheckoutSelection, ResetKind};
pub(crate) use command::{
    Command, DiffOrigin, Mutation, OperationKind, RemoteOperation, WriteReceipt,
};
pub(crate) use commit::CommitKind;
pub(crate) use comparison::{Comparison, ComparisonBounds, ComparisonFile};
pub(crate) use completion::{Completion, MutationOutcome};
// The app reaches hunks through `FileDiff`; tests build them.
#[cfg(test)]
pub(crate) use diff::Hunk;
pub(crate) use diff::{DiffLine, DiffLinePosition, DiffLineType, FileDiff, HistoryFile};
pub(crate) use discovery::SessionTarget;
pub(crate) use error::{RepositoryError, RepositoryResult};
pub(crate) use files::TrackedFileWorker;
pub(crate) use log::{HistoryCursor, HistoryEntry, HistoryPage, commit_subject_pretty};
pub(crate) use revert::{REVERT_IN_PROGRESS, RevertCommand, RevertEvent, RevertStatus};
#[cfg(test)]
pub(crate) use tickets::TicketComment;
pub(crate) use tickets::{
    Ticket, TicketChange, TicketSnapshot, TicketState, TicketWrite, TicketWritten, Users,
};
pub(crate) use watch::{RefreshScope, classify_path, ticket_store_file, visit_worktree_paths};
pub(crate) use worker::RepositoryWorker;
pub(crate) use worktree::{
    DiffKey, DiscardApproval, EditAction, FileEdit, PartialSelection, PathScope, StageSnapshot,
    StatusDiff, StatusDiffRequest, StatusItem, StatusItemType, status_diff_snapshot,
};
