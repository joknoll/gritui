// File tree adapted from GitUI. See crates/filetreelist/LICENSE.md.
mod error;
mod filetree;
mod filetreeitems;
mod item;

pub(crate) use self::{
    filetree::{FileTree, MoveSelection, VisualSelection},
    item::{FileTreeItem, TreeItemInfo},
};
