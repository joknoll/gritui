use super::graph::{Graph, GraphCommit, GraphRow};
use super::{branch_review::BranchReview, branches::BranchesState, detail::DetailState};
use crate::repository::{HistoryCursor, HistoryEntry};

#[derive(Default, PartialEq)]
pub(in crate::app) enum PageLoad {
    #[default]
    Idle,
    Loading,
    Exhausted,
}

/// Admission and retry state for the current nonempty query, not reply identity.
#[derive(Default)]
pub(super) enum SearchLoad {
    #[default]
    Idle,
    Pending,
    Loading(u64),
}

/// A refresh normally follows the same commit, but rewording gives it a new ID.
pub(in crate::app) enum RestoreSelection {
    CommitId(String),
    RowAfterReword(usize),
}

#[derive(Default)]
pub(in crate::app) struct HistoryState {
    pub(super) rows: Vec<HistoryRow>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) page: PageLoad,
    pub(in crate::app) generation: Option<u64>,
    pub(in crate::app) cursor: Option<HistoryCursor>,
    pub(in crate::app) restore: Option<RestoreSelection>,
    lanes: Graph,
    pub(in crate::app) detail: DetailState,
    pub(in crate::app) branches: BranchesState,
    pub(in crate::app) branch_review: BranchReview,
    pub(in crate::app) query: String,
    pub(super) search: SearchLoad,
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

    pub(in crate::app) fn restore_row_after_reword(&mut self) {
        self.restore = Some(RestoreSelection::RowAfterReword(self.selected));
    }

    pub(super) fn restore_selection(&mut self, first_new_row: usize) {
        let selected = match &self.restore {
            Some(RestoreSelection::CommitId(id)) => self
                .rows
                .iter()
                .enumerate()
                .skip(first_new_row)
                .find_map(|(index, row)| (row.entry.id == *id).then_some(index)),
            Some(RestoreSelection::RowAfterReword(index)) if self.page == PageLoad::Exhausted => {
                Some((*index).min(self.rows.len().saturating_sub(1)))
            }
            Some(RestoreSelection::RowAfterReword(index)) if *index < self.rows.len() => {
                Some(*index)
            }
            Some(RestoreSelection::RowAfterReword(_)) | None => None,
        };
        if let Some(selected) = selected {
            self.selected = selected;
        }
        if selected.is_some() || self.page == PageLoad::Exhausted {
            self.restore = None;
        }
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
