#[cfg(test)]
mod tests;
mod update;

use crate::{paths::Tree, repository::StatusItemType};

#[derive(Default)]
pub(in crate::app) struct StatusState {
    /// The checked-out branch as the last applied Status refresh saw it.
    pub(in crate::app) head: String,
    pub(in crate::app) tracking: String,
    pub(in crate::app) unstaged_tree: Tree<StatusItemType>,
    pub(in crate::app) staged_tree: Tree<StatusItemType>,
    pub(in crate::app) focus: Focus,
}

impl StatusState {
    /// Records the branch and upstream an applied Status refresh saw.
    pub(in crate::app) fn set_head(&mut self, head: String, tracking: String) {
        self.head = head;
        self.tracking = tracking;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Focus {
    #[default]
    Unstaged,
    Staged,
    Diff,
}
