use std::sync::Arc;

use super::{
    BranchEntry, CommitKind, DiffKey, DiscardDiffSnapshot, FileDiff, HistoryCursor, HistoryPage,
    OperationKind, RepositoryError, RepositoryResult, RevertEvent, RevertStatus, RewordPreview,
    StageSnapshot, StatusItem,
};
use rootcause::Report;

pub enum Completion {
    Status {
        generation: u64,
        unstaged: Vec<StatusItem>,
        staged: Vec<StatusItem>,
        renames: Vec<(String, String)>,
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
    HistoryDiff {
        generation: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    },
    FileHistoryDiff {
        generation: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    },
    RewordPrepared(RepositoryResult<RewordPreview>),
    Diff {
        generation: u64,
        key: DiffKey,
        diff: FileDiff,
        stage_snapshot: Option<StageSnapshot>,
        discard_snapshot: Option<Arc<DiscardDiffSnapshot>>,
    },
    DiffUnavailable {
        generation: u64,
        key: DiffKey,
        error: Report<RepositoryError>,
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
