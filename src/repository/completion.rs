use crate::repository::DiffOrigin;

use super::{
    BranchEntry, CommitKind, FileDiff, HistoryCursor, HistoryPage, OperationKind, RepositoryError,
    RepositoryResult, RevertEvent, RevertStatus, StatusDiff, StatusDiffRequest, StatusItem,
    TicketSnapshot, TicketWritten, WriteReceipt,
};
use rootcause::Report;

#[derive(Debug)]
pub(crate) enum MutationOutcome {
    Applied,
    Reworded(String),
}

pub(crate) enum Completion {
    Status {
        generation: u64,
        /// The checked-out branch for the header.
        head: String,
        tracking: String,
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
    Tickets(RepositoryResult<TicketSnapshot>),
    /// The tickets after a `Command::TicketWrite`, or why the change or reload failed.
    TicketWritten {
        receipt: WriteReceipt,
        result: RepositoryResult<TicketWritten>,
    },
    Revert(RevertEvent),
    BranchComparison {
        revision: u64,
        result: RepositoryResult<super::Comparison>,
    },
    BranchComparisonDiff {
        revision: u64,
        result: RepositoryResult<FileDiff>,
    },
    CommitSource {
        revision: u64,
        result: RepositoryResult<super::files::CommitSource>,
    },
    CommitFileDiff {
        origin: DiffOrigin,
        revision: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    },
    RewordPrepared {
        revision: u64,
        result: RepositoryResult<String>,
    },
    Diff {
        request: StatusDiffRequest,
        result: RepositoryResult<Box<StatusDiff>>,
    },
    PreparedCommit {
        kind: CommitKind,
        message: String,
    },
    PrepareCommitFailed(Report<RepositoryError>),
    Mutation {
        receipt: WriteReceipt,
        result: RepositoryResult<MutationOutcome>,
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
