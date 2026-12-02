use grit_lib::objects::ObjectId as AmendCommitId;

use super::{
    DiffLinePosition, DiscardApproval, HistoryCursor, RevertCommand, StageSnapshot, StatusItemType,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiffKey {
    pub(crate) path: String,
    pub(crate) staged: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum OperationKind {
    Commit,
    Fetch,
    Push,
}

/// A long-running remote operation; commits arrive as `Command::Commit`.
#[derive(Clone, Copy)]
pub(crate) enum RemoteOperation {
    Fetch,
    Push,
}

impl From<RemoteOperation> for OperationKind {
    fn from(operation: RemoteOperation) -> Self {
        match operation {
            RemoteOperation::Fetch => Self::Fetch,
            RemoteOperation::Push => Self::Push,
        }
    }
}

impl OperationKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Fetch => "fetch",
            Self::Push => "push",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CommitKind {
    Normal,
    Amend(AmendCommitId),
}

/// With Grit, bulk unstage selects captured staged Status paths, not a pathspec.
#[derive(Clone, Debug)]
pub(crate) enum UnstageScope {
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
pub(crate) enum BulkScope {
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

pub(crate) enum Mutation {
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

pub(crate) struct CheckoutSelection {
    pub(crate) name: String,
    pub(crate) reference: String,
    pub(crate) observed_tip: String,
}

/// Which view asked for a commit's file diff; the reply goes back to it.
#[derive(Clone, Copy)]
pub(crate) enum DiffOrigin {
    History,
    FileHistory,
}

pub(crate) enum Command {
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
    /// One file as a commit changed it.
    CommitFileDiff {
        origin: DiffOrigin,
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
    Commit {
        kind: CommitKind,
        message: String,
    },
    Operate(RemoteOperation),
    Stop,
}
