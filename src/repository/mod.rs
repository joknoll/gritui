mod branches;
mod command;
mod commit;
mod completion;
mod diff;
pub(crate) mod discovery;
mod error;
pub(crate) mod files;
mod log;
mod remote;
mod revert;
mod reword;
mod signing;
mod worker;
mod worktree;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use branches::BranchEntry;
pub(crate) use command::{
    CheckoutSelection, Command, CommitKind, DiffKey, DiffOrigin, EditAction, FileEdit, Mutation,
    OperationKind, PartialSelection, PathScope, RemoteOperation,
};
pub(crate) use completion::Completion;
// The app reaches hunks through `FileDiff`; tests build them.
#[cfg(test)]
pub(crate) use diff::Hunk;
pub(crate) use diff::{DiffLine, DiffLinePosition, DiffLineType, FileDiff};
pub(crate) use error::{RepositoryError, RepositoryResult};
pub(crate) use files::TrackedFileWorker;
pub(crate) use log::{
    HistoryCursor, HistoryEntry, HistoryFile, HistoryPage, commit_subject_pretty,
};
pub(crate) use revert::{RevertCommand, RevertEvent, RevertStatus, UNMANAGED_REVERT};
pub(crate) use reword::RewordPreview;
pub(crate) use worker::RepositoryWorker;
pub(crate) use worktree::{
    DiscardApproval, StageSnapshot, StatusDiff, StatusItem, StatusItemType, status_diff_snapshot,
};
