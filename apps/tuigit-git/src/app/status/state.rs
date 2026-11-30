use crate::app::{FileTree, Focus, StatusItem};

#[derive(Default)]
pub(in crate::app) struct StatusState {
    pub(in crate::app) unstaged: Vec<StatusItem>,
    pub(in crate::app) staged: Vec<StatusItem>,
    pub(in crate::app) skipped_clean_filters: usize,
    pub(in crate::app) unstaged_tree: FileTree,
    pub(in crate::app) staged_tree: FileTree,
    pub(in crate::app) focus: Focus,
}
