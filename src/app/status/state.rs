use crate::{path_tree::Tree, repository::StatusItemType};

#[derive(Default)]
pub(in crate::app) struct StatusState {
    pub(in crate::app) unstaged_tree: Tree<StatusItemType>,
    pub(in crate::app) staged_tree: Tree<StatusItemType>,
    pub(in crate::app) focus: Focus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Focus {
    #[default]
    Unstaged,
    Staged,
    Diff,
}
