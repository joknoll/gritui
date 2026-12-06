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
    pub(in crate::app) query: String,
    pub(in crate::app) matches: Vec<String>,
    pub(in crate::app) match_index: usize,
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

#[derive(Clone, Copy, PartialEq, Eq)]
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

    pub(in crate::app) fn adjacent(self, forward: bool) -> Self {
        let next = Self::ALL
            .iter()
            .position(|&action| action == self)
            .and_then(|index| {
                if forward {
                    index.checked_add(1)
                } else {
                    index.checked_sub(1)
                }
            });
        next.and_then(|index| Self::ALL.get(index))
            .copied()
            .unwrap_or(self)
    }
}
