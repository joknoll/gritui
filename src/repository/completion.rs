use crate::repository::DiffOrigin;

use super::{
    BranchEntry, CommitKind, DiffKey, FileDiff, HistoryCursor, HistoryPage, OperationKind,
    RepositoryError, RepositoryResult, RevertEvent, RevertStatus, RewordPreview, StatusDiff,
    StatusItem,
};
use rootcause::Report;

pub(crate) enum Completion {
    Status {
        generation: u64,
        /// The checked-out branch for the header.
        head: String,
        unstaged: Vec<StatusItem>,
        staged: Vec<StatusItem>,
        revert: RevertStatus,
    },
    History {
        generation: u64,
        cursor: Option<HistoryCursor>,
        page: RepositoryResult<HistoryPage>,
    },
    HistorySearch {
        generation: u64,
        query: String,
        ids: RepositoryResult<Vec<String>>,
    },
    Branches {
        generation: u64,
        entries: RepositoryResult<Vec<BranchEntry>>,
    },
    Revert(RevertEvent),
    CommitFileDiff {
        origin: DiffOrigin,
        revision: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    },
    RewordPrepared(RepositoryResult<RewordPreview>),
    Diff {
        generation: u64,
        key: DiffKey,
        result: RepositoryResult<StatusDiff>,
    },
    PreparedCommit {
        kind: CommitKind,
        message: String,
    },
    PrepareCommitFailed(Report<RepositoryError>),
    Mutation {
        result: RepositoryResult<()>,
        reworded: Option<String>,
    },
    OperationOutput(Vec<u8>),
    OperationFinished {
        kind: OperationKind,
        result: RepositoryResult<()>,
    },
    RefreshFailed {
        generation: u64,
        error: Report<RepositoryError>,
    },
}
