use super::graph::{Graph, GraphCommit, GraphRow};
use super::{branches::BranchesState, detail::DetailState};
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
    pub(super) rows: Vec<HistoryRow>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) reword_index: Option<usize>,
    pub(in crate::app) page: PageLoad,
    pub(in crate::app) generation: Option<u64>,
    pub(in crate::app) cursor: Option<HistoryCursor>,
    pub(in crate::app) restore: Option<String>,
    lanes: Graph,
    pub(in crate::app) detail: DetailState,
    pub(in crate::app) branches: BranchesState,
    pub(in crate::app) query: String,
    pub(in crate::app) matches: Vec<String>,
    pub(in crate::app) match_index: usize,
}

pub(in crate::app) struct HistoryRow {
    pub(in crate::app) entry: HistoryEntry,
    pub(in crate::app) graph: GraphRow,
}

impl HistoryState {
    pub(in crate::app) fn rows(&self) -> &[HistoryRow] {
        &self.rows
    }

    pub(in crate::app) fn selected_entry(&self) -> Option<&HistoryEntry> {
        self.rows.get(self.selected).map(|row| &row.entry)
    }

    pub(super) fn clear_rows(&mut self) {
        self.rows.clear();
        self.lanes = Graph::default();
    }

    pub(in crate::app) fn append_entries(
        &mut self,
        entries: impl IntoIterator<Item = HistoryEntry>,
    ) {
        self.rows.extend(entries.into_iter().map(|entry| {
            let graph = self.lanes.push(GraphCommit {
                id: &entry.id,
                parents: &entry.parents,
            });
            HistoryRow { entry, graph }
        }));
    }

    #[cfg(test)]
    pub(super) fn first_entry_mut(&mut self) -> Option<&mut HistoryEntry> {
        self.rows.first_mut().map(|row| &mut row.entry)
    }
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
