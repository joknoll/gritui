use crate::app::history::graph::Graph;
use crate::app::history::graph::GraphRow;
use crate::repository::{BranchEntry, HistoryCursor, HistoryEntry};

#[derive(Default, PartialEq)]
pub(in crate::app) enum PageLoad {
    #[default]
    Idle,
    Loading,
    Exhausted,
}

#[derive(Default)]
pub(in crate::app) struct HistoryState {
    pub(in crate::app) entries: Vec<HistoryEntry>,
    pub(in crate::app) graph: Vec<GraphRow>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) reword_index: Option<usize>,
    pub(in crate::app) page: PageLoad,
    pub(in crate::app) generation: Option<u64>,
    pub(in crate::app) cursor: Option<HistoryCursor>,
    pub(in crate::app) restore: Option<String>,
    pub(in crate::app) lanes: Graph,
    pub(in crate::app) tree: crate::paths::Tree<char>,
    pub(in crate::app) detail: bool,
    pub(in crate::app) focus: HistoryFocus,
    pub(in crate::app) diff: Option<(String, String)>,
    pub(in crate::app) diff_request: Option<DiffRequest>,
    /// The last revision a commit file diff request was accepted under.
    pub(in crate::app) diff_revision: u64,
    pub(in crate::app) detail_id: Option<String>,
    pub(in crate::app) commit_scroll: usize,
    pub(in crate::app) branches_open: bool,
    pub(in crate::app) branches: Vec<BranchEntry>,
    pub(in crate::app) branch_selected: usize,
    pub(in crate::app) input: Option<HistoryInput>,
    pub(in crate::app) query: String,
    pub(in crate::app) branch_query: String,
    pub(in crate::app) matches: Vec<String>,
    pub(in crate::app) match_index: usize,
    pub(in crate::app) actions: Option<(Vec<HistoryAction>, usize)>,
}

/// The commit file diff the worker accepted for the History detail. Only the reply carrying
/// its revision answers it, so selecting a file again cannot be answered by an older request.
#[derive(Clone, Debug)]
pub(in crate::app) struct DiffRequest {
    pub(in crate::app) revision: u64,
    pub(in crate::app) generation: u64,
    pub(in crate::app) id: String,
    pub(in crate::app) path: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum HistoryFocus {
    #[default]
    Files,
    Diff,
    Commit,
}

#[derive(Clone)]
pub(in crate::app) enum HistoryInputKind {
    Search,
    BranchSearch,
    CreateBranch { target: String },
    RenameBranch { reference: String },
}

pub(in crate::app) struct HistoryInput {
    pub(in crate::app) title: &'static str,
    pub(in crate::app) value: String,
    pub(in crate::app) kind: HistoryInputKind,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum HistoryAction {
    Reword,
    Revert,
    Undo,
    Uncommit,
    SoftReset,
    MixedReset,
}

impl HistoryAction {
    /// The History action menu, in display order.
    pub(in crate::app) const ALL: [Self; 6] = [
        Self::Reword,
        Self::Revert,
        Self::Undo,
        Self::Uncommit,
        Self::SoftReset,
        Self::MixedReset,
    ];
}
