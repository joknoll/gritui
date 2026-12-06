use super::{branches::BranchesState, detail::DetailState};
use crate::app::history::graph::Graph;
use crate::app::history::graph::GraphRow;
use crate::repository::{HistoryCursor, HistoryEntry};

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
    pub(in crate::app) detail: DetailState,
    pub(in crate::app) branches: BranchesState,
    pub(in crate::app) input: Option<HistoryInput>,
    pub(in crate::app) query: String,
    pub(in crate::app) matches: Vec<String>,
    pub(in crate::app) match_index: usize,
    /// The selected row of the open action menu, which lists `HistoryAction::ALL`.
    pub(in crate::app) action_menu: Option<usize>,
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
    SoftReset,
    MixedReset,
}

impl HistoryAction {
    /// The History action menu, in display order.
    pub(in crate::app) const ALL: [Self; 4] = [
        Self::Reword,
        Self::Revert,
        Self::SoftReset,
        Self::MixedReset,
    ];
}
