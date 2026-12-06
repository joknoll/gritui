mod update;
mod view;

#[derive(Default)]
pub(in crate::app) struct BranchesState {
    pub(in crate::app) open: bool,
    pub(in crate::app) entries: Vec<crate::repository::BranchEntry>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) query: String,
}
