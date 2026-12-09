use super::{
    CommitKind, ComparisonFile, FileEdit, HistoryCursor, PathScope, ResetKind, RevertCommand,
    StatusDiffRequest, TicketWrite,
};

/// FIFO identity assigned when mutation or reword is admitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WriteReceipt(u64);

impl WriteReceipt {
    pub(crate) const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum OperationKind {
    Commit,
    Fetch,
    Push,
    TicketSync,
}

/// Long-running remote operation; commits arrive as `Command::Commit`.
#[derive(Clone, Copy)]
pub(crate) enum RemoteOperation {
    Fetch,
    Push,
    /// `ti sync`: pull, then push ticket metadata.
    TicketSync,
}

impl From<RemoteOperation> for OperationKind {
    fn from(operation: RemoteOperation) -> Self {
        match operation {
            RemoteOperation::Fetch => Self::Fetch,
            RemoteOperation::Push => Self::Push,
            RemoteOperation::TicketSync => Self::TicketSync,
        }
    }
}

impl OperationKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Fetch => "fetch",
            Self::Push => "push",
            Self::TicketSync => "ticket sync",
        }
    }
}

pub(crate) enum Mutation {
    Edit(FileEdit),
    StageBulk(PathScope),
    UnstageBulk(PathScope),
    /// Check out local branch at its current tip.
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

/// Which view asked for commit's file diff; reply goes back to it.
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
    /// Change ticket with `ti`, then reload tickets.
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
    /// One file as commit changed it. `revision` is requesting view's request identity.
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
