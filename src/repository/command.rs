use grit_lib::{diff::structured::StructuredLine, objects::ObjectId as AmendCommitId};

use super::{DiffLinePosition, DiscardApproval, HistoryCursor, RevertCommand, StageSnapshot};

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

/// Bulk stage and unstage select paths from the current Status snapshot, not pathspecs.
#[derive(Clone, Debug)]
pub(crate) enum PathScope {
    All,
    /// A stored repo-relative directory; only strict file descendants are in scope.
    Directory(String),
}

impl PathScope {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::All => "all Status paths",
            Self::Directory(path) => path,
        }
    }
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

/// One exact edit of a selected Status path. Bulk scopes and repository-wide changes are
/// separate `Mutation`s.
pub(crate) struct FileEdit {
    /// The stored repo-relative path from the Status snapshot, not a pathspec.
    pub(crate) path: String,
    pub(crate) action: EditAction,
}

/// What an exact edit does to its path; each partial edit carries the check its diff was
/// shown with.
pub(crate) enum EditAction {
    /// Stage the worktree file; a collapsed untracked directory stages its files instead.
    Stage,
    StageDeletion,
    StagePart {
        selection: PartialSelection,
        snapshot: Option<StageSnapshot>,
    },
    Unstage,
    UnstagePart {
        selection: PartialSelection,
        /// `status_diff_snapshot` of the staged diff the selection was made in.
        snapshot: u64,
    },
    /// Discard the path's working-tree change; reverting a commit is `Command::Revert`.
    Discard {
        opening_generation: u64,
    },
    DiscardPart {
        selection: PartialSelection,
        approval: DiscardApproval,
    },
}

impl EditAction {
    /// The Status generation a discard was confirmed in; other edits carry none.
    pub(crate) fn opening_generation(&self) -> Option<u64> {
        match self {
            Self::Discard { opening_generation } => Some(*opening_generation),
            Self::DiscardPart { approval, .. } => Some(approval.generation),
            _ => None,
        }
    }

    pub(super) fn unstages(&self) -> bool {
        matches!(self, Self::Unstage | Self::UnstagePart { .. })
    }
}

/// A hunk or changed line of the shown Status diff.
#[derive(Clone, Copy)]
pub(crate) enum PartialSelection {
    /// The hunk's `header_hash`.
    Hunk(u64),
    Line(DiffLinePosition),
}

impl PartialSelection {
    /// Whether a hunk line is part of the selection; a hunk selection takes every line.
    pub(super) fn selects(self, line: &StructuredLine) -> bool {
        match self {
            Self::Hunk(_) => true,
            Self::Line(position) => {
                line.old == position.old_lineno.map(|n| n as usize)
                    && line.new == position.new_lineno.map(|n| n as usize)
            }
        }
    }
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
