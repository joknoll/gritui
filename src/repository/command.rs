use grit_lib::objects::ObjectId as AmendCommitId;

use super::{CheckoutSelection, DiffKey, FileEdit, HistoryCursor, PathScope, RevertCommand};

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

pub(crate) enum Mutation {
    Edit(FileEdit),
    StageBulk(PathScope),
    UnstageBulk(PathScope),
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
    /// One file as a commit changed it. `revision` is the requesting view's request identity.
    CommitFileDiff {
        origin: DiffOrigin,
        revision: u64,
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
