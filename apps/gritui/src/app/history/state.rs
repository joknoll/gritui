use crate::app::{
    BranchEntry, HistoryAction, HistoryCursor, HistoryEntry, HistoryFocus, HistoryGraphRow,
    HistoryInput, history_graph,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) enum PageLoad {
    #[default]
    Idle,
    Loading,
    Exhausted,
}

#[derive(Default)]
pub(in crate::app) struct HistoryState {
    pub(in crate::app) entries: Vec<HistoryEntry>,
    pub(in crate::app) graph: Vec<HistoryGraphRow>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) reword_index: Option<usize>,
    pub(in crate::app) page: PageLoad,
    pub(in crate::app) generation: Option<u64>,
    pub(in crate::app) cursor: Option<HistoryCursor>,
    pub(in crate::app) restore: Option<String>,
    pub(in crate::app) lanes: history_graph::Graph,
    pub(in crate::app) tree: crate::path_tree::Tree<char>,
    pub(in crate::app) detail: bool,
    pub(in crate::app) focus: HistoryFocus,
    pub(in crate::app) diff: Option<(String, String)>,
    pub(in crate::app) diff_request: Option<(u64, String, String)>,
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
