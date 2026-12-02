mod branches;
mod command;
mod commit;
mod commit_diff;
mod completion;
pub(crate) mod discovery;
mod error;
mod file_diff;
mod log;
mod remote;
mod revert;
mod reword;
pub(crate) mod tracked_file;
mod worker;
mod worktree;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use branches::BranchEntry;
pub(crate) use command::{
    BulkScope, CheckoutSelection, Command, CommitKind, DiffKey, Mutation, OperationKind,
    UnstageScope,
};
pub(crate) use completion::Completion;
pub(crate) use error::{RepositoryError, RepositoryResult};
pub(crate) use file_diff::{DiffLine, DiffLinePosition, DiffLineType, FileDiff, Hunk};
pub(crate) use log::{
    HistoryCursor, HistoryEntry, HistoryFile, HistoryPage, commit_subject_pretty,
};
pub(crate) use revert::{RevertCommand, RevertEvent, RevertStatus, UNMANAGED_REVERT};
pub(crate) use reword::RewordPreview;
pub(crate) use tracked_file::TrackedFileWorker;
pub(crate) use worker::RepositoryWorker;
pub(crate) use worktree::{
    DiscardApproval, DiscardDiffSnapshot, StageSnapshot, StatusItem, StatusItemType,
    status_diff_snapshot, status_path_label, status_worktree_path,
};
