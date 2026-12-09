use super::{
    CommitKind, ComparisonFile, FileEdit, HistoryCursor, PathScope, ResetKind, RevertCommand,
    StatusDiffRequest, TicketWrite,
};

/// FIFO identity assigned when a mutation or reword is admitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WriteReceipt(u64);

impl WriteReceipt {
    pub(crate) fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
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

pub(crate) enum Mutation {
    Edit(FileEdit),
    StageBulk(PathScope),
    UnstageBulk(PathScope),
    /// Check out a local branch at its current tip.
    CheckoutBranch {
        reference: String,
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
    Reset {
        kind: ResetKind,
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
    Tickets,
    /// Change a ticket with `ti`, then reload the tickets.
    TicketWrite {
        receipt: WriteReceipt,
        write: TicketWrite,
    },
    Revert(RevertCommand),
    BranchComparison {
        revision: u64,
        base: String,
    },
    BranchComparisonDiff {
        revision: u64,
        file: Box<ComparisonFile>,
    },
    CommitSource {
        revision: u64,
        id: String,
        path: String,
        parent: bool,
    },
    /// One file as a commit changed it. `revision` is the requesting view's request identity.
    CommitFileDiff {
        origin: DiffOrigin,
        revision: u64,
        id: String,
        path: String,
    },
    PrepareReword {
        revision: u64,
        id: String,
        message: String,
    },
    ApplyReword {
        receipt: WriteReceipt,
        preview: u64,
    },
    Diff(StatusDiffRequest),
    Mutate {
        receipt: WriteReceipt,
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
