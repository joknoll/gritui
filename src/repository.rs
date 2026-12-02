mod branches;
mod commit;
mod commit_diff;
pub(crate) mod discovery;
mod history;
mod model;
mod protocol;
mod remote;
mod revert;
mod reword;
mod status;
mod worker;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use history::commit_subject_pretty;
pub(crate) use model::{
    DiffLine, DiffLinePosition, DiffLineType, FileDiff, Hunk, StatusItem, StatusItemType,
};
pub use protocol::{
    BranchEntry, BulkScope, CheckoutSelection, Command, CommitKind, Completion, DiffKey,
    HistoryCursor, HistoryEntry, HistoryFile, HistoryPage, Mutation, OperationKind, SyntaxTarget,
    UnstageScope,
};
pub(crate) use protocol::{RepositoryError, RepositoryResult};
pub use revert::{RevertCommand, RevertEvent, RevertStatus, UNMANAGED_REVERT};
pub(crate) use status::discard_partial::{DiscardApproval, DiscardDiffSnapshot};
pub(crate) use status::{
    StageSnapshot, status_diff_snapshot, status_path_label, status_worktree_path,
};
pub use worker::RepositoryWorker;
