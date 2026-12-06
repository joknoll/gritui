#[cfg(test)]
mod tests;
mod update;
mod view;

pub(in crate::app) use view::CommitLayout;

#[derive(Default)]
pub(in crate::app) struct DetailState {
    pub(in crate::app) tree: crate::paths::Tree<char>,
    pub(in crate::app) open: bool,
    pub(in crate::app) focus: HistoryFocus,
    pub(in crate::app) diff_request: Option<DiffRequest>,
    /// The last revision a commit file diff request was accepted under.
    pub(in crate::app) diff_revision: u64,
    pub(in crate::app) id: Option<String>,
    pub(in crate::app) commit_scroll: usize,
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
