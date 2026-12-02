use std::sync::Arc;

use grit_lib::objects::ObjectId as AmendCommitId;
use gritui_highlight::StyledSpan;
use rootcause::Report;
use thiserror::Error;

use super::{
    DiffLinePosition, DiscardApproval, DiscardDiffSnapshot, FileDiff, RevertCommand, RevertEvent,
    RevertStatus, StageSnapshot, StatusItem, StatusItemType,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffKey {
    pub path: String,
    pub staged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    Commit,
    Fetch,
    Push,
}

impl OperationKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Fetch => "fetch",
            Self::Push => "push",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum CommitKind {
    Normal,
    Amend(AmendCommitId),
}

/// With Grit, bulk unstage selects captured staged Status paths, not a pathspec.
#[derive(Clone, Debug)]
pub enum UnstageScope {
    AllStaged,
    /// The stored repo-relative directory name; only strict descendants are selected.
    Directory {
        stored_prefix: String,
    },
}

impl UnstageScope {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::AllStaged => "all staged Status paths",
            Self::Directory { stored_prefix } => stored_prefix,
        }
    }
}

/// Bulk Grit edits use the current Status snapshot, not pathspecs.
#[derive(Clone, Debug)]
pub enum BulkScope {
    All,
    /// A stored repo-relative directory; only strict file descendants are in scope.
    Directory(String),
}

impl BulkScope {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::All => "all status paths",
            Self::Directory(path) => path,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Mutation {
    StageFile {
        path: String,
        status: StatusItemType,
    },
    UnstageFile {
        path: String,
    },
    StageBulk(BulkScope),
    UnstageBulk(UnstageScope),
    StageHunk {
        key: DiffKey,
        hash: u64,
        snapshot: Option<StageSnapshot>,
    },
    UnstageHunk {
        key: DiffKey,
        hash: u64,
        snapshot: u64,
    },
    StageLine {
        key: DiffKey,
        line: DiffLinePosition,
        snapshot: Option<StageSnapshot>,
    },
    UnstageLine {
        key: DiffKey,
        line: DiffLinePosition,
        snapshot: u64,
    },
    RevertFile {
        path: String,
        opening_generation: u64,
    },
    RevertHunk {
        key: DiffKey,
        hash: u64,
        approval: DiscardApproval,
    },
    RevertLine {
        key: DiffKey,
        line: DiffLinePosition,
        approval: DiscardApproval,
    },
    Commit {
        kind: CommitKind,
        message: String,
    },
    CheckoutBranch {
        selection: CheckoutSelection,
    },
    CreateBranch {
        name: String,
        target: String,
        checkout: bool,
        upstream: Option<String>,
    },
    RenameBranch {
        reference: String,
        name: String,
    },
    DeleteBranch {
        reference: String,
        observed_tip: String,
    },
    SoftReset {
        target: String,
        branch: String,
        observed_tip: String,
    },
    MixedReset {
        target: String,
        branch: String,
        observed_tip: String,
    },
}

#[derive(Clone, Debug)]
pub struct CheckoutSelection {
    pub name: String,
    pub reference: String,
    pub observed_tip: String,
}

#[derive(Clone, Debug)]
pub struct BranchEntry {
    pub name: String,
    pub reference: String,
    pub id: String,
    pub subject: String,
    pub is_local: bool,
    pub is_head: bool,
    pub upstream: Option<String>,
}

#[derive(Clone, Debug)]
pub struct HistoryFile {
    pub path: Vec<u8>,
    pub status: char,
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub id: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub message: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub time_offset_minutes: i32,
    pub decorations: Vec<String>,
    pub files: Vec<HistoryFile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryCursor {
    pub(super) session: u64,
    pub(super) offset: usize,
}

#[derive(Debug)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub next: Option<HistoryCursor>,
}

pub enum Command {
    Refresh {
        generation: u64,
    },
    History {
        generation: u64,
        cursor: Option<HistoryCursor>,
    },
    HistorySearch {
        generation: u64,
        query: String,
    },
    Branches {
        generation: u64,
    },
    Revert(RevertCommand),
    HistoryDiff {
        generation: u64,
        id: String,
        path: String,
    },
    FileHistoryDiff {
        generation: u64,
        id: String,
        path: String,
    },
    PrepareReword {
        id: String,
        message: String,
    },
    ApplyReword {
        preview: u64,
    },
    Diff {
        generation: u64,
        key: DiffKey,
    },
    Mutate {
        generation: u64,
        mutation: Mutation,
    },
    PrepareCommit {
        amend: bool,
    },
    Operate(OperationKind),
    Stop,
}

#[derive(Clone, Debug)]
pub enum SyntaxTarget {
    Status {
        generation: u64,
        key: DiffKey,
    },
    History {
        generation: u64,
        id: String,
        path: String,
    },
    FileHistory {
        generation: u64,
        id: String,
        path: String,
    },
}

#[derive(Debug, Error)]
pub(crate) enum RepositoryError {
    #[error("{0}")]
    Operation(&'static str),
    #[error("commit hook output: {0}")]
    CommitHook(String),
    #[error("history cursor expired")]
    ExpiredCursor,
    #[error("reword preview expired; prepare it again")]
    ExpiredRewordPreview,
    #[error("reword target changed since preview; prepare it again")]
    RewordTargetChanged,
    #[error("status selection changed; refresh and select the file again")]
    StatusSelectionChanged,
}

pub(crate) type RepositoryResult<T> = Result<T, Report<RepositoryError>>;

pub struct RewordPreview {
    pub id: u64,
    pub prompt: String,
}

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
    DiffSyntax {
        target: SyntaxTarget,
        syntax: Vec<Vec<StyledSpan>>,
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
